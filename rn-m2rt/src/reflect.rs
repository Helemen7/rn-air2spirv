// SPDX-License-Identifier: LGPL-3.0-or-later
//! Pipeline reflection, as JSON: each stage's bindings with their buffer structs. The translator reads it from a descriptor alone.

use std::ffi::{c_char, CString};
use std::fmt::Write;
use std::ptr::null_mut;

use metal2vulkan::library::FunctionStage;
use metal2vulkan::pipeline::{ComputePipelineDescriptor, StageSource};
use metal2vulkan::reflection::{ArrayType, Binding, PointerType, StructType, TextureReferenceType};
use metal2vulkan::Budget;

use crate::render::{Described, Function, PipelineDescriptor};
use crate::{call, function_descriptor, Constant};

pub(crate) fn string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn structure(out: &mut String, s: &StructType) {
    out.push('[');
    for (i, m) in s.members().enumerate() {
        out.push_str(if i == 0 { "{\"name\":" } else { ",{\"name\":" });
        string(out, m.name());
        let _ = write!(out, ",\"offset\":{},\"type\":{},\"index\":{}", m.offset(), m.data_type() as u32, m.argument_index());
        if let Some(t) = m.struct_type() {
            out.push_str(",\"struct\":");
            structure(out, &t);
        }
        if let Some(t) = m.array_type() {
            out.push_str(",\"array\":");
            array(out, &t);
        }
        if let Some(t) = m.pointer_type() {
            out.push_str(",\"pointer\":");
            pointer(out, &t);
        }
        if let Some(t) = m.texture_reference_type() {
            out.push_str(",\"texture\":");
            texture(out, t);
        }
        out.push('}');
    }
    out.push(']');
}

fn array(out: &mut String, a: &ArrayType) {
    let _ = write!(
        out,
        "{{\"type\":{},\"length\":{},\"stride\":{},\"indexStride\":{}",
        a.element_type() as u32,
        a.array_length(),
        a.stride(),
        a.argument_index_stride()
    );
    if let Some(t) = a.element_struct_type() {
        out.push_str(",\"struct\":");
        structure(out, &t);
    }
    if let Some(t) = a.element_array_type() {
        out.push_str(",\"array\":");
        array(out, &t);
    }
    if let Some(t) = a.element_pointer_type() {
        out.push_str(",\"pointer\":");
        pointer(out, &t);
    }
    if let Some(t) = a.element_texture_reference_type() {
        out.push_str(",\"texture\":");
        texture(out, t);
    }
    out.push('}');
}

fn pointer(out: &mut String, p: &PointerType) {
    let _ = write!(
        out,
        "{{\"type\":{},\"access\":{},\"alignment\":{},\"size\":{},\"argumentBuffer\":{}",
        p.element_type() as u32,
        p.access() as u32,
        p.alignment(),
        p.data_size().min(i64::MAX as u64),
        p.element_is_argument_buffer()
    );
    if let Some(t) = p.element_struct_type() {
        out.push_str(",\"struct\":");
        structure(out, &t);
    }
    if let Some(t) = p.element_array_type() {
        out.push_str(",\"array\":");
        array(out, &t);
    }
    out.push('}');
}

fn texture(out: &mut String, t: &TextureReferenceType) {
    let _ = write!(
        out,
        "{{\"type\":{},\"textureType\":{},\"access\":{},\"depth\":{}}}",
        t.texture_data_type() as u32,
        t.texture_type() as u32,
        t.access() as u32,
        t.is_depth_texture()
    );
}

fn bindings(out: &mut String, stage: &str, list: &[Binding]) {
    let _ = write!(out, "\"{stage}\":[");
    for (i, b) in list.iter().enumerate() {
        out.push_str(if i == 0 { "{\"name\":" } else { ",{\"name\":" });
        string(out, b.name());
        let _ = write!(
            out,
            ",\"binding\":{},\"access\":{},\"index\":{},\"used\":{},\"argument\":{}",
            b.binding_type() as u32,
            b.access() as u32,
            b.index(),
            b.is_used(),
            b.is_argument()
        );
        if let Some(x) = b.buffer() {
            // A vertex buffer of a stride given at each bind has no size to state.
            let _ = write!(
                out,
                ",\"alignment\":{},\"size\":{},\"type\":{}",
                x.buffer_alignment(),
                x.buffer_data_size().min(i64::MAX as u64),
                x.buffer_data_type() as u32
            );
            if let Some(t) = x.buffer_struct_type() {
                out.push_str(",\"struct\":");
                structure(out, &t);
            }
            if let Some(t) = x.buffer_pointer_type() {
                out.push_str(",\"pointer\":");
                pointer(out, &t);
            }
        }
        if let Some(x) = b.texture() {
            let _ = write!(
                out,
                ",\"textureType\":{},\"type\":{},\"depth\":{},\"length\":{}",
                x.texture_type() as u32,
                x.texture_data_type() as u32,
                x.is_depth_texture(),
                x.array_length()
            );
        }
        if let Some(x) = b.threadgroup() {
            let _ = write!(out, ",\"alignment\":{},\"size\":{}", x.threadgroup_memory_alignment(), x.threadgroup_memory_data_size());
        }
        out.push('}');
    }
    out.push(']');
}

pub(crate) fn give(text: String) -> Result<*mut c_char, String> {
    CString::new(text).map(CString::into_raw).map_err(|e| e.to_string())
}

/// {"vertex": [...], "fragment": [...], "object": [...], "mesh": [...]}; freed by rn_rt_string_free.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_reflection(descriptor: *const PipelineDescriptor) -> *mut c_char {
    call(null_mut(), || {
        let budget = Budget::default();
        let r = match (*descriptor).to_rt()? {
            Described::Vertex(d) => d.reflection(&budget),
            Described::Mesh(d) => d.reflection(&budget),
        }
        .map_err(|e| e.to_string())?;
        let mut out = String::from("{");
        let stages = [("vertex", r.vertex_bindings()), ("fragment", r.fragment_bindings()), ("object", r.object_bindings()), ("mesh", r.mesh_bindings())];
        for (i, (stage, list)) in stages.into_iter().enumerate() {
            if i != 0 {
                out.push(',');
            }
            bindings(&mut out, stage, list);
        }
        out.push('}');
        give(out)
    })
}

/// {"kernel": [...]}; freed by rn_rt_string_free.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_reflection(
    library: *const metal2vulkan::library::Library,
    name: *const c_char,
    constants: *const Constant,
    nconstants: u32,
) -> *mut c_char {
    call(null_mut(), || {
        let stage = function_descriptor(library, name, constants, nconstants, nconstants != 0)?;
        let r = ComputePipelineDescriptor::new(StageSource::Function(stage)).reflection(&Budget::default()).map_err(|e| e.to_string())?;
        let mut out = String::from("{");
        bindings(&mut out, "kernel", r.bindings());
        out.push('}');
        give(out)
    })
}

/// One function's bindings, with its linked functions: {"kernel": [...]} for a kernel, as its pipeline states them, {"function": [...]} for any other, as its library does; freed by
/// rn_rt_string_free. Null for a function of a metallib without reflection data, which Metal does not reflect either.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_function_reflection(function: *const Function) -> *mut c_char {
    call(null_mut(), || {
        let stage = function.as_ref().ok_or("no function")?.described()?.ok_or("no function")?;
        let mut out = String::from("{");
        if stage.function.info().stage == FunctionStage::Kernel {
            let r = ComputePipelineDescriptor::new(StageSource::Function(stage)).reflection(&Budget::default()).map_err(|e| e.to_string())?;
            bindings(&mut out, "kernel", r.bindings());
        } else {
            let r = stage.function.reflection(&Budget::default()).map_err(|e| e.to_string())?.ok_or("the function's library has no reflection of it")?;
            bindings(&mut out, "function", r.bindings());
        }
        out.push('}');
        give(out)
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}
