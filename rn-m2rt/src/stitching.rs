// SPDX-License-Identifier: LGPL-3.0-or-later
//! The `air.stitching_info` node of a `[[stitchable]]` function: the MSL types of its result and arguments. The translator checks the node and does not keep the types.

use std::ffi::c_char;
use std::fmt::Write;
use std::ptr::null_mut;

use metal2vulkan_air::budget::Meter;
use metal2vulkan_air::ir::{Const, Md, MdId, Module};
use metal2vulkan_runtime as rt;

use crate::call;
use crate::reflect::{give, string};

/// Metadata may share nodes or form a cycle: the text is bounded in depth and size.
const DEPTH: usize = 32;
const BYTES: usize = 1 << 20;

fn operands(m: &Module, id: MdId) -> &[Option<MdId>] {
    match m.md(id) {
        Some(Md::Node { ops, .. }) => ops,
        _ => &[],
    }
}

fn text(m: &Module, id: Option<MdId>) -> Option<&[u8]> {
    match m.md(id?)? {
        Md::String(s) => m.symbols().get(*s),
        _ => None,
    }
}

fn write(out: &mut String, m: &Module, id: Option<MdId>, depth: usize) -> Result<(), String> {
    if depth > DEPTH || out.len() > BYTES {
        return Err("the stitching metadata is too large".into());
    }
    match id.and_then(|id| m.md(id)) {
        Some(Md::String(s)) => string(out, &String::from_utf8_lossy(m.symbols().get(*s).unwrap_or_default())),
        Some(Md::Value(c)) => match m.consts().get(*c).map(|c| &c.value) {
            Some(Const::Int(v)) => {
                let _ = write!(out, "{v}");
            }
            _ => out.push_str("null"),
        },
        Some(Md::Node { ops, .. }) => {
            out.push('[');
            for (i, op) in ops.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                write(out, m, *op, depth + 1)?;
            }
            out.push(']');
        }
        _ => out.push_str("null"),
    }
    Ok(())
}

/// Freed by rn_rt_string_free.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_function_stitching(l: *const rt::Library, i: u32) -> *mut c_char {
    call(null_mut(), || {
        let function = (*l).function_at(i).map_err(|e| e.to_string())?;
        let air = metal2vulkan_air::decode(function.bitcode(), &mut Meter::new(&Default::default())).map_err(|e| e.to_string())?;
        let m = &air.module;
        let visible = m.named_md().iter().filter(|n| m.symbols().get(n.name) == Some(b"air.visible".as_slice()));
        let info = visible
            .flat_map(|n| n.ops.iter())
            .flat_map(|&entry| operands(m, entry).iter().copied())
            .find(|&op| op.is_some_and(|id| text(m, operands(m, id).first().copied().flatten()) == Some(b"air.stitching_info".as_slice())));
        let Some(info) = info else { return Err("no stitching metadata".into()) };
        let mut out = String::new();
        write(&mut out, m, info, 0)?;
        give(out)
    })
}
