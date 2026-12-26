// SPDX-License-Identifier: LGPL-3.0-or-later
//! What the compute encoder does with textures, samplers, heaps and fences.

use std::fmt::Display;
use std::ptr::null_mut;

use metal2vulkan_runtime as rt;

use crate::{call, give, heap::Heap, sampler::Sampler, take, texture::Texture, Device};

pub(crate) fn said<E: Display>(r: Result<(), E>) -> Result<i32, String> {
    r.map(|()| 1).map_err(|e| e.to_string())
}

/// MTLResourceUsage's bits; none where no access is declared.
pub(crate) fn usage(bits: u32) -> Option<rt::ResourceUsage> {
    use rt::ResourceUsage as U;
    [(1, U::READ), (2, U::WRITE), (4, U::SAMPLE)].into_iter().filter(|(bit, _)| bits & bit != 0).map(|(_, u)| u).reduce(|a, b| a | b)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_texture(e: *mut rt::ComputeCommandEncoder, t: *const Texture, index: u32) -> i32 {
    call(0, || said((*e).set_texture(t.as_ref().map(|t| &t.texture), index)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_sampler(e: *mut rt::ComputeCommandEncoder, s: *const Sampler, index: u32) -> i32 {
    call(0, || said((*e).set_sampler_state(s.as_ref().map(|s| &s.state), index)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_sampler_lod(e: *mut rt::ComputeCommandEncoder, s: *const Sampler, min: f32, max: f32, index: u32) -> i32 {
    call(0, || said((*e).set_sampler_state_with_lod_clamps(s.as_ref().map(|s| &s.state), min, max, index)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_use_texture(e: *mut rt::ComputeCommandEncoder, t: *const Texture, bits: u32) -> i32 {
    let Some(usage) = usage(bits) else { return 1 };
    call(0, || said((*e).use_resource(rt::Resource::Texture(&(*t).texture), usage)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_use_heap(e: *mut rt::ComputeCommandEncoder, h: *const Heap) -> i32 {
    call(0, || said((*e).use_heap((*h).block())))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_fence_new(d: *mut Device) -> *mut rt::Fence {
    call(null_mut(), || Ok(give((*d).device.new_fence())))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_fence_free(f: *mut rt::Fence) {
    take(f)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_update_fence(e: *mut rt::ComputeCommandEncoder, f: *const rt::Fence) -> i32 {
    call(0, || said((*e).update_fence(&*f)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_wait_fence(e: *mut rt::ComputeCommandEncoder, f: *const rt::Fence) -> i32 {
    call(0, || said((*e).wait_for_fence(&*f)))
}
