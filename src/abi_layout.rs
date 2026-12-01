//! Versioned description of the C types shared with RedNavi's AIR loader.

use crate::{
    inline_layout::{InlineLayout, InlineSpan},
    rn_air_attachment, rn_air_binding, rn_air_compute_resources, rn_air_const, rn_air_kernel_info,
    rn_air_render_state, rn_air_storage_mips, rn_air_tg, RN_AIR_MAX_BINDINGS,
};
use std::{
    ffi::c_int,
    mem::{offset_of, size_of},
};

/// The ABI v1 layout report defined by RedNaviMTL/rn_air.h.
#[repr(C)]
pub struct rn_air_abi_layout {
    pub binding_count: u32,
    pub binding_bytes: u32,
    pub binding_kind_offset: u32,
    pub binding_lod_offset: u32,
    pub kernel_info_bytes: u32,
    pub bindings_offset: u32,
    pub local_size_offset: u32,
    pub push_bytes_offset: u32,
    pub descriptor_set_offset: u32,
    pub render_targets_offset: u32,
    pub vertex_index_offset: u32,
    pub constant_bytes: u32,
    pub constant_data_offset: u32,
    pub threadgroup_bytes: u32,
    pub resources_bytes: u32,
    pub resource_mips_offset: u32,
    pub mip_bytes: u32,
    pub render_state_bytes: u32,
    pub render_rounding_offset: u32,
    pub attachment_bytes: u32,
    pub inline_layout_bytes: u32,
    pub inline_spans_offset: u32,
    pub inline_span_bytes: u32,
}

/// Report the translator's compiled sizes and offsets before any translation.
/// Return nonzero and leave the output untouched if the buffer size differs.
///
/// # Safety
/// With the exact report size, a non-null `out` must point to writable,
/// suitably aligned storage for a report.
#[no_mangle]
pub unsafe extern "C" fn rn_air_abi_layout_v1(out: *mut rn_air_abi_layout, bytes: usize) -> c_int {
    if out.is_null() || bytes != size_of::<rn_air_abi_layout>() {
        return 1;
    }
    out.write(rn_air_abi_layout {
        binding_count: RN_AIR_MAX_BINDINGS as u32,
        binding_bytes: size_of::<rn_air_binding>() as u32,
        binding_kind_offset: offset_of!(rn_air_binding, kind) as u32,
        binding_lod_offset: offset_of!(rn_air_binding, lod_min) as u32,
        kernel_info_bytes: size_of::<rn_air_kernel_info>() as u32,
        bindings_offset: offset_of!(rn_air_kernel_info, bindings) as u32,
        local_size_offset: offset_of!(rn_air_kernel_info, local_size) as u32,
        push_bytes_offset: offset_of!(rn_air_kernel_info, dispatch_push_bytes) as u32,
        descriptor_set_offset: offset_of!(rn_air_kernel_info, set) as u32,
        render_targets_offset: offset_of!(rn_air_kernel_info, render_target_locations) as u32,
        vertex_index_offset: offset_of!(rn_air_kernel_info, uses_vertex_index) as u32,
        constant_bytes: size_of::<rn_air_const>() as u32,
        constant_data_offset: offset_of!(rn_air_const, data) as u32,
        threadgroup_bytes: size_of::<rn_air_tg>() as u32,
        resources_bytes: size_of::<rn_air_compute_resources>() as u32,
        resource_mips_offset: offset_of!(rn_air_compute_resources, mips) as u32,
        mip_bytes: size_of::<rn_air_storage_mips>() as u32,
        render_state_bytes: size_of::<rn_air_render_state>() as u32,
        render_rounding_offset: offset_of!(rn_air_render_state, texture_write_rounding) as u32,
        attachment_bytes: size_of::<rn_air_attachment>() as u32,
        inline_layout_bytes: size_of::<InlineLayout>() as u32,
        inline_spans_offset: offset_of!(InlineLayout, spans) as u32,
        inline_span_bytes: size_of::<InlineSpan>() as u32,
    });
    0
}
