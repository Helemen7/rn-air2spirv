//! The layout of an argument buffer (`MTLArgumentEncoder`): which fields a kernel's `[[buffer(n)]]` struct has, read from the AIR metadata of the function
//! (`air.indirect_buffer` with `air.struct_type_info`). Apple's compiler writes the layout of its own tier 2 encoding there, which is the one a Metal app expects from
//! `encodedLength` and `setBuffer:offset:atIndex:` (a buffer is a 64-bit GPU address, a texture or sampler a 64-bit handle, a constant its bytes at its offset).

use crate::llvmc;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};

pub const MAX_FIELDS: usize = 64;

/// One field of the argument buffer. `kind`: 0 buffer, 1 constant bytes, 2 texture, 3 sampler, 255 anything else (an argument buffer inside, a function table, ...: not encoded).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RnAirArgField {
    pub id: u32,
    pub offset: u32,
    /// Bytes of the whole field (all `count` elements).
    pub size: u32,
    pub kind: u32,
    /// Array elements (1 for a plain field); element k is at offset + k * size / count.
    pub count: u32,
    /// For constants: the Metal type name (`uint`, `float4`, ...), NUL-terminated.
    pub type_name: [u8; 32],
}

#[repr(C)]
pub struct RnAirArgLayout {
    pub length: u32,
    pub align: u32,
    pub nfields: u32,
    pub fields: [RnAirArgField; MAX_FIELDS],
}

fn split_top(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut quoted, mut start) = (0i32, false, 0usize);
    for (i, c) in body.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '{' if !quoted => depth += 1,
            '}' if !quoted => depth -= 1,
            ',' if !quoted && depth == 0 => {
                out.push(body[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    let last = body[start..].trim();
    if !last.is_empty() {
        out.push(last);
    }
    out
}

fn nodes(text: &str) -> HashMap<u32, String> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix('!') else { continue };
        let Some((num, body)) = rest.split_once(" = ") else { continue };
        let Ok(n) = num.parse::<u32>() else { continue };
        let body = body.trim().trim_start_matches("distinct ").trim();
        if let Some(inner) = body.strip_prefix("!{").and_then(|b| b.strip_suffix('}')) {
            m.insert(n, inner.to_string());
        }
    }
    m
}

fn int_of(op: &str) -> Option<u32> {
    op.strip_prefix("i32 ").or_else(|| op.strip_prefix("i64 ")).and_then(|v| v.trim().parse::<i64>().ok()).map(|v| v as u32)
}
fn str_of(op: &str) -> Option<&str> {
    op.strip_prefix("!\"").and_then(|v| v.strip_suffix('"'))
}
fn node_of(op: &str) -> Option<u32> {
    op.strip_prefix('!').and_then(|v| v.parse::<u32>().ok())
}

/// The layout of the argument buffer at `[[buffer(buffer_index)]]` of the function `entry` in `text` (LLVM text of its module).
pub fn layout_of(text: &str, entry: &str, buffer_index: u32) -> Result<RnAirArgLayout, String> {
    let nodes = nodes(text);
    // the function node: !{ptr @entry, !outputs, !arguments}
    let want = format!("ptr @{entry},");
    let want_q = format!("ptr @\"{entry}\",");
    let func = nodes.values().find(|b| b.starts_with(&want) || b.starts_with(&want_q)).ok_or_else(|| format!("no function node for {entry}"))?;
    let ops = split_top(func);
    let args = ops.get(2).and_then(|o| node_of(o)).and_then(|n| nodes.get(&n)).ok_or("the function has no argument list")?;
    let mut arg = None;
    for a in split_top(args) {
        let Some(body) = node_of(a).and_then(|n| nodes.get(&n)) else { continue };
        let f = split_top(body);
        if f.first().and_then(|o| int_of(o)) == Some(buffer_index) && f.get(1).and_then(|o| str_of(o)) == Some("air.indirect_buffer") {
            arg = Some(f);
            break;
        }
    }
    let arg = arg.ok_or_else(|| format!("bufferIndex {buffer_index} does not identify an argument buffer"))?;
    let key = |name: &str| arg.iter().position(|o| str_of(o) == Some(name));
    let size_at = key("air.arg_type_size").and_then(|i| arg.get(i + 1)).and_then(|o| int_of(o)).ok_or("no size in the argument buffer's metadata")?;
    let align = key("air.arg_type_align_size").and_then(|i| arg.get(i + 1)).and_then(|o| int_of(o)).unwrap_or(8);
    let info = key("air.struct_type_info").and_then(|i| arg.get(i + 1)).and_then(|o| node_of(o)).and_then(|n| nodes.get(&n)).ok_or("no struct type info")?;
    let f = split_top(info);
    let mut out = RnAirArgLayout {
        length: size_at,
        align,
        nfields: 0,
        fields: [RnAirArgField { id: 0, offset: 0, size: 0, kind: 255, count: 1, type_name: [0; 32] }; MAX_FIELDS],
    };
    // one field: offset, size, array length, type name, field name, "air.indirect_argument", !node
    let mut i = 0;
    while i + 7 <= f.len() {
        let (off, size, len) = (int_of(f[i]), int_of(f[i + 1]), int_of(f[i + 2]));
        let (Some(off), Some(size), Some(len)) = (off, size, len) else { return Err(format!("cannot read a field of the argument buffer: {}", f[i..].join(", "))) };
        let ty = str_of(f[i + 3]).unwrap_or("");
        let detail = node_of(f[i + 6]).and_then(|n| nodes.get(&n)).map(|b| split_top(b)).unwrap_or_default();
        let id = detail.first().and_then(|o| int_of(o)).unwrap_or(out.nfields);
        let kind = match detail.get(1).and_then(|o| str_of(o)) {
            Some("air.buffer") => 0,
            Some("air.indirect_constant") => 1,
            Some("air.texture") => 2,
            Some("air.sampler") => 3,
            _ => 255,
        };
        if out.nfields as usize >= MAX_FIELDS {
            return Err("more fields in the argument buffer than supported".into());
        }
        let fld = &mut out.fields[out.nfields as usize];
        fld.id = id;
        fld.offset = off;
        fld.size = size;
        fld.kind = kind;
        fld.count = if len == 0 { 1 } else { len };
        let b = ty.as_bytes();
        let n = b.len().min(31);
        fld.type_name[..n].copy_from_slice(&b[..n]);
        out.nfields += 1;
        i += 7;
    }
    Ok(out)
}

/// The layout of the argument buffer at `buffer_index` of the function `entry` (bitcode or LLVM text). Returns 0, or a one-line reason in `err`.
///
/// # Safety
/// `bitcode` points to `bytes` bytes, `entry` is a NUL-terminated string, `out` points to a `RnAirArgLayout`.
#[no_mangle]
pub unsafe extern "C" fn rn_air_argument_layout(bitcode: *const c_void, bytes: usize, entry: *const c_char, buffer_index: u32, out: *mut RnAirArgLayout, err: *mut c_char, errlen: usize) -> i32 {
    let outcome = std::panic::catch_unwind(|| -> Result<RnAirArgLayout, String> {
        if bitcode.is_null() || bytes == 0 || entry.is_null() || out.is_null() {
            return Err("null argument".into());
        }
        let b = std::slice::from_raw_parts(bitcode as *const u8, bytes);
        let entry = CStr::from_ptr(entry).to_string_lossy().into_owned();
        let is_bc = b.starts_with(b"BC\xC0\xDE") || b.starts_with(&[0xDE, 0xC0, 0x17, 0x0B]);
        let text = if is_bc {
            llvmc::bitcode_to_text(b).ok_or("libLLVM.dylib cannot be loaded next to the translator")??
        } else {
            String::from_utf8_lossy(b).into_owned()
        };
        layout_of(&text, &entry, buffer_index)
    });
    let msg = match outcome {
        Ok(Ok(l)) => {
            *out = l;
            return 0;
        }
        Ok(Err(e)) => e,
        Err(_) => "the layout reader panicked".to_string(),
    };
    if !err.is_null() && errlen > 0 {
        let m = msg.as_bytes();
        let k = m.len().min(errlen - 1);
        std::ptr::copy_nonoverlapping(m.as_ptr(), err as *mut u8, k);
        *err.add(k) = 0;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    const LL: &str = r#"
define void @k(ptr addrspace(2) %a, i32 %tid) { ret void }
!air.kernel = !{!14}
!14 = !{ptr @k, !15, !16}
!15 = !{}
!16 = !{!17, !23}
!17 = !{i32 0, !"air.indirect_buffer", !"air.buffer_size", i32 32, !"air.location_index", i32 0, i32 1, !"air.read", !"air.address_space", i32 2, !"air.struct_type_info", !18, !"air.arg_type_size", i32 32, !"air.arg_type_align_size", i32 8, !"air.arg_type_name", !"Args", !"air.arg_name", !"a"}
!18 = !{i32 0, i32 8, i32 0, !"uint", !"in", !"air.indirect_argument", !19, i32 16, i32 4, i32 0, !"uint", !"scale", !"air.indirect_argument", !21}
!19 = !{i32 0, !"air.buffer", !"air.location_index", i32 0, i32 1, !"air.read", !"air.address_space", i32 1}
!21 = !{i32 2, !"air.indirect_constant", !"air.location_index", i32 2, i32 1, !"air.arg_type_name", !"uint", !"air.arg_name", !"scale"}
!23 = !{i32 1, !"air.thread_position_in_grid", !"air.arg_type_name", !"uint", !"air.arg_name", !"tid"}
"#;

    #[test]
    fn reads_the_fields_of_an_argument_buffer() {
        let l = layout_of(LL, "k", 0).unwrap();
        assert_eq!((l.length, l.align, l.nfields), (32, 8, 2));
        assert_eq!((l.fields[0].id, l.fields[0].offset, l.fields[0].size, l.fields[0].kind), (0, 0, 8, 0));
        assert_eq!((l.fields[1].id, l.fields[1].offset, l.fields[1].size, l.fields[1].kind), (2, 16, 4, 1));
        assert!(layout_of(LL, "k", 1).is_err());
    }
}
