//! Function stitching (`MTLStitchedLibraryDescriptor`, what CoreImage compiles its filter graphs with): a graph of calls to stitchable functions becomes one compute kernel.
//!
//! The kernel is written as LLVM text: one parameter per buffer, texture and sampler the graph binds and one per thread position builtin it reads, then the calls in graph order.
//! An argument that is a buffer address with `dereference` set is the value at that byte offset of the buffer; an early-return node returns from the kernel when its condition
//! is true. The stitchable functions' own modules (bitcode from their metallib) are then linked into it with LLVM's linker, which renames clashing internal helpers and merges
//! the named types; the helpers nothing calls (the stitching traits kept alive by `@llvm.compiler.used`) are removed. The result is LLVM text for `translate` (the plug-in passes
//! it in place of bitcode). What the texture and sampler parameters are (2D, sample or write access, float or half) is read from the callee's `air.stitching_info` metadata.
//!
//! Not supported (an error, the plug-in then reports the stitched library as unsupported): threadgroup and imageblock inputs, kernel argument inputs (graphs that are themselves
//! called), and a node used as an argument of a type other than the one it returns.

use crate::llvmc::{self, Ctx};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr};
use std::fmt::Write as _;

#[repr(C)]
pub struct RnAirStitchFunction {
    pub name: *const c_char,
    pub bitcode: *const c_void,
    pub bytes: usize,
}

/// kind: 0 the result of node `a`; 1 buffer address: buffer `a`, byte offset `b`, `c` != 0 to pass the value there instead of the address; 2 buffer `a`; 3 texture `a`;
/// 4 sampler `a`; 5 thread_position_in_grid; 6 thread_position_in_threadgroup; 7 threadgroup memory `a`; 8 imageblock `a`; 9 argument `a` of the graph's function.
#[repr(C)]
pub struct RnAirStitchArg {
    pub kind: u32,
    pub a: u32,
    pub b: u64,
    pub c: u32,
}

/// A function node (`name` set) or an early-return node (`name` NULL or empty, `condition` the node whose result decides). `deps` are control dependencies: nodes to run first.
#[repr(C)]
pub struct RnAirStitchNode {
    pub name: *const c_char,
    pub condition: u32,
    pub args: *const RnAirStitchArg,
    pub nargs: u32,
    pub deps: *const u32,
    pub ndeps: u32,
}

#[derive(Clone)]
enum Arg {
    Node(usize),
    BufferAddress { bind: u32, offset: u64, deref: bool },
    Buffer(u32),
    Texture(u32),
    Sampler(u32),
    Tpig,
    Tpitg,
    /// Argument `n` of the stitched function (a DAG of MetalPerformanceShaders, `INPUT(n)`): only in a function, not in a kernel.
    Input(u32),
}

struct Node {
    name: Option<String>,
    condition: usize,
    args: Vec<Arg>,
    deps: Vec<usize>,
}

/// One texture parameter of a callee, from its stitching metadata: the Metal type name (`texture2d<float, sample>`) and the access keyword of the kernel argument metadata.
#[derive(Clone)]
struct TextureKind {
    type_name: String,
    access: &'static str,
}

/// What the kernel binds, collected while the calls are written.
#[derive(Default)]
struct Bindings {
    buffers: BTreeMap<u32, u32>, // bind index -> address space (2 constant, 1 device)
    textures: BTreeMap<u32, TextureKind>,
    samplers: BTreeMap<u32, ()>,
    tpig: Option<String>,  // LLVM type of the builtin parameter
    tpitg: Option<String>,
}

/// `metal::texture2d` and `metal::sampler` are structs around one pointer in AIR. The translator has no struct holding an image or a sampler, so the wrappers are taken away:
/// the types become the pointers, `extractvalue` of the member a no-op cast and `insertvalue` into poison likewise.
fn unwrap_resource_structs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for l in text.lines() {
        if l.starts_with("%\"struct.metal::") && l.contains(" = type ") && (l.starts_with("%\"struct.metal::texture") || l.starts_with("%\"struct.metal::sampler")) {
            continue;
        }
        let mut line = l.to_string();
        for (prefix, ptr) in [("%\"struct.metal::texture", "ptr addrspace(1)"), ("%\"struct.metal::sampler", "ptr addrspace(2)")] {
            while let Some(at) = line.find(prefix) {
                let end = line[at + 2..].find('"').map_or(line.len(), |e| at + 2 + e + 1);
                line.replace_range(at..end, ptr);
            }
        }
        if let Some(at) = line.find("= extractvalue ptr addrspace(") {
            // %v = extractvalue ptr addrspace(N) %x, 0
            let rest = &line[at + "= extractvalue ".len()..];
            if let Some((ty, val)) = rest.split_once(" %").map(|(t, v)| (t.to_string(), v.split(',').next().unwrap_or("").to_string())) {
                line = format!("{}= bitcast {ty} %{val} to {ty}", &line[..at]);
            }
        } else if let Some(at) = line.find("= insertvalue ptr addrspace(") {
            // %v = insertvalue ptr addrspace(N) poison, ptr addrspace(N) %x, 0
            let rest = &line[at + "= insertvalue ".len()..];
            if let Some((_, tail)) = rest.split_once(" poison, ") {
                if let Some((ty, val)) = tail.split_once(" %").map(|(t, v)| (t.to_string(), v.split(',').next().unwrap_or("").to_string())) {
                    line = format!("{}= bitcast {ty} %{val} to {ty}", &line[..at]);
                }
            }
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// The type names of an LLVM type string without the `.N` suffix LLVM adds when the modules of one context define a struct of the same name (`%"struct.metal::texture2d.46"` ->
/// `%"struct.metal::texture2d"`): the kernel text names a type once, and the linker merges it with each callee's isomorphic one. A definition (`%S = type {...}`) loses its body.
fn norm_type(t: &str) -> String {
    let t = t.split(" = type ").next().unwrap_or(t);
    norm_types_in(t)
}

fn norm_types_in(t: &str) -> String {
    let strip = |name: &str| -> String {
        match name.rfind('.') {
            Some(i) if i > 0 && i + 1 < name.len() && name[i + 1..].bytes().all(|c| c.is_ascii_digit()) => name[..i].to_string(),
            _ => name.to_string(),
        }
    };
    let (b, mut out, mut i) = (t.as_bytes(), String::new(), 0);
    while i < b.len() {
        if b[i] != b'%' {
            out.push(b[i] as char);
            i += 1;
            continue;
        }
        if b.get(i + 1) == Some(&b'"') {
            let end = t[i + 2..].find('"').map_or(b.len(), |e| i + 2 + e);
            out.push_str(&format!("%\"{}\"", strip(&t[i + 2..end])));
            i = (end + 1).min(b.len());
        } else {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'_' | b'.' | b'$' | b'-')) {
                j += 1;
            }
            let name = &t[i + 1..j];
            out.push('%');
            out.push_str(&if name.bytes().all(|c| c.is_ascii_digit()) { name.to_string() } else { strip(name) });
            i = j;
        }
    }
    out
}

/// The translator reads a constant buffer as raw words, so a typed GEP into a `metal::matrix` (`{ [C x <R x float>] }`, as CoreImage's samplers carry as `constant matrix&`) lands
/// on a word and its vector load is refused. Written with the byte offset of the column instead (`getelementptr inbounds i8`), the access is the one the kernel's own loads make.
fn matrix_geps_to_bytes(text: &str) -> String {
    let mut stride: BTreeMap<String, u64> = BTreeMap::new();
    for l in text.lines().filter(|l| l.starts_with("%\"struct.metal::matrix") && l.contains(" = type ")) {
        // %"struct.metal::matrix.130" = type { [4 x <4 x float>] }
        let name = l.split(" = type ").next().unwrap_or("").to_string();
        let Some(v) = l.find("x <").and_then(|i| l[i + 3..].split(' ').next()).and_then(|r| r.parse::<u64>().ok()) else { continue };
        stride.insert(name, if v == 2 { 8 } else { 4 * v.next_power_of_two().min(4) });
    }
    let mut out = String::with_capacity(text.len());
    for l in text.lines() {
        let rewritten = stride.iter().find_map(|(name, st)| {
            let head = format!("getelementptr inbounds {name}, ");
            let at = l.find(&head)?;
            let rest = &l[at + head.len()..];
            // ptr addrspace(N) %X, i64 0, i32 0, i64 K
            let (ptr, idx) = rest.split_once(", i64 0, i32 0, i64 ")?;
            let k: u64 = idx.trim().parse().ok()?;
            Some(format!("{}getelementptr inbounds i8, {}, i64 {}", &l[..at], ptr, k * st))
        });
        out.push_str(rewritten.as_deref().unwrap_or(l));
        out.push('\n');
    }
    out
}

/// The function that only gathers a texture, a sampler, a matrix pointer and a size into a `coreimage::Sampler`: the translator reads members of a struct, and there is nothing in the call.
const SAMPLER_BUILDER: &str = "_ci_sampler_builder";

struct Callee {
    ret: String,
    params: Vec<String>, // without the sret parameter
    /// The type a callee returns through its first parameter (`ptr sret(%T)`, as MetalPerformanceShaders' stitchable functions return their structs): the caller gives it a
    /// stack slot, and the node's value is the slot's address.
    sret: Option<String>,
    textures: BTreeMap<usize, TextureKind>, // parameter index -> texture kind
}

/// The texture parameters of `name` in its own module text: `!air.visible` names the function and its `air.stitching_info` node, whose operands after the first (the return
/// value, or null) describe the parameters in order through `air.stitching_argument` -> `air.stitching_type` -> `air.texture_*_type`.
fn texture_params(text: &str, name: &str) -> BTreeMap<usize, TextureKind> {
    let mut md: BTreeMap<&str, &str> = BTreeMap::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('!') {
            if let Some(eq) = rest.find(" = ") {
                let id = &rest[..eq];
                if id.bytes().all(|c| c.is_ascii_digit()) {
                    md.insert(id, rest[eq + 3..].trim_start_matches("distinct ").trim());
                }
            }
        }
    }
    let refs = |body: &str| -> Vec<String> {
        // the operands of a node body `!{a, b, ...}`, split at the top level
        let inner = body.strip_prefix("!{").and_then(|b| b.strip_suffix('}')).unwrap_or("");
        let (mut out, mut depth, mut cur) = (Vec::new(), 0i32, String::new());
        for ch in inner.chars() {
            match ch {
                '{' | '(' | '[' | '<' => depth += 1,
                '}' | ')' | ']' | '>' => depth -= 1,
                ',' if depth == 0 => {
                    out.push(cur.trim().to_string());
                    cur.clear();
                    continue;
                }
                _ => {}
            }
            cur.push(ch);
        }
        if !cur.trim().is_empty() {
            out.push(cur.trim().to_string());
        }
        out
    };
    let node = |r: &str| -> Option<&str> { r.strip_prefix('!').and_then(|id| md.get(id).copied()) };
    let mut result = BTreeMap::new();
    let target = format!("ptr @{name}");
    let quoted = format!("ptr @\"{name}\"");
    for body in md.values() {
        let ops = refs(body);
        if ops.first().map_or(true, |o| *o != target && *o != quoted) {
            continue;
        }
        for op in &ops[1..] {
            let Some(info) = node(op) else { continue };
            let info_ops = refs(info);
            if info_ops.first().map(String::as_str) != Some("!\"air.stitching_info\"") {
                continue;
            }
            for (i, arg) in info_ops.iter().skip(2).enumerate() {
                let Some(a) = node(arg) else { continue };
                let a_ops = refs(a);
                let Some(st) = a_ops.get(1).and_then(|r| node(r)) else { continue };
                let Some(ty) = refs(st).get(1).and_then(|r| node(r)) else { continue };
                let t_ops = refs(ty);
                let kind = match t_ops.first().map(String::as_str) {
                    Some("!\"air.texture_1d_type\"") => "texture1d",
                    Some("!\"air.texture_1d_array_type\"") => "texture1d_array",
                    Some("!\"air.texture_2d_type\"") => "texture2d",
                    Some("!\"air.texture_2d_array_type\"") => "texture2d_array",
                    Some("!\"air.texture_3d_type\"") => "texture3d",
                    Some("!\"air.texture_cube_type\"") => "texturecube",
                    _ => continue,
                };
                let elem = match t_ops.get(4).and_then(|r| node(r)).map(|b| refs(b)).and_then(|o| o.first().cloned()).as_deref() {
                    Some("!\"air.half_type\"") => "half",
                    Some("!\"air.int_type\"") | Some("!\"air.signed_int_type\"") => "int",
                    Some("!\"air.unsigned_int_type\"") => "uint",
                    _ => "float",
                };
                let access = t_ops.get(5).map(|s| s.trim_start_matches("!\"").trim_end_matches('"').to_string()).unwrap_or_else(|| "sample".into());
                let (keyword, word) = match access.as_str() {
                    "read" => ("air.read", "read"),
                    "write" => ("air.write", "write"),
                    "read_write" => ("air.read_write", "read_write"),
                    _ => ("air.sample", "sample"),
                };
                result.insert(i, TextureKind { type_name: format!("{kind}<{elem}, {word}>"), access: keyword });
            }
        }
    }
    result
}

fn addrspace_of(ty: &str) -> Option<u32> {
    if ty == "ptr" {
        return Some(0);
    }
    ty.strip_prefix("ptr addrspace(").and_then(|r| r.strip_suffix(')')).and_then(|n| n.parse().ok())
}

/// `<N x i32>` -> N, `i32` -> 1.
fn uint_width(ty: &str) -> Option<u32> {
    if ty == "i32" {
        return Some(1);
    }
    ty.strip_prefix('<').and_then(|r| r.strip_suffix(" x i32>")).and_then(|n| n.parse().ok())
}

fn metal_uint_name(ty: &str) -> &'static str {
    match uint_width(ty) {
        Some(3) => "uint3",
        Some(2) => "uint2",
        _ => "uint",
    }
}

/// The member types of a named struct from its definition line (`%"n" = type { a, b }`), None when `ty` is not a named struct of the given definitions.
fn struct_members(types: &BTreeMap<String, String>, ty: &str) -> Option<Vec<String>> {
    let line = types.get(ty)?;
    let body = &line[line.find('{')? + 1..line.rfind('}')?];
    let (mut depth, mut cur, mut out) = (0i32, String::new(), Vec::new());
    for c in body.chars() {
        match c {
            '<' | '{' | '[' | '(' => depth += 1,
            '>' | '}' | ']' | ')' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    Some(out)
}

struct Writer<'a> {
    nodes: &'a [Node],
    callees: &'a BTreeMap<String, Callee>,
    types: &'a BTreeMap<String, String>,
    body: String,
    tmp: usize,
    done: Vec<bool>,
    values: Vec<Option<(String, String)>>, // node -> (value, type)
    packs: Vec<Option<Vec<(String, String)>>>, // node -> the members of the struct it builds (a sampler builder is not called: its members go straight to the consumer)
    pointee: Vec<Option<String>>,              // node -> the type behind its value, when the value is the address of an sret slot
    inputs: BTreeMap<u32, String>,             // argument index -> type, for a stitched function
    allocas: String,                           // the stack slots, written at the top of the entry block
    b: Bindings,
}

impl Writer<'_> {
    fn fresh(&mut self) -> String {
        self.tmp += 1;
        format!("%t{}", self.tmp)
    }

    /// The builtin value converted to `want` (a uint, uint2 or uint3 of the callee): the kernel parameter takes the type of its first use, later uses are shuffled to their width.
    fn builtin(&mut self, which: u32, want: &str) -> Result<String, String> {
        let slot = if which == 5 { &mut self.b.tpig } else { &mut self.b.tpitg };
        let have = slot.get_or_insert_with(|| want.to_string()).clone();
        let param = if which == 5 { "%tpig" } else { "%tpitg" };
        if have == want {
            return Ok(param.to_string());
        }
        let (hw, ww) = (uint_width(&have).ok_or("a thread position of an unknown type")?, uint_width(want).ok_or("a thread position of an unknown type")?);
        let v = self.fresh();
        if ww == 1 {
            writeln!(self.body, "  {v} = extractelement {have} {param}, i64 0").unwrap();
        } else if hw == 1 {
            let lanes: Vec<String> = (0..ww).map(|i| if i == 0 { "i32 0".into() } else { "i32 poison".into() }).collect();
            let w1 = self.fresh();
            writeln!(self.body, "  {w1} = insertelement <1 x i32> poison, i32 {param}, i64 0").unwrap();
            writeln!(self.body, "  {v} = shufflevector <1 x i32> {w1}, <1 x i32> poison, <{ww} x i32> <{}>", lanes.join(", ")).unwrap();
        } else {
            let lanes: Vec<String> = (0..ww).map(|i| if i < hw { format!("i32 {i}") } else { "i32 poison".into() }).collect();
            writeln!(self.body, "  {v} = shufflevector {have} {param}, {have} poison, <{ww} x i32> <{}>", lanes.join(", ")).unwrap();
        }
        Ok(v)
    }

    fn buffer(&mut self, bind: u32, space: u32) -> Result<String, String> {
        let s = self.b.buffers.entry(bind).or_insert(space);
        if space == 1 {
            *s = 1;
        }
        Ok(format!("%buf{bind}"))
    }

    fn emit(&mut self, i: usize, depth: usize) -> Result<(), String> {
        if self.done[i] {
            return Ok(());
        }
        if depth > self.nodes.len() {
            return Err("the stitching graph has a cycle".into());
        }
        let nodes = self.nodes;
        let callees = self.callees;
        let node = &nodes[i];
        for &d in &node.deps {
            self.emit(d, depth + 1)?;
        }
        let Some(name) = node.name.clone() else {
            // early return: the condition is a node of type i1 (a bool)
            self.emit(node.condition, depth + 1)?;
            let (v, ty) = self.values[node.condition].clone().ok_or("an early return whose condition has no value")?;
            if ty != "i1" {
                return Err(format!("an early return on a value of type {ty}"));
            }
            writeln!(self.body, "  br i1 {v}, label %done, label %after{i}\nafter{i}:").unwrap();
            self.done[i] = true;
            return Ok(());
        };
        let callee = callees.get(&name).ok_or_else(|| format!("node {i} calls {name}, which is not among the stitched library's functions"))?;
        let args = node.args.clone();
        for a in &args {
            if let Arg::Node(n) = a {
                self.emit(*n, depth + 1)?;
            }
        }
        // A node that returns a named struct, passed to a callee that takes the struct's members as separate parameters (coreimage::Sampler): the members are extracted.
        let mut items: Vec<(Option<&Arg>, Option<(String, String)>)> = Vec::new();
        for a in &args {
            if let Arg::Node(n) = a {
                if let Some(leaves) = self.packs[*n].clone() {
                    items.extend(leaves.into_iter().map(|l| (None, Some(l))));
                    continue;
                }
                let (mut v, mut ty) = self.values[*n].clone().ok_or_else(|| format!("node {n} has no value (it returns void) but {name} takes it"))?;
                let want = callee.params.get(items.len()).cloned().unwrap_or_default();
                // the address of an sret slot, where the callee takes the value: loaded
                if let Some(t) = self.pointee[*n].clone().filter(|_| want != "ptr") {
                    let l = self.fresh();
                    writeln!(self.body, "  {l} = load {t}, ptr {v}, align 16").unwrap();
                    (v, ty) = (l, t);
                }
                // a value where the callee takes its address (a struct by reference): put in a slot of its own
                if want == "ptr" && ty != "ptr" {
                    let s = self.fresh();
                    writeln!(self.allocas, "  {s} = alloca {ty}, align 16").unwrap();
                    writeln!(self.body, "  store {ty} {v}, ptr {s}, align 16").unwrap();
                    (v, ty) = (s, "ptr".to_string());
                }
                let direct = want == ty;
                if direct {
                    items.push((None, Some((v, ty))));
                    continue;
                }
                {
                    if let Some(members) = struct_members(self.types, &ty) {
                        for (mi, mt) in members.iter().enumerate() {
                            let e = self.fresh();
                            writeln!(self.body, "  {e} = extractvalue {ty} {v}, {mi}").unwrap();
                            // a member that is itself a struct around one pointer: the pointer
                            if let Some(inner) = struct_members(self.types, mt).filter(|m| m.len() == 1 && m[0].starts_with("ptr")) {
                                let p = self.fresh();
                                writeln!(self.body, "  {p} = extractvalue {mt} {e}, 0").unwrap();
                                items.push((None, Some((p, inner[0].clone()))));
                            } else {
                                items.push((None, Some((e, mt.clone()))));
                            }
                        }
                        continue;
                    }
                }
                items.push((None, Some((v, ty))));
                continue;
            }
            items.push((Some(a), None));
        }
        if items.len() != callee.params.len() {
            return Err(format!("node {i} passes {} arguments to {name}, which takes {}", items.len(), callee.params.len()));
        }
        let mut list = Vec::new();
        for (k, (a, leaf)) in items.iter().enumerate() {
            let want = callee.params[k].clone();
            if let Some((v, ty)) = leaf {
                let v = if *ty == want {
                    v.clone()
                } else if struct_members(self.types, &want).map_or(false, |m| m.len() == 1 && m[0] == *ty) {
                    let w = self.fresh();
                    writeln!(self.body, "  {w} = insertvalue {want} poison, {ty} {v}, 0").unwrap();
                    w
                } else {
                    return Err(format!("{name} takes {want} where a member of type {ty} is passed"));
                };
                list.push(format!("{want} {v}"));
                continue;
            }
            let a = a.unwrap();
            let v = match a {
                Arg::Node(n) => {
                    let (v, ty) = self.values[*n].clone().ok_or_else(|| format!("node {n} has no value (it returns void) but {name} takes it"))?;
                    if ty != want {
                        return Err(format!("node {n} returns {ty} but {name} takes {want}"));
                    }
                    v
                }
                Arg::BufferAddress { bind, offset, deref } => {
                    let space = if *deref { 2 } else { addrspace_of(&want).ok_or_else(|| format!("{name} takes {want} for a buffer address"))? };
                    if !*deref && space != 1 && space != 2 {
                        return Err(format!("{name} takes a buffer address in address space {space}"));
                    }
                    let buf = self.buffer(*bind, space)?;
                    let p = self.fresh();
                    writeln!(self.body, "  {p} = getelementptr inbounds i8, ptr addrspace({space}) {buf}, i64 {offset}").unwrap();
                    if !*deref {
                        p
                    } else if want.starts_with('%') || want.starts_with('{') {
                        return Err(format!("{name} takes a value of type {want} from a buffer; structures are not supported"));
                    } else if want == "i1" {
                        let byte = self.fresh();
                        let v = self.fresh();
                        writeln!(self.body, "  {byte} = load i8, ptr addrspace({space}) {p}, align 1\n  {v} = icmp ne i8 {byte}, 0").unwrap();
                        v
                    } else {
                        let v = self.fresh();
                        writeln!(self.body, "  {v} = load {want}, ptr addrspace({space}) {p}, align 4").unwrap();
                        v
                    }
                }
                Arg::Buffer(bind) => {
                    let space = addrspace_of(&want).ok_or_else(|| format!("{name} takes {want} for a buffer"))?;
                    if space != 1 && space != 2 {
                        return Err(format!("{name} takes a buffer in address space {space}"));
                    }
                    self.buffer(*bind, space)?
                }
                Arg::Texture(t) => {
                    if want != "ptr addrspace(1)" {
                        return Err(format!("{name} takes {want} for a texture"));
                    }
                    let kind = callee.textures.get(&k).cloned().ok_or_else(|| format!("{name} parameter {k} is a texture without stitching metadata"))?;
                    if let Some(old) = self.b.textures.get(t) {
                        if old.type_name != kind.type_name {
                            return Err(format!("texture {t} is used as {} and as {}", old.type_name, kind.type_name));
                        }
                    }
                    self.b.textures.insert(*t, kind);
                    format!("%tex{t}")
                }
                Arg::Sampler(s) => {
                    if want != "ptr addrspace(2)" {
                        return Err(format!("{name} takes {want} for a sampler"));
                    }
                    self.b.samplers.insert(*s, ());
                    format!("%smp{s}")
                }
                Arg::Tpig => self.builtin(5, &want)?,
                Arg::Tpitg => self.builtin(6, &want)?,
                Arg::Input(k) => {
                    if let Some(old) = self.inputs.insert(*k, want.clone()) {
                        if old != want {
                            return Err(format!("argument {k} of the stitched function is used as {old} and as {want}"));
                        }
                    }
                    format!("%in{k}")
                }
            };
            list.push(format!("{want} {v}"));
        }
        if let Some(t) = &callee.sret {
            let s = format!("%s{i}");
            writeln!(self.allocas, "  {s} = alloca {t}, align 16").unwrap();
            list.insert(0, format!("ptr {s}"));
            writeln!(self.body, "  call void @\"{name}\"({})", list.join(", ")).unwrap();
            self.values[i] = Some((s, "ptr".to_string()));
            self.pointee[i] = Some(t.clone());
        } else if name == SAMPLER_BUILDER && items.len() == callee.params.len() {
            self.packs[i] = Some(list.iter().map(|e| { let (t, v) = e.rsplit_once(' ').unwrap_or(("", e)); (v.to_string(), t.to_string()) }).collect());
        } else if callee.ret == "void" {
            writeln!(self.body, "  call void @\"{name}\"({})", list.join(", ")).unwrap();
        } else {
            let v = format!("%n{i}");
            writeln!(self.body, "  {v} = call {} @\"{name}\"({})", callee.ret, list.join(", ")).unwrap();
            self.values[i] = Some((v, callee.ret.clone()));
        }
        self.done[i] = true;
        Ok(())
    }
}

fn stitch(kernel: &str, fns: &[(String, Vec<u8>)], nodes: &[Node]) -> Result<String, String> {
    if kernel.is_empty() || kernel.contains('"') || kernel.contains('\\') {
        return Err(format!("kernel name {kernel:?} cannot be used"));
    }
    let l = llvmc::llvm().ok_or("libLLVM.dylib cannot be loaded next to the translator: stitching needs it")?;
    let mut ctx = Ctx::new(l);
    // the callees that the graph uses, each parsed once
    let mut used: Vec<&str> = nodes.iter().filter_map(|n| n.name.as_deref()).collect();
    used.sort();
    used.dedup();
    let mut modules = Vec::new();
    let mut callees = BTreeMap::new();
    let mut type_defs: BTreeMap<String, String> = BTreeMap::new();
    let (mut layout, mut triple) = (String::new(), String::new());
    for name in &used {
        let (_, bc) = fns.iter().find(|(n, _)| n == name).ok_or_else(|| format!("the graph calls {name}, which is not among the stitched library's functions"))?;
        // bitcode, or LLVM text (the tests write their callees as text)
        let m = if bc.starts_with(b"BC\xC0\xDE") || bc.starts_with(&[0xDE, 0xC0, 0x17, 0x0B]) { ctx.parse_bitcode(bc, name)? } else { ctx.parse_text(&String::from_utf8_lossy(bc), name)? };
        let (ret, params) = ctx.signature(m, name).ok_or_else(|| format!("the module of {name} does not define it"))?;
        let (ret, params): (String, Vec<String>) = (norm_type(&ret), params.iter().map(|t| norm_type(t)).collect());
        let text = ctx.print(m);
        // a parameter or result of a named type: the kernel text defines the type again (the linker merges it with the callee's)
        for l in text.lines().filter(|l| l.starts_with('%') && l.contains(" = type ")) {
            if let Some(n) = l.split(" = type ").next() {
                type_defs.entry(norm_type(n)).or_insert_with(|| norm_types_in(l));
            }
        }
        let (params, sret) = split_sret(&text, name, params);
        callees.insert(name.to_string(), Callee { ret, params, sret, textures: texture_params(&text, name) });
        if layout.is_empty() {
            layout = ctx.data_layout(m);
            triple = ctx.target(m);
        }
        modules.push(m);
    }
    let mut w = Writer::new(nodes, &callees, &type_defs);
    for i in 0..nodes.len() {
        w.emit(i, 0)?;
    }
    // the kernel's parameters and their argument metadata, in a fixed order: buffers, textures, samplers, builtins
    let mut params = Vec::new();
    let mut md_args = Vec::new();
    let mut md_lines = Vec::new();
    let mut next_md = 3usize; // !0 kernel, !1 empty, !2 argument list
    let mut add = |param: String, md: String, params: &mut Vec<String>| {
        let idx = params.len();
        params.push(param);
        md_lines.push(format!("!{next_md} = !{{i32 {idx}, {md}}}"));
        md_args.push(format!("!{next_md}"));
        next_md += 1;
    };
    for (&bind, &space) in &w.b.buffers {
        let access = if space == 1 { "air.read_write" } else { "air.read" };
        add(
            format!("ptr addrspace({space}) noundef \"air-buffer-no-alias\" %buf{bind}"),
            format!("!\"air.buffer\", !\"air.location_index\", i32 {bind}, i32 1, !\"{access}\", !\"air.address_space\", i32 {space}, !\"air.arg_type_size\", i32 1, !\"air.arg_type_align_size\", i32 1, !\"air.arg_type_name\", !\"uchar\", !\"air.arg_name\", !\"buffer{bind}\""),
            &mut params,
        );
    }
    for (&t, k) in &w.b.textures {
        add(
            format!("ptr addrspace(1) %tex{t}"),
            format!("!\"air.texture\", !\"air.location_index\", i32 {t}, i32 1, !\"{}\", !\"air.arg_type_name\", !\"{}\", !\"air.arg_name\", !\"texture{t}\"", k.access, k.type_name),
            &mut params,
        );
    }
    for &s in w.b.samplers.keys() {
        add(
            format!("ptr addrspace(2) %smp{s}"),
            format!("!\"air.sampler\", !\"air.location_index\", i32 {s}, i32 1, !\"air.arg_type_name\", !\"sampler\", !\"air.arg_name\", !\"sampler{s}\""),
            &mut params,
        );
    }
    if let Some(t) = w.b.tpig.clone() {
        add(format!("{t} noundef %tpig"), format!("!\"air.thread_position_in_grid\", !\"air.arg_type_name\", !\"{}\", !\"air.arg_name\", !\"tpig\"", metal_uint_name(&t)), &mut params);
    }
    if let Some(t) = w.b.tpitg.clone() {
        add(format!("{t} noundef %tpitg"), format!("!\"air.thread_position_in_threadgroup\", !\"air.arg_type_name\", !\"{}\", !\"air.arg_name\", !\"tpitg\"", metal_uint_name(&t)), &mut params);
    }
    let mut text = String::new();
    writeln!(text, "target datalayout = \"{layout}\"\ntarget triple = \"{triple}\"\n").unwrap();
    for l in type_defs.values() {
        writeln!(text, "{l}").unwrap();
    }
    write_declares(&mut text, &callees);
    writeln!(text, "\ndefine void @\"{kernel}\"({}) {{\nentry:\n{}{}  br label %done\ndone:\n  ret void\n}}\n", params.join(", "), w.allocas, w.body).unwrap();
    writeln!(text, "!air.kernel = !{{!0}}\n!0 = !{{ptr @\"{kernel}\", !1, !2}}\n!1 = !{{}}\n!2 = !{{{}}}", md_args.join(", ")).unwrap();
    for line in &md_lines {
        writeln!(text, "{line}").unwrap();
    }
    if std::env::var_os("RN_AIR_DEBUG").is_some() {
        eprintln!("stitched kernel before linking:\n{text}");
    }
    let dest = ctx.parse_text(&text, kernel)?;
    for (m, name) in modules.into_iter().zip(&used) {
        if *name != SAMPLER_BUILDER {
            ctx.link(dest, m)?;
        }
    }
    ctx.drop_unused_internals(dest);
    // `!air.visible` lists the stitchable functions (for a later stitching); the kernel is not one, and the translator wants only its own entry described
    // The stitching traits (`load_argument`, `store_return_value`, ...) stay alive through `!air.visible`; with that list gone they are dead, and the translator is not asked to read them.
    let first = ctx.print(dest);
    let without_visible: String = first.lines().filter(|l| !l.starts_with("!air.visible =")).flat_map(|l| [l, "\n"]).collect();
    let dest2 = ctx.parse_text(&without_visible, kernel)?;
    // The callees become part of the kernel: a pointer into the constant buffer then reaches its loads as one address computation, which the translator can follow.
    ctx.run_passes(dest2, "cgscc(inline)")?;
    ctx.drop_unused_internals(dest2);
    let printed = unwrap_resource_structs(&matrix_geps_to_bytes(&ctx.print(dest2)));
    // The static initializers of the callee modules (`@llvm.global_ctors`; a function constant's value is copied into a global by one, as in CIColorCube.metal) run at the start of a
    // kernel in Metal. The translator drops `@llvm.global_ctors`, so the kernel calls them itself, first thing.
    let ctors: Vec<String> = printed
        .lines()
        .filter(|l| l.starts_with("define ") && l.contains("section \"air.static_init\""))
        .filter_map(|l| {
            let at = l.find('@')? + 1;
            let rest = &l[at..];
            let name = if let Some(q) = rest.strip_prefix('"') { q[..q.find('"')?].to_string() } else { rest[..rest.find('(')?].to_string() };
            Some(name)
        })
        .collect();
    let mut out = String::with_capacity(printed.len() + 64 * ctors.len());
    let (mut in_kernel, mut inserted) = (false, false);
    for l in printed.lines() {
        if l.starts_with("!air.visible =") {
            continue;
        }
        if l.starts_with("define ") && (l.contains(&format!("@\"{kernel}\"(")) || l.contains(&format!("@{kernel}("))) {
            in_kernel = true;
        }
        out.push_str(l);
        out.push('\n');
        if in_kernel && !inserted && l == "entry:" {
            for c in &ctors {
                writeln!(out, "  call void @\"{c}\"()").unwrap();
            }
            inserted = true;
        }
    }
    Ok(out)
}

impl<'a> Writer<'a> {
    fn new(nodes: &'a [Node], callees: &'a BTreeMap<String, Callee>, types: &'a BTreeMap<String, String>) -> Self {
        let n = nodes.len();
        Writer { nodes, callees, types, body: String::new(), tmp: 0, done: vec![false; n], values: vec![None; n], packs: vec![None; n], pointee: vec![None; n], inputs: BTreeMap::new(), allocas: String::new(), b: Bindings::default() }
    }
}

fn write_declares(text: &mut String, callees: &BTreeMap<String, Callee>) {
    for (name, c) in callees.iter().filter(|(n, _)| n.as_str() != SAMPLER_BUILDER) {
        let params = c.sret.iter().map(|_| "ptr".to_string()).chain(c.params.iter().cloned()).collect::<Vec<_>>();
        writeln!(text, "declare {} @\"{name}\"({})", c.ret, params.join(", ")).unwrap();
    }
}

/// The parameter list of `define ... @name(` in a module's text, as written.
fn define_params<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let (plain, quoted) = (format!("@{name}("), format!("@\"{name}\"("));
    let line = text.lines().find(|l| l.starts_with("define ") && (l.contains(&plain) || l.contains(&quoted)))?;
    let at = line.find(&plain).map(|a| a + plain.len()).or_else(|| line.find(&quoted).map(|a| a + quoted.len()))?;
    let (mut depth, rest) = (0i32, &line[at..]);
    for (i, c) in rest.char_indices() {
        match c {
            '(' | '<' | '{' | '[' => depth += 1,
            ')' if depth == 0 => return Some(&rest[..i]),
            ')' | '>' | '}' | ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// `params` without the first one when that one is `ptr sret(%T)`, and `%T` (normalized).
fn split_sret(text: &str, name: &str, params: Vec<String>) -> (Vec<String>, Option<String>) {
    let first = define_params(text, name).map(|p| {
        let mut depth = 0i32;
        let end = p.char_indices().find(|&(_, c)| {
            match c {
                '(' | '<' | '{' | '[' => depth += 1,
                ')' | '>' | '}' | ']' => depth -= 1,
                _ => {}
            }
            c == ',' && depth == 0
        });
        p[..end.map_or(p.len(), |(i, _)| i)].to_string()
    });
    let sret = first.as_deref().and_then(|f| f.find("sret(").map(|a| &f[a + 5..])).and_then(|r| {
        let mut depth = 0i32;
        r.char_indices().find(|&(_, c)| {
            match c {
                '(' | '<' | '{' | '[' => depth += 1,
                ')' | '>' | '}' | ']' => depth -= 1,
                _ => {}
            }
            depth < 0
        }).map(|(i, _)| norm_type(&r[..i]))
    });
    match sret {
        Some(t) if !params.is_empty() => (params[1..].to_vec(), Some(t)),
        _ => (params, None),
    }
}

/// Every reference to the global `@from` (plain or quoted) renamed `@"to"`.
fn rename_global(text: &str, from: &str, to: &str) -> String {
    let quoted = format!("@\"{from}\"");
    let plain = format!("@{from}");
    let ident = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'$' | b'-');
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let b = text.as_bytes();
    while i < b.len() {
        if text[i..].starts_with(&quoted) {
            out.push_str(&format!("@\"{to}\""));
            i += quoted.len();
        } else if text[i..].starts_with(&plain) && !b.get(i + plain.len()).is_some_and(|&c| ident(c)) {
            out.push_str(&format!("@\"{to}\""));
            i += plain.len();
        } else {
            let c = text[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// A stitchable function of a DAG: `name` is how the DAG calls it (the specialized name, `read_0_268435488__f`), `symbol` the function in its bitcode (`read_f`), `consts` the
/// function constants it was specialized with (index, or name when the index is negative; value bytes).
pub struct DagFunction {
    pub name: String,
    pub symbol: String,
    pub bitcode: Vec<u8>,
    pub consts: Vec<(i32, String, Vec<u8>)>,
}

/// The module of one stitchable function of a DAG, made to sit next to others in one module: its function constants are built in (two specializations of one function differ only
/// there), the constants' globals are renamed so that the kernel's own specialization does not see them, its `!air.*` lists that a kernel module would merge are taken out and the
/// function is renamed to the name the DAG calls it by.
fn dag_callee_module(ctx: &mut Ctx, f: &DagFunction) -> Result<llvmc::P, String> {
    let bc = &f.bitcode;
    let m = if bc.starts_with(b"BC\xC0\xDE") || bc.starts_with(&[0xDE, 0xC0, 0x17, 0x0B]) { ctx.parse_bitcode(bc, &f.name)? } else { ctx.parse_text(&String::from_utf8_lossy(bc), &f.name)? };
    let mut text = ctx.print(m);
    let declared = metal2vulkan::meta::parse_function_constants(&text);
    let mut values = Vec::new();
    for (index, name, data) in &f.consts {
        let idx = if *index >= 0 { Some(*index as u32) } else { declared.iter().find(|c| c.name == *name).map(|c| c.index) };
        if let Some(i) = idx {
            if declared.iter().any(|c| c.index == i) {
                values.push((i, data.clone()));
            }
        }
    }
    text = metal2vulkan::specialize_air_function_constants_defaulting(&text, &values).map_err(|e| format!("{}: {e}", f.name))?.into_owned();
    let mut cleaned = String::with_capacity(text.len());
    for l in text.lines() {
        if l.starts_with("!air.function_constants =") || l.starts_with("!air.visible =") {
            continue;
        }
        let l = if l.contains("MTL_FC_INIT_") { l.replace("MTL_FC_INIT_", "MTL_FCB_").replace("externally_initialized ", "") } else { l.to_string() };
        cleaned.push_str(&l);
        cleaned.push('\n');
    }
    let renamed = if f.symbol != f.name { rename_global(&cleaned, &f.symbol, &f.name) } else { cleaned };
    let m2 = ctx.parse_text(&renamed, &f.name)?;
    // the static initializer that copies a constant's value into the global the code reads, evaluated now that the value is known
    ctx.run_passes(m2, "globalopt")?;
    Ok(m2)
}

/// Every function definition but `keep` made internal (the modules of several stitched functions are linked into one kernel, each with its copy of the callees).
fn internalize_others(text: &str, keep: &str) -> String {
    let (plain, quoted) = (format!("@{keep}("), format!("@\"{keep}\"("));
    let mut out = String::with_capacity(text.len());
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix("define ") {
            if !l.contains(&plain) && !l.contains(&quoted) {
                let mut r = rest;
                for k in ["internal ", "private ", "linkonce_odr ", "linkonce ", "weak_odr ", "weak ", "available_externally ", "external "] {
                    if let Some(x) = r.strip_prefix(k) {
                        r = x;
                        break;
                    }
                }
                out.push_str("define internal ");
                out.push_str(r);
                out.push('\n');
                continue;
            }
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// A DAG of MetalPerformanceShaders (`newLibraryWithDAG:functions:error:`) as one function `function`: its arguments are the DAG's `INPUT(n)`, it returns the value of node
/// `output` (or nothing), and the callees are linked into it, made internal. The result is LLVM text, which `link_visible` puts into the kernel that calls the function.
fn stitch_function(function: &str, fns: &[DagFunction], nodes: &[Node], output: Option<usize>) -> Result<String, String> {
    if function.is_empty() || function.contains('"') || function.contains('\\') {
        return Err(format!("function name {function:?} cannot be used"));
    }
    let l = llvmc::llvm().ok_or("libLLVM.dylib cannot be loaded next to the translator: stitching needs it")?;
    let mut ctx = Ctx::new(l);
    let mut used: Vec<&str> = nodes.iter().filter_map(|n| n.name.as_deref()).collect();
    used.sort();
    used.dedup();
    let mut modules = Vec::new();
    let mut callees = BTreeMap::new();
    let mut type_defs: BTreeMap<String, String> = BTreeMap::new();
    let (mut layout, mut triple) = (String::new(), String::new());
    for name in &used {
        let f = fns.iter().find(|f| f.name == *name).ok_or_else(|| format!("the DAG calls {name}, which is not among its functions"))?;
        let m = dag_callee_module(&mut ctx, f)?;
        let (ret, params) = ctx.signature(m, name).ok_or_else(|| format!("the module of {name} does not define it"))?;
        let (ret, params): (String, Vec<String>) = (norm_type(&ret), params.iter().map(|t| norm_type(t)).collect());
        let text = ctx.print(m);
        for l in text.lines().filter(|l| l.starts_with('%') && l.contains(" = type ")) {
            if let Some(n) = l.split(" = type ").next() {
                type_defs.entry(norm_type(n)).or_insert_with(|| norm_types_in(l));
            }
        }
        let (params, sret) = split_sret(&text, name, params);
        callees.insert(name.to_string(), Callee { ret, params, sret, textures: BTreeMap::new() });
        if layout.is_empty() {
            layout = ctx.data_layout(m);
            triple = ctx.target(m);
        }
        modules.push(m);
    }
    let mut w = Writer::new(nodes, &callees, &type_defs);
    for i in 0..nodes.len() {
        w.emit(i, 0)?;
    }
    if !w.b.buffers.is_empty() || !w.b.textures.is_empty() || !w.b.samplers.is_empty() || w.b.tpig.is_some() || w.b.tpitg.is_some() {
        return Err("a stitched function binds buffers, textures or thread positions: not supported".into());
    }
    let (mut ret_ty, mut ret_val) = ("void".to_string(), String::new());
    if let Some(o) = output {
        let (mut v, mut ty) = w.values[o].clone().ok_or("the output node of the DAG has no value")?;
        if let Some(t) = w.pointee[o].clone() {
            let l = w.fresh();
            writeln!(w.body, "  {l} = load {t}, ptr {v}, align 16").unwrap();
            (v, ty) = (l, t);
        }
        ret_ty = ty;
        ret_val = v;
    }
    let count = w.inputs.keys().next_back().map_or(0, |k| k + 1);
    let mut params = Vec::new();
    for k in 0..count {
        let t = w.inputs.get(&k).ok_or_else(|| format!("argument {k} of the DAG function {function} is not used: its type is unknown"))?;
        params.push(format!("{t} %in{k}"));
    }
    let mut text = String::new();
    writeln!(text, "target datalayout = \"{layout}\"\ntarget triple = \"{triple}\"\n").unwrap();
    for l in type_defs.values() {
        writeln!(text, "{l}").unwrap();
    }
    write_declares(&mut text, &callees);
    let ret = if ret_ty == "void" { "  ret void".to_string() } else { format!("  ret {ret_ty} {ret_val}") };
    writeln!(text, "\ndefine {ret_ty} @\"{function}\"({}) #0 {{\nentry:\n{}{}{ret}\n}}\n\nattributes #0 = {{ alwaysinline nounwind }}", params.join(", "), w.allocas, w.body).unwrap();
    if std::env::var_os("RN_AIR_DEBUG").is_some() {
        eprintln!("stitched DAG function before linking:\n{text}");
    }
    let dest = ctx.parse_text(&text, function)?;
    for m in modules {
        ctx.link(dest, m)?;
    }
    let internal = internalize_others(&ctx.print(dest), function);
    let dest2 = ctx.parse_text(&internal, function)?;
    ctx.run_passes(dest2, "cgscc(inline)")?;
    ctx.drop_unused_internals(dest2);
    Ok(ctx.print(dest2))
}

/// The kernel `kernel` (bitcode or text) with the visible functions it calls linked in (`linkedFunctions` of a compute pipeline descriptor): each of `fns` is a name and the LLVM
/// text that defines a function of that name (`stitch_function`). The kernel calls such a function through `@<name>.MTL_VISIBLE_FN_REF`, declared in section
/// `air.externally_defined`; a reference that none of `fns` defines becomes a function that returns zero (MetalPerformanceShaders' kernels refer to more than a pipeline links,
/// behind function constants that turn the calls off).
fn link_visible(kernel: &[u8], fns: &[(String, Vec<u8>)]) -> Result<String, String> {
    let l = llvmc::llvm().ok_or("libLLVM.dylib cannot be loaded next to the translator: linking needs it")?;
    let mut ctx = Ctx::new(l);
    let is_bc = |b: &[u8]| b.starts_with(b"BC\xC0\xDE") || b.starts_with(&[0xDE, 0xC0, 0x17, 0x0B]);
    let km = if is_bc(kernel) { ctx.parse_bitcode(kernel, "kernel")? } else { ctx.parse_text(&String::from_utf8_lossy(kernel), "kernel")? };
    // Everything is linked first, then the references are resolved in the whole module: a linked function can itself call another of `fns` (a stitched function calls a
    // visible function of its library that the plug-in found for it). A function given as bitcode is a visible function of a metallib, made ready as a DAG callee is
    // (its function constants take their defaults).
    for (name, t) in fns {
        let m = if is_bc(t) {
            // The kernel refers to a function by its specialized name (`custom_fn`), the module defines it under its own symbol (`clampToEdges_v1`): when the module does not
            // define `name` and defines one function, that function is the one, and it is renamed.
            let symbol = {
                let probe = ctx.parse_bitcode(t, name)?;
                let text = ctx.print(probe);
                let (plain, quoted) = (format!("@{name}("), format!("@\"{name}\"("));
                let all_defs: Vec<&str> = text.lines().filter(|l| l.starts_with("define ")).collect();
                // the visible function is the one with external linkage: its helpers are internal
                let defs: Vec<&str> = all_defs.iter().copied().filter(|l| !l.starts_with("define internal ") && !l.starts_with("define private ")).collect();
                if all_defs.iter().any(|l| l.contains(&plain) || l.contains(&quoted)) || defs.len() != 1 {
                    name.clone()
                } else {
                    let l = defs[0];
                    let at = l.find('@').unwrap_or(0) + 1;
                    let rest = &l[at..];
                    if let Some(q) = rest.strip_prefix('"') { q.split('"').next().unwrap_or(name).to_string() } else { rest.split('(').next().unwrap_or(name).to_string() }
                }
            };
            dag_callee_module(&mut ctx, &DagFunction { name: name.clone(), symbol, bitcode: t.clone(), consts: Vec::new() })?
        } else {
            ctx.parse_text(&String::from_utf8_lossy(t), name)?
        };
        ctx.link(km, m)?;
    }
    let mut text = ctx.print(km);
    for (name, _) in fns {
        let from = format!("{name}.MTL_VISIBLE_FN_REF");
        let (plain, quoted) = (format!("@{from}("), format!("@\"{from}\"("));
        // the reference's declaration goes; its uses then name the definition
        text = text.lines().filter(|l| !(l.starts_with("declare ") && (l.contains(&plain) || l.contains(&quoted)))).collect::<Vec<_>>().join("\n");
        text = rename_global(&text, &from, name);
    }
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if line.starts_with("!air.visible_function_references =") {
            continue;
        }
        if line.starts_with("declare ") && line.contains("section \"air.externally_defined\"") {
            if line.contains(".MTL_VISIBLE_FN_REF") {
                // declare <ret> @name(<params>) ... -> define internal <ret> @name(<params>) { ret <zero> }
                let rest = &line["declare ".len()..];
                let at = rest.find(" @").ok_or_else(|| format!("cannot read {line}"))?;
                let mut ret = rest[..at].to_string();
                for a in ["noundef ", "zeroext ", "signext ", "inreg ", "nonnull "] {
                    ret = ret.replace(a, "");
                }
                let tail = &rest[at + 1..];
                let open = tail.find('(').ok_or_else(|| format!("cannot read {line}"))?;
                let close = tail.rfind(')').ok_or_else(|| format!("cannot read {line}"))?;
                let body = if ret.trim() == "void" { "ret void".to_string() } else { format!("ret {} zeroinitializer", ret.trim()) };
                if std::env::var_os("RN_AIR_DEBUG").is_some() {
                    eprintln!("link_visible: {} is not given, it returns zero", &tail[..open]);
                }
                writeln!(out, "define internal {} {}({}) {{\n  {body}\n}}", ret.trim(), &tail[..open], &tail[open + 1..close]).unwrap();
            } else {
                out.push_str(&line.replace(" section \"air.externally_defined\"", ""));
                out.push('\n');
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    // The given functions become internal, so that the inliner takes them into their callers: the code that follows reads a pointer argument (a texture of the caller) only where it
    // is the caller's own parameter, and a call that stays leaves those pointers to a function of its own.
    {
        let mut internalized = String::with_capacity(out.len());
        for line in out.lines() {
            let mut l = line.to_string();
            if let Some(rest) = line.strip_prefix("define ") {
                if fns.iter().any(|(n, _)| rest.contains(&format!("@{n}(")) || rest.contains(&format!("@\"{n}\"("))) && !rest.starts_with("internal ") && !rest.starts_with("private ") {
                    l = format!("define internal {rest}");
                }
            }
            internalized.push_str(&l);
            internalized.push('\n');
        }
        out = internalized;
    }
    let dest = ctx.parse_text(&out, "kernel")?;
    ctx.run_passes(dest, "cgscc(inline)")?;
    ctx.drop_unused_internals(dest);
    Ok(ctx.print(dest))
}

/// The kernel `kernel` (bitcode or text) linked with the visible functions of its pipeline (`linkedFunctions`), `fns` in the order of the pipeline's function list, the function at
/// position k having the handle word k + 1 (0 is the null function). A kernel that reads a visible function table (`visible_function_table`) is specialized for the whole list: its
/// table parameter becomes a buffer of 64-bit handle words, one per slot, and every lookup dispatches on the word read there (`specialize_runtime_table_module`), so
/// `setFunction:atIndex:` after the pipeline exists is only a store into that buffer. A kernel without a table is linked as `link_visible` does it.
fn link_runtime(kernel: &[u8], fns: &[(String, Vec<u8>)]) -> Result<String, String> {
    let is_bc = |b: &[u8]| b.starts_with(b"BC\xC0\xDE") || b.starts_with(&[0xDE, 0xC0, 0x17, 0x0B]);
    let text_of = |b: &[u8], what: &str| -> Result<String, String> {
        if is_bc(b) {
            llvmc::bitcode_to_text(b).ok_or("libLLVM.dylib cannot be loaded next to the translator: linking needs it")?.map_err(|e| format!("{what}: {e}"))
        } else {
            Ok(String::from_utf8_lossy(b).into_owned())
        }
    };
    let kernel_ll = text_of(kernel, "kernel")?;
    if !kernel_ll.contains("air.visible_function_table") && !kernel_ll.contains("@air.get_function_pointer_visible_function_table(") {
        return link_visible(kernel, fns);
    }
    let mut candidates = Vec::with_capacity(fns.len());
    for (name, b) in fns {
        candidates.push((name.clone(), text_of(b, name)?));
    }
    let references = candidates
        .iter()
        .map(|(symbol, module_ll)| metal2vulkan::linked_functions::LinkedFunctionReference { symbol: symbol.clone(), module_ll: module_ll.clone() })
        .collect();
    metal2vulkan::specialize_runtime_table_module(&kernel_ll, metal2vulkan::passes::Stage::Kernel, references, &candidates)
}

/// `rn_air_link_visible` for a pipeline whose kernel reads visible function tables: see `link_runtime`. The text it returns goes to rn_air_translate_stage_fc in place of the
/// kernel's bitcode. Returns 0 and a text released with free(), or a reason in `err`.
///
/// # Safety
/// `kernel` points to `bytes` bytes; `fns` to `nfns` entries.
#[no_mangle]
pub unsafe extern "C" fn rn_air_link_runtime(
    kernel: *const c_void,
    bytes: usize,
    fns: *const RnAirStitchFunction,
    nfns: u32,
    text: *mut *mut c_char,
    text_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let outcome = std::panic::catch_unwind(|| -> Result<String, String> {
        if kernel.is_null() || bytes == 0 || (nfns > 0 && fns.is_null()) {
            return Err("null argument".into());
        }
        let k = std::slice::from_raw_parts(kernel as *const u8, bytes);
        let fs: Vec<(String, Vec<u8>)> = std::slice::from_raw_parts(fns, nfns as usize)
            .iter()
            .map(|f| (cstr(f.name), if f.bitcode.is_null() { Vec::new() } else { std::slice::from_raw_parts(f.bitcode as *const u8, f.bytes).to_vec() }))
            .collect();
        link_runtime(k, &fs)
    });
    finish(outcome, text, text_bytes, err, errlen)
}

extern "C" {
    fn malloc(n: usize) -> *mut c_void;
}

unsafe fn put_text(s: String, text: *mut *mut c_char, text_bytes: *mut usize) -> bool {
    let p = malloc(s.len() + 1) as *mut u8;
    if p.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
    *p.add(s.len()) = 0;
    *text = p as *mut c_char;
    *text_bytes = s.len();
    true
}

unsafe fn write_err(err: *mut c_char, errlen: usize, msg: &str) {
    if !err.is_null() && errlen > 0 {
        let b = msg.as_bytes();
        let k = b.len().min(errlen - 1);
        std::ptr::copy_nonoverlapping(b.as_ptr(), err as *mut u8, k);
        *err.add(k) = 0;
    }
}

unsafe fn finish(outcome: std::thread::Result<Result<String, String>>, text: *mut *mut c_char, text_bytes: *mut usize, err: *mut c_char, errlen: usize) -> i32 {
    match outcome {
        Ok(Ok(s)) => {
            if put_text(s, text, text_bytes) {
                0
            } else {
                write_err(err, errlen, "out of memory");
                1
            }
        }
        Ok(Err(e)) => {
            write_err(err, errlen, &e);
            1
        }
        Err(_) => {
            write_err(err, errlen, "the stitcher panicked");
            1
        }
    }
}

unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
}

unsafe fn read_nodes(nodes: *const RnAirStitchNode, nnodes: u32, allow_inputs: bool) -> Result<Vec<Node>, String> {
    let n = nnodes as usize;
    let mut ns = Vec::with_capacity(n);
    if n == 0 {
        return Ok(ns);
    }
    for (i, rn) in std::slice::from_raw_parts(nodes, n).iter().enumerate() {
        let name = if rn.name.is_null() { None } else { Some(CStr::from_ptr(rn.name).to_string_lossy().into_owned()).filter(|s| !s.is_empty()) };
        let check = |j: u32| -> Result<usize, String> { if (j as usize) < n && j as usize != i { Ok(j as usize) } else { Err(format!("node {i} refers to node {j}")) } };
        let mut args = Vec::new();
        let raw = if rn.nargs == 0 { &[][..] } else { std::slice::from_raw_parts(rn.args, rn.nargs as usize) };
        for a in raw {
            args.push(match a.kind {
                0 => Arg::Node(check(a.a)?),
                1 => Arg::BufferAddress { bind: a.a, offset: a.b, deref: a.c != 0 },
                2 => Arg::Buffer(a.a),
                3 => Arg::Texture(a.a),
                4 => Arg::Sampler(a.a),
                5 => Arg::Tpig,
                6 => Arg::Tpitg,
                7 => return Err("threadgroup memory inputs are not supported".into()),
                8 => return Err("imageblock inputs are not supported".into()),
                9 if allow_inputs => Arg::Input(a.a),
                9 => return Err("graph argument inputs are not supported".into()),
                k => return Err(format!("argument kind {k}")),
            });
        }
        let mut deps = Vec::new();
        if rn.ndeps > 0 {
            for &d in std::slice::from_raw_parts(rn.deps, rn.ndeps as usize) {
                deps.push(check(d)?);
            }
        }
        let condition = if name.is_none() { check(rn.condition)? } else { 0 };
        ns.push(Node { name, condition, args, deps });
    }
    Ok(ns)
}

/// A stitchable function of a DAG for `rn_air_stitch_function` (see `DagFunction`).
#[repr(C)]
pub struct RnAirDagFunction {
    pub name: *const c_char,
    pub symbol: *const c_char,
    pub bitcode: *const c_void,
    pub bytes: usize,
    pub consts: *const crate::RnAirConst,
    pub nconsts: u32,
}

/// The LLVM text of the function `function` of a DAG (`stitch_function`): `nodes` as for rn_air_stitch, with argument kind 9 for the function's argument `a`; `output` is the node
/// whose value the function returns, or negative for none. Returns 0 and a text released with free(), or a reason in `err`.
///
/// # Safety
/// As rn_air_stitch.
#[no_mangle]
pub unsafe extern "C" fn rn_air_stitch_function(
    function: *const c_char,
    fns: *const RnAirDagFunction,
    nfns: u32,
    nodes: *const RnAirStitchNode,
    nnodes: u32,
    output: i32,
    text: *mut *mut c_char,
    text_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let outcome = std::panic::catch_unwind(|| -> Result<String, String> {
        if function.is_null() || (nfns > 0 && fns.is_null()) || (nnodes > 0 && nodes.is_null()) {
            return Err("null argument".into());
        }
        let mut fs = Vec::new();
        for f in std::slice::from_raw_parts(fns, nfns as usize) {
            let mut consts = Vec::new();
            for i in 0..f.nconsts as usize {
                let c = &*f.consts.add(i);
                let data = if c.data.is_null() || c.size == 0 { Vec::new() } else { std::slice::from_raw_parts(c.data, c.size as usize).to_vec() };
                consts.push((c.index, cstr(c.name), data));
            }
            let bitcode = if f.bitcode.is_null() { Vec::new() } else { std::slice::from_raw_parts(f.bitcode as *const u8, f.bytes).to_vec() };
            let name = cstr(f.name);
            let symbol = if f.symbol.is_null() { name.clone() } else { cstr(f.symbol) };
            fs.push(DagFunction { name, symbol, bitcode, consts });
        }
        let ns = read_nodes(nodes, nnodes, true)?;
        let out = if output < 0 { None } else if (output as usize) < ns.len() { Some(output as usize) } else { return Err(format!("output node {output}")) };
        stitch_function(&cstr(function), &fs, &ns, out)
    });
    finish(outcome, text, text_bytes, err, errlen)
}

/// The LLVM text of the kernel in `kernel` (bitcode or text) with the visible functions `fns` linked in (`link_visible`: each `name` the function, `bitcode` its LLVM text). Pass
/// the result to rn_air_translate_stage_fc in place of the kernel's bitcode. Returns 0 and a text released with free(), or a reason in `err`.
///
/// # Safety
/// `kernel` points to `bytes` bytes; `fns` to `nfns` entries.
#[no_mangle]
pub unsafe extern "C" fn rn_air_link_visible(
    kernel: *const c_void,
    bytes: usize,
    fns: *const RnAirStitchFunction,
    nfns: u32,
    text: *mut *mut c_char,
    text_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let outcome = std::panic::catch_unwind(|| -> Result<String, String> {
        if kernel.is_null() || bytes == 0 || (nfns > 0 && fns.is_null()) {
            return Err("null argument".into());
        }
        let k = std::slice::from_raw_parts(kernel as *const u8, bytes);
        let fs: Vec<(String, Vec<u8>)> = std::slice::from_raw_parts(fns, nfns as usize)
            .iter()
            .map(|f| (cstr(f.name), if f.bitcode.is_null() { Vec::new() } else { std::slice::from_raw_parts(f.bitcode as *const u8, f.bytes).to_vec() }))
            .collect();
        link_visible(k, &fs)
    });
    finish(outcome, text, text_bytes, err, errlen)
}

/// Builds the LLVM text of the kernel `kernel` of a stitched library. Returns 0 on success, with `*text` a NUL-terminated string of `*text_bytes` bytes (without the NUL) that
/// the caller releases with free(); otherwise a one-line reason in `err`.
///
/// # Safety
/// The arrays must hold the counts given; every node's `args` and `deps` likewise; strings are NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn rn_air_stitch(
    kernel: *const c_char,
    fns: *const RnAirStitchFunction,
    nfns: u32,
    nodes: *const RnAirStitchNode,
    nnodes: u32,
    text: *mut *mut c_char,
    text_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let outcome = std::panic::catch_unwind(|| -> Result<String, String> {
        if kernel.is_null() || (nfns > 0 && fns.is_null()) || (nnodes > 0 && nodes.is_null()) {
            return Err("null argument".into());
        }
        let kernel = CStr::from_ptr(kernel).to_string_lossy().into_owned();
        let fs: Vec<(String, Vec<u8>)> = std::slice::from_raw_parts(fns, nfns as usize)
            .iter()
            .map(|f| {
                let name = if f.name.is_null() { String::new() } else { CStr::from_ptr(f.name).to_string_lossy().into_owned() };
                let bc = if f.bitcode.is_null() { Vec::new() } else { std::slice::from_raw_parts(f.bitcode as *const u8, f.bytes).to_vec() };
                (name, bc)
            })
            .collect();
        let n = nnodes as usize;
        let mut ns = Vec::with_capacity(n);
        for (i, rn) in std::slice::from_raw_parts(nodes, n).iter().enumerate() {
            let name = if rn.name.is_null() { None } else { Some(CStr::from_ptr(rn.name).to_string_lossy().into_owned()).filter(|s| !s.is_empty()) };
            let check = |j: u32| -> Result<usize, String> { if (j as usize) < n && j as usize != i { Ok(j as usize) } else { Err(format!("node {i} refers to node {j}")) } };
            let mut args = Vec::new();
            let raw = if rn.nargs == 0 { &[][..] } else { std::slice::from_raw_parts(rn.args, rn.nargs as usize) };
            for a in raw {
                args.push(match a.kind {
                    0 => Arg::Node(check(a.a)?),
                    1 => Arg::BufferAddress { bind: a.a, offset: a.b, deref: a.c != 0 },
                    2 => Arg::Buffer(a.a),
                    3 => Arg::Texture(a.a),
                    4 => Arg::Sampler(a.a),
                    5 => Arg::Tpig,
                    6 => Arg::Tpitg,
                    7 => return Err("threadgroup memory inputs are not supported".into()),
                    8 => return Err("imageblock inputs are not supported".into()),
                    9 => return Err("graph argument inputs are not supported".into()),
                    k => return Err(format!("argument kind {k}")),
                });
            }
            let mut deps = Vec::new();
            if rn.ndeps > 0 {
                for &d in std::slice::from_raw_parts(rn.deps, rn.ndeps as usize) {
                    deps.push(check(d)?);
                }
            }
            let condition = if name.is_none() { check(rn.condition)? } else { 0 };
            ns.push(Node { name, condition, args, deps });
        }
        stitch(&kernel, &fs, &ns)
    });
    let write_err = |msg: &str| {
        if !err.is_null() && errlen > 0 {
            let b = msg.as_bytes();
            let k = b.len().min(errlen - 1);
            std::ptr::copy_nonoverlapping(b.as_ptr(), err as *mut u8, k);
            *err.add(k) = 0;
        }
    };
    match outcome {
        Ok(Ok(s)) => {
            let p = malloc(s.len() + 1) as *mut u8;
            if p.is_null() {
                write_err("out of memory");
                return 1;
            }
            std::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
            *p.add(s.len()) = 0;
            *text = p as *mut c_char;
            *text_bytes = s.len();
            0
        }
        Ok(Err(e)) => {
            write_err(&e);
            1
        }
        Err(_) => {
            write_err("the stitcher panicked");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, args: Vec<Arg>, deps: Vec<usize>) -> Node {
        Node { name: Some(name.to_string()), condition: 0, args, deps }
    }

    // callees written the way the metallib's are: a named struct around pointers, returned by one function and taken member by member by another
    const BUILDER: &str = r#"
%"struct.coreimage::Sampler_h" = type { %"struct.metal::texture2d", %"struct.metal::sampler", <2 x float> }
%"struct.metal::texture2d" = type { ptr addrspace(1) }
%"struct.metal::sampler" = type { ptr addrspace(2) }
define %"struct.coreimage::Sampler_h" @_builder(ptr addrspace(1) %0, ptr addrspace(2) %1, <2 x float> noundef %2) {
  %a = insertvalue %"struct.coreimage::Sampler_h" poison, ptr addrspace(1) %0, 0, 0
  %b = insertvalue %"struct.coreimage::Sampler_h" %a, ptr addrspace(2) %1, 1, 0
  %c = insertvalue %"struct.coreimage::Sampler_h" %b, <2 x float> %2, 2
  ret %"struct.coreimage::Sampler_h" %c
}
"#;
    const CONSUMER: &str = r#"
%"struct.metal::texture2d.46" = type { ptr addrspace(1) }
%"struct.metal::sampler.129" = type { ptr addrspace(2) }
define <4 x float> @_consume(%"struct.metal::texture2d.46" %0, %"struct.metal::sampler.129" %1, <2 x float> %2, <2 x float> noundef %3) {
  %s = fadd <2 x float> %2, %3
  %r = shufflevector <2 x float> %s, <2 x float> %s, <4 x i32> <i32 0, i32 1, i32 0, i32 1>
  ret <4 x float> %r
}
"#;
    const MAKE: &str = r#"
%S = type { float, <2 x float> }
define %S @_make(float %0) {
  %a = insertvalue %S poison, float %0, 0
  ret %S %a
}
"#;
    const TAKE: &str = r#"
%S = type { float, <2 x float> }
define float @_take(%S %0) {
  %a = extractvalue %S %0, 0
  ret float %a
}
"#;
    const COORD: &str = "define <2 x float> @_coord(i32 %0) {
  %f = uitofp i32 %0 to float
  %v = insertelement <2 x float> poison, float %f, i64 0
  ret <2 x float> %v
}
";

    fn fns(list: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
        list.iter().map(|(n, t)| (n.to_string(), t.as_bytes().to_vec())).collect()
    }

    fn have_llvm() -> bool {
        let ok = llvmc::llvm().is_some();
        if !ok {
            eprintln!("skipped: libLLVM.dylib is not loadable (set DYLD_LIBRARY_PATH to a directory with it)");
        }
        ok
    }

    #[test]
    fn a_struct_of_a_named_type_passes_from_one_callee_to_the_next() {
        if !have_llvm() {
            return;
        }
        let nodes = vec![node("_make", vec![Arg::BufferAddress { bind: 0, offset: 0, deref: true }], vec![]), node("_take", vec![Arg::Node(0)], vec![])];
        let text = stitch("k", &fns(&[("_make", MAKE), ("_take", TAKE)]), &nodes).expect("stitch");
        assert!(text.contains("define void @k("), "{text}");
        assert!(text.contains("insertvalue %S") && !text.contains("call %S"), "{text}");
    }

    #[test]
    fn the_members_of_a_returned_struct_fill_separate_parameters() {
        if !have_llvm() {
            return;
        }
        // _builder(buffer 0, buffer 1, #coord) -> Sampler_h; _consume(#builder, #coord) takes texture2d, sampler, float2 and a float2
        let nodes = vec![
            node("_coord", vec![Arg::Tpig], vec![]),
            node("_builder", vec![Arg::Buffer(0), Arg::Buffer(1), Arg::Node(0)], vec![]),
            node("_consume", vec![Arg::Node(1), Arg::Node(0)], vec![]),
        ];
        let text = stitch("k", &fns(&[("_builder", BUILDER), ("_consume", CONSUMER), ("_coord", COORD)]), &nodes).expect("stitch");
        assert!(text.contains("@_consume(") || text.contains("fadd <2 x float>"), "{text}");
    }

    #[test]
    fn a_wrong_number_of_arguments_is_an_error() {
        if !have_llvm() {
            return;
        }
        let nodes = vec![node("_coord", vec![Arg::Tpig], vec![]), node("_consume", vec![Arg::Node(0)], vec![])];
        let e = stitch("k", &fns(&[("_consume", CONSUMER), ("_coord", COORD)]), &nodes).unwrap_err();
        assert!(e.contains("passes 1 arguments to _consume, which takes 4"), "{e}");
    }

    /// The CoreImage chains from the metallibs of the system (their functions extracted as .air files into the directory in RN_STITCH_FIXTURES), translated and validated:
    /// the invert chain, the colour cube chain (Noir) and the box blur chain.
    #[test]
    fn coreimage_chains_translate_to_valid_spirv() {
        let Some(dir) = std::env::var_os("RN_STITCH_FIXTURES") else {
            eprintln!("skipped: RN_STITCH_FIXTURES is not set (a directory with the extracted _ci_*.air files)");
            return;
        };
        if !have_llvm() {
            return;
        }
        let read = |n: &str| std::fs::read(std::path::Path::new(&dir).join(format!("{n}.air"))).unwrap_or_else(|e| panic!("{n}.air: {e}"));
        let b = |bind: u32, offset: u64| Arg::BufferAddress { bind, offset, deref: true };
        let early = |nodes: &mut Vec<Node>| {
            nodes.push(node("_ci_early_out", vec![Arg::Tpig, b(0, 16)], vec![]));
            nodes.push(Node { name: None, condition: 0, args: vec![], deps: vec![] });
            nodes.push(node("_ci_init_destcoord", vec![Arg::Tpig, b(0, 0), b(0, 16)], vec![0]));
        };
        let finish = |nodes: &mut Vec<Node>, from: usize| {
            nodes.push(node("_ci_write_pixel", vec![Arg::Texture(0), Arg::Node(from), Arg::Tpig, b(0, 0)], vec![0]));
        };
        let names = ["_ci_early_out", "_ci_init_destcoord", "_ci_fill", "_ci_colormatrix3x4", "_vignette", "_ci_clamp_to_alpha", "_ci_write_pixel", "_colorcubeopaque", "_boxBlur3x3", "_ci_sampler_builder"];
        let all: Vec<(String, Vec<u8>)> = names.iter().map(|n| (n.to_string(), read(n))).collect();
        let mut chains: Vec<(&str, Vec<Node>)> = Vec::new();
        // the box blur chain of ci_stitch_dump CIBoxBlur
        let mut box_blur = Vec::new();
        early(&mut box_blur);
        box_blur.push(node("_ci_sampler_builder", vec![Arg::Texture(1), Arg::Sampler(0), Arg::BufferAddress { bind: 0, offset: 80, deref: false }, Arg::Node(2)], vec![0]));
        box_blur.push(node("_boxBlur3x3", vec![Arg::Node(3), Arg::Node(2)], vec![0]));
        box_blur.push(node("_ci_colormatrix3x4", vec![Arg::Node(4), b(0, 144), b(0, 160), b(0, 176), Arg::Node(2)], vec![0]));
        box_blur.push(node("_vignette", vec![Arg::Node(5), b(0, 192), Arg::Node(2)], vec![0]));
        box_blur.push(node("_ci_clamp_to_alpha", vec![Arg::Node(6), Arg::Node(2)], vec![0]));
        finish(&mut box_blur, 7);
        chains.push(("box blur", box_blur));
        // the invert chain: fill, colour matrix, vignette
        let mut invert = Vec::new();
        early(&mut invert);
        invert.push(node("_ci_fill", vec![b(0, 80), Arg::Node(2)], vec![0]));
        invert.push(node("_ci_colormatrix3x4", vec![Arg::Node(3), b(0, 96), b(0, 112), b(0, 128), Arg::Node(2)], vec![0]));
        invert.push(node("_vignette", vec![Arg::Node(4), b(0, 144), Arg::Node(2)], vec![0]));
        invert.push(node("_ci_clamp_to_alpha", vec![Arg::Node(5), Arg::Node(2)], vec![0]));
        finish(&mut invert, 6);
        chains.push(("invert", invert));
        // the colour cube chain (CIPhotoEffectNoir)
        let mut noir = Vec::new();
        early(&mut noir);
        noir.push(node("_ci_fill", vec![b(0, 80), Arg::Node(2)], vec![0]));
        noir.push(node("_colorcubeopaque", vec![Arg::Node(3), Arg::Texture(1), b(0, 96), Arg::Node(2)], vec![0]));
        noir.push(node("_ci_colormatrix3x4", vec![Arg::Node(4), b(0, 112), b(0, 128), b(0, 144), Arg::Node(2)], vec![0]));
        noir.push(node("_vignette", vec![Arg::Node(5), b(0, 160), Arg::Node(2)], vec![0]));
        noir.push(node("_ci_clamp_to_alpha", vec![Arg::Node(6), Arg::Node(2)], vec![0]));
        finish(&mut noir, 7);
        chains.push(("noir", noir));
        for (what, nodes) in chains {
            let text = stitch("ci_kernel", &all, &nodes).unwrap_or_else(|e| panic!("{what}: {e}"));
            if let Some(d) = std::env::var_os("RN_STITCH_DUMP") {
                let _ = std::fs::write(std::path::Path::new(&d).join(format!("{}.ll", what.replace(' ', "_"))), &text);
            }
            let mut info = std::mem::MaybeUninit::<crate::RnAirKernelInfo>::zeroed();
            let (mut spv, mut sb) = (std::ptr::null_mut::<u32>(), 0usize);
            let mut err = [0 as std::os::raw::c_char; 2048];
            let entry = std::ffi::CString::new("ci_kernel").unwrap();
            let rc = unsafe { crate::rn_air_translate(text.as_ptr() as *const std::ffi::c_void, text.len(), entry.as_ptr(), info.as_mut_ptr(), &mut spv, &mut sb, err.as_mut_ptr(), err.len()) };
            let msg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
            assert_eq!(rc, 0, "{what}: {msg}");
            assert!(sb > 0 && !spv.is_null());
            unsafe { crate::rn_air_free(spv, sb) };
        }
    }
}
