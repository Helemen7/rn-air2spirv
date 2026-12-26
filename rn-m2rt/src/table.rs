// SPDX-License-Identifier: LGPL-3.0-or-later
//! Visible function tables: the handle of a pipeline's linked function, and a table of handles that a kernel or a render stage reads.

use std::ptr::null_mut;

use metal2vulkan_runtime as rt;

use crate::encode::said;
use crate::render::{Encoder, Function, Pipeline as RenderPipeline};
use crate::{call, give, take, Pipeline};

/// MTLFunctionHandle.
pub struct Handle(rt::FunctionHandle);

unsafe fn linked(f: *const Function) -> Result<rt::LinkedFunction, String> {
    f.as_ref().ok_or("no function")?.linked_function()
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_function_handle(p: *const Pipeline, f: *const Function) -> *mut Handle {
    call(null_mut(), || {
        let handle = (*p).state().function_handle(&linked(f)?).ok_or("the pipeline does not link the function")?;
        Ok(give(Handle(handle)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_function_handle(p: *const RenderPipeline, f: *const Function, stage: u32) -> *mut Handle {
    call(null_mut(), || {
        let stage = match stage {
            0 => rt::Stage::Vertex,
            1 => rt::Stage::Fragment,
            2 => rt::Stage::Object,
            _ => rt::Stage::Mesh,
        };
        let handle = (*p).state().function_handle(&linked(f)?, stage).ok_or("the stage does not link the function")?;
        Ok(give(Handle(handle)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_handle_free(h: *mut Handle) {
    take(h)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_table_new(p: *const Pipeline, count: u64) -> *mut rt::VisibleFunctionTable {
    call(null_mut(), || {
        (*p).state().new_visible_function_table(&rt::VisibleFunctionTableDescriptor::new(count)).map(give).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_table_new(p: *const RenderPipeline, count: u64) -> *mut rt::VisibleFunctionTable {
    call(null_mut(), || {
        (*p).state().new_visible_function_table(&rt::VisibleFunctionTableDescriptor::new(count)).map(give).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_table_free(t: *mut rt::VisibleFunctionTable) {
    take(t)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_table_set(t: *mut rt::VisibleFunctionTable, handles: *const *const Handle, first: u32, n: u32) -> i32 {
    let handles: Vec<_> = (0..n as usize).map(|k| (*handles.add(k)).as_ref().map(|h| h.0)).collect();
    call(0, || said((*t).set_functions(&handles, first)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_table_gpu_resource_id(t: *const rt::VisibleFunctionTable) -> u64 {
    (*t).gpu_resource_id()
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_table(e: *mut rt::ComputeCommandEncoder, t: *const rt::VisibleFunctionTable, index: u32) -> i32 {
    call(0, || said((*e).set_visible_function_table(t.as_ref(), index)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_table(e: *mut Encoder, stage: u32, t: *const rt::VisibleFunctionTable, index: u32) -> i32 {
    let t = t.as_ref().cloned();
    crate::render::on(e, move |r| match stage {
        0 => r.set_vertex_visible_function_table(t.as_ref(), index),
        _ => r.set_fragment_visible_function_table(t.as_ref(), index),
    })
}
