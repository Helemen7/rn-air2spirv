//! Buffer arrays (`array_ref<void>` kernel arguments, as MetalPerformanceShaders' MPSNDArray kernels take their buffers: `device void *buffers[N] [[buffer(L)]]`, one Metal buffer
//! binding per element from L on). The translator has no array of storage buffers, and it would read the array as a table of device addresses. When every element the kernel uses is
//! one it names with a constant, which is the case once the function constants are built in (MPS picks the element with a function constant: `rwBufferIndex`), each element becomes a
//! buffer argument of its own at location L + K.
//!
//! So: the function constants are specialized into the module here (unset ones are "not defined", value zero), the module is optimized until the loads of the elements take constant
//! indices (inlining, SROA, instcombine, GVN, simplifycfg), and each `load ptr addrspace(1)` of element K is replaced by the new argument. The array argument then has no use left; it
//! stays in the signature and in the metadata, and the translator is given no function constants afterwards (there are none left to set).

use crate::llvmc::{self, Ctx};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The kernel's metadata node of an argument: index, location, the whole node line.
struct ArrayArg {
    param: usize,
    location: u32,
}

fn array_args(text: &str) -> Vec<ArrayArg> {
    let mut out = Vec::new();
    for l in text.lines() {
        if !l.starts_with('!') || !l.contains("!\"air.buffer\"") || !l.contains("!\"array_ref<void>\"") {
            continue;
        }
        // !18 = !{i32 0, !"air.buffer", !"air.location_index", i32 0, ptr addrspace(2) @..., ...
        let Some(body) = l.split_once("= !{").map(|(_, b)| b) else { continue };
        let Some(param) = body.strip_prefix("i32 ").and_then(|r| r.split(',').next()).and_then(|n| n.trim().parse().ok()) else { continue };
        let Some(location) = body.split_once("!\"air.location_index\", i32 ").and_then(|(_, r)| r.split(',').next()).and_then(|n| n.trim().parse().ok()) else { continue };
        out.push(ArrayArg { param, location });
    }
    out
}

/// The parameter names of the `define` line of `entry`.
fn param_names(line: &str) -> Vec<String> {
    let Some(open) = line.find('(') else { return Vec::new() };
    let (mut depth, mut cur, mut list) = (0i32, String::new(), Vec::new());
    for c in line[open + 1..].chars() {
        match c {
            '(' | '<' | '{' | '[' => depth += 1,
            ')' if depth == 0 => break,
            ')' | '>' | '}' | ']' => depth -= 1,
            ',' if depth == 0 => {
                list.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        list.push(cur);
    }
    list.iter().map(|p| p.split_whitespace().last().unwrap_or("").to_string()).collect()
}

/// The function constants built into the module and the buffer arrays lowered, when the kernel has one; None when it has none (then nothing is done here).
pub fn lower(module: &[u8], entry: &str, fcs: &(Vec<(u32, Vec<u8>)>, Vec<(String, Vec<u8>)>)) -> Result<Option<String>, String> {
    let is_bc = module.starts_with(b"BC\xC0\xDE") || module.starts_with(&[0xDE, 0xC0, 0x17, 0x0B]);
    // cheap test first: the type name is a string in the metadata, of bitcode too
    if !module.windows(15).any(|w| w == b"array_ref<void>") {
        return Ok(None);
    }
    let l = llvmc::llvm().ok_or("libLLVM.dylib cannot be loaded next to the translator: buffer arrays need it")?;
    let mut ctx = Ctx::new(l);
    let m = if is_bc { ctx.parse_bitcode(module, entry)? } else { ctx.parse_text(&String::from_utf8_lossy(module), entry)? };
    let text = ctx.print(m);
    let arrays = array_args(&text);
    if arrays.is_empty() {
        return Ok(None);
    }
    // the function constants, by index (a named one through the module's list)
    let declared = metal2vulkan::meta::parse_function_constants(&text);
    let mut values: Vec<(u32, Vec<u8>)> = fcs.0.iter().filter(|(i, _)| declared.iter().any(|c| c.index == *i)).cloned().collect();
    for (name, data) in &fcs.1 {
        if let Some(c) = declared.iter().find(|c| c.name == *name) {
            if !values.iter().any(|(i, _)| *i == c.index) {
                values.push((c.index, data.clone()));
            }
        }
    }
    let specialized = metal2vulkan::specialize_air_function_constants_defaulting(&text, &values)?.into_owned();
    // Every function is inlined into the kernel: a callee that is given the array (MPS's AMDConvolution kernels pass it on to a fastcc helper) would index it where the index is not a
    // constant of the kernel. Attribute groups lose noinline (and optnone, which needs it) and gain alwaysinline.
    let cleaned: String = specialized
        .lines()
        .map(|l| if l.contains("MTL_FC_INIT_") { l.replace("externally_initialized ", "") } else { l.to_string() })
        .map(|l| {
            if l.starts_with("attributes #") && l.ends_with('}') && !l.contains("alwaysinline") {
                let body = l.replace(" noinline", "").replace(" optnone", "");
                format!("{} alwaysinline }}", body.trim_end_matches('}').trim_end())
            } else {
                l
            }
        })
        .filter(|l| !l.starts_with("!air.function_constants ="))
        .flat_map(|l| [l, "\n".to_string()])
        .collect();
    let m2 = ctx.parse_text(&cleaned, entry)?;
    ctx.run_passes(m2, "always-inline,globalopt,cgscc(inline),function(sroa,instcombine<no-verify-fixpoint>,gvn,simplifycfg,instcombine<no-verify-fixpoint>,adce)")?;
    ctx.drop_unused_internals(m2);
    let opt = ctx.print(m2);
    if std::env::var_os("RN_AIR_DEBUG_BUFARRAY").is_some() {
        let _ = std::fs::write(std::env::var_os("RN_AIR_DEBUG_BUFARRAY").unwrap(), &opt);
    }

    let (plain, quoted) = (format!("@{entry}("), format!("@\"{entry}\"("));
    let lines: Vec<&str> = opt.lines().collect();
    let def = lines.iter().position(|l| l.starts_with("define ") && (l.contains(&plain) || l.contains(&quoted))).ok_or_else(|| format!("no definition of {entry}"))?;
    let names = param_names(lines[def]);
    let end = (def..lines.len()).find(|&i| lines[i] == "}").ok_or("unterminated kernel")?;
    let mut array_of: BTreeMap<String, u32> = BTreeMap::new(); // array parameter -> location
    for a in &arrays {
        let n = names.get(a.param).ok_or_else(|| format!("buffer array argument {} is not a parameter of {entry}", a.param))?;
        array_of.insert(n.clone(), a.location);
    }
    // element addresses: the array parameter itself (element 0) and GEPs of it with a constant index
    let mut element: BTreeMap<String, (String, u64)> = BTreeMap::new(); // value -> (array, element)
    for n in array_of.keys() {
        element.insert(n.clone(), (n.clone(), 0));
    }
    for l in &lines[def + 1..end] {
        let t = l.trim_start();
        let Some((lhs, rhs)) = t.split_once(" = getelementptr ") else { continue };
        let rhs = rhs.trim_start_matches("inbounds ").trim_start_matches("nuw ").trim_start_matches("nusw ");
        let parts: Vec<&str> = rhs.split(", ").collect();
        if parts.len() < 3 {
            continue;
        }
        let Some(base) = parts[1].strip_prefix("ptr ") else { continue };
        let Some(&(ref arr, _)) = element.get(base) else { continue };
        if base != arr {
            continue; // a GEP of a GEP: not seen in MPS's kernels
        }
        let idx: Option<u64> = parts.last().and_then(|p| p.split_whitespace().last()).and_then(|v| v.parse().ok());
        let k = match (parts[0], idx) {
            ("ptr", Some(i)) if parts.len() == 3 => i,
            ("i8", Some(b)) if parts.len() == 3 && b % 8 == 0 => b / 8,
            (t, Some(i)) if t.starts_with('[') && parts.len() == 4 && parts[2].ends_with(" 0") => i,
            _ => continue,
        };
        element.insert(lhs.to_string(), (arr.clone(), k));
    }
    // the loads of elements; every other use of the array or an element address is an index that is not constant
    let mut loads: BTreeMap<usize, (String, String, u64)> = BTreeMap::new(); // line -> (result, array, element)
    let mut used: BTreeMap<(String, u64), String> = BTreeMap::new(); // (array, element) -> new parameter
    for (i, l) in lines.iter().enumerate().take(end).skip(def + 1) {
        let t = l.trim_start();
        if let Some((lhs, rhs)) = t.split_once(" = load ptr addrspace(1), ptr ") {
            let base = rhs.split(',').next().unwrap_or("").trim();
            if let Some((arr, k)) = element.get(base).cloned() {
                let p = format!("%rn.buffers.{}", array_of[&arr] as u64 + k);
                used.insert((arr.clone(), k), p);
                loads.insert(i, (lhs.to_string(), arr, k));
                continue;
            }
        }
        if element.keys().any(|v| t.split(|c: char| !(c.is_ascii_alphanumeric() || c == '%' || c == '.' || c == '_')).any(|w| w == v)) {
            let is_def = t.split_once(" = getelementptr ").is_some_and(|(lhs, _)| element.contains_key(lhs));
            if !is_def {
                return Err(format!("a buffer array of {entry} is used with an index that is not constant: {}", t.chars().take(160).collect::<String>()));
            }
        }
    }
    if used.is_empty() {
        return Ok(Some(opt));
    }
    // the kernel's argument list node: !air.kernel = !{!K}; !K = !{ptr @entry, !a, !args}
    let kernel_md = lines.iter().find_map(|l| l.strip_prefix("!air.kernel = !{")).and_then(|r| r.trim_end_matches('}').split(", ").next()).ok_or("no !air.kernel")?.to_string();
    let knode = lines.iter().find(|l| l.starts_with(&format!("{kernel_md} = "))).ok_or("no kernel metadata node")?;
    let args_md = knode.trim_end_matches('}').rsplit(", ").next().ok_or("kernel metadata without arguments")?.to_string();
    // the metadata nodes of the array arguments
    let array_md: Vec<String> = lines
        .iter()
        .filter(|l| l.starts_with('!') && l.contains("!\"air.buffer\"") && l.contains("!\"array_ref<void>\""))
        .filter_map(|l| l.split(" = ").next().map(str::to_string))
        .collect();
    let next_md = lines.iter().filter_map(|l| l.strip_prefix('!').and_then(|r| r.split(' ').next()).and_then(|n| n.parse::<u32>().ok())).max().unwrap_or(0) + 1;
    let mut out = String::with_capacity(opt.len() + 4096);
    let mut extra_params = String::new();
    let mut extra_md = String::new();
    let mut extra_refs = Vec::new();
    for (j, ((_, _), p)) in used.iter().enumerate() {
        let loc: u64 = p.rsplit('.').next().unwrap().parse().unwrap();
        let idx = names.len() + j;
        write!(extra_params, ", ptr addrspace(1) noundef \"air-buffer-no-alias\" {p}").unwrap();
        let id = next_md + j as u32;
        writeln!(extra_md, "!{id} = !{{i32 {idx}, !\"air.buffer\", !\"air.location_index\", i32 {loc}, i32 1, !\"air.read_write\", !\"air.address_space\", i32 1, !\"air.arg_type_size\", i32 1, !\"air.arg_type_align_size\", i32 1, !\"air.arg_type_name\", !\"uchar\", !\"air.arg_name\", !\"buffers{loc}\"}}").unwrap();
        extra_refs.push(format!("!{id}"));
    }
    for (i, l) in lines.iter().enumerate() {
        if i == def {
            // the new parameters go after the last one: before the `)` that closes the list
            let open = l.find('(').unwrap();
            let mut depth = 0i32;
            let mut close = None;
            for (k, c) in l[open + 1..].char_indices() {
                match c {
                    '(' | '<' | '{' | '[' => depth += 1,
                    ')' if depth == 0 => {
                        close = Some(open + 1 + k);
                        break;
                    }
                    ')' | '>' | '}' | ']' => depth -= 1,
                    _ => {}
                }
            }
            let close = close.ok_or("unterminated parameter list")?;
            out.push_str(&l[..close]);
            out.push_str(&extra_params);
            out.push_str(&l[close..]);
            out.push('\n');
            continue;
        }
        if let Some((res, arr, k)) = loads.get(&i) {
            let indent = &l[..l.len() - l.trim_start().len()];
            writeln!(out, "{indent}{res} = getelementptr inbounds i8, ptr addrspace(1) {}, i64 0", used[&(arr.clone(), *k)]).unwrap();
            continue;
        }
        if l.starts_with(&format!("{args_md} = !{{")) {
            // the array arguments leave the list (their parameters have no use left; described, the translator would make them a table of device addresses)
            let body = l.trim_end_matches('}');
            let (head, list) = body.split_once("!{").ok_or("malformed argument list")?;
            let kept: Vec<&str> = list.split(", ").filter(|r| !array_md.contains(&r.to_string())).collect();
            writeln!(out, "{head}!{{{}, {}}}", kept.join(", "), extra_refs.join(", ")).unwrap();
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    out.push_str(&extra_md);
    // the GEPs of the array are dead now
    let m3 = ctx.parse_text(&out, entry)?;
    ctx.run_passes(m3, "function(adce)")?;
    let fin = ctx.print(m3);
    if let Some(p) = std::env::var_os("RN_AIR_DEBUG_BUFARRAY") {
        let _ = std::fs::write(format!("{}.final", p.to_string_lossy()), &fin);
    }
    Ok(Some(fin))
}
