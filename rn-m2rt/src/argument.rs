// SPDX-License-Identifier: LGPL-3.0-or-later
//! Argument-buffer layouts, as JSON, for the plug-in's `MTLArgumentEncoder`: the translator states them for a function's argument buffer and for argument descriptors, and the
//! consumer writes the bytes (an address or a resource ID in 8 bytes, constants as they are).

use std::ffi::{c_char, CString};
use std::fmt::Write;
use std::ptr::null_mut;

use metal2vulkan::bind::{ArgumentBufferLayout, ArgumentDescriptor, ArgumentType};
use metal2vulkan::metal::DataType;
use metal2vulkan::Budget;

use crate::{call, function_descriptor, Constant};

/// MTLArgumentDescriptor's fields that place an argument.
#[repr(C)]
pub struct Argument {
    data_type: u32,
    index: u32,
    array_length: u32,
    constant_block_alignment: u32,
}

fn layout(out: &mut String, l: &ArgumentBufferLayout) {
    let _ = write!(out, "{{\"length\":{},\"alignment\":{},\"members\":[", l.encoded_length, l.alignment);
    for (i, m) in l.members.iter().enumerate() {
        // The numbers rn_m2rt.h states.
        let ty = match m.ty {
            ArgumentType::Buffer => 0,
            ArgumentType::Texture => 1,
            ArgumentType::Sampler => 2,
            ArgumentType::Constant => 3,
            ArgumentType::Struct => 5,
            _ => 4, // every other handle: the object's gpuResourceID
        };
        let _ = write!(
            out,
            "{}{{\"id\":{},\"count\":{},\"span\":{},\"offset\":{},\"stride\":{},\"size\":{},\"type\":{ty}",
            if i == 0 { "" } else { "," },
            m.id,
            m.count,
            m.ids_per_element,
            m.offset,
            m.stride,
            m.size
        );
        if let Some(inner) = &m.layout {
            out.push_str(",\"layout\":");
            layout(out, inner);
        }
        out.push('}');
    }
    out.push_str("]}");
}

fn give(l: &ArgumentBufferLayout) -> Result<*mut c_char, String> {
    let mut out = String::new();
    layout(&mut out, l);
    CString::new(out).map(CString::into_raw).map_err(|e| e.to_string())
}

/// The argument buffer a function takes at a buffer index; freed by rn_rt_string_free.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_argument_layout(
    library: *const metal2vulkan_runtime::Library,
    name: *const c_char,
    constants: *const Constant,
    nconstants: u32,
    index: u32,
) -> *mut c_char {
    call(null_mut(), || {
        let stage = function_descriptor(library, name, constants, nconstants, nconstants != 0)?;
        let l = stage.function.argument_buffer_layout(index, &stage.constants, &Budget::default()).map_err(|e| format!("{e:?}"))?;
        give(&l)
    })
}

/// The layout of `newArgumentEncoderWithArguments:`; freed by rn_rt_string_free.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_argument_layout_descriptors(arguments: *const Argument, n: u32) -> *mut c_char {
    call(null_mut(), || {
        let list = if n == 0 { &[][..] } else { std::slice::from_raw_parts(arguments, n as usize) };
        let list = list
            .iter()
            .map(|a| {
                let ty = DataType::try_from(a.data_type).map_err(|_| format!("unknown MTLDataType {}", a.data_type))?;
                let mut d = ArgumentDescriptor::new(ty, a.index);
                d.array_length = a.array_length;
                d.constant_block_alignment = a.constant_block_alignment;
                Ok(d)
            })
            .collect::<Result<Vec<_>, String>>()?;
        give(&ArgumentBufferLayout::from_descriptors(&list).map_err(|e| format!("{e:?}"))?)
    })
}
