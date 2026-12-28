use super::*;
use metal2vulkan_runtime::{BindingAccess, Stage};

fn render_may_write(unbound: bool, mut slots: impl Iterator<Item = (u32, BindingAccess)>) -> bool {
    unbound || slots.any(|(_, access)| access != BindingAccess::ReadOnly)
}

impl RenderHandle {
    pub(super) fn new(state: RenderPipelineState, leases: Option<Lease>) -> Self {
        // Query the translated shader once per pipeline, not once per draw.
        // Attachment stores are tracked independently from shader bindings.
        let slots = [Stage::Vertex, Stage::Fragment, Stage::Object, Stage::Mesh]
            .into_iter()
            .flat_map(|stage| state.texture_accesses(stage));
        let may_write_texture = render_may_write(state.writes_unbound(), slots);
        Self {
            state,
            may_write_texture,
            leases,
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_library_new(
    bytes: *const u8,
    len: usize,
    out: *mut *mut LibraryHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    if bytes.is_null() || len == 0 || len > isize::MAX as usize {
        return fail(err, errlen, "library bytes are empty");
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len) };
    // parse already handles metallib, universal, wrapped and raw AIR. Retrying
    // as AIR only parses a rejected module twice and loses the container error.
    match Library::parse(slice) {
        Ok(library) => {
            unsafe { *out = Box::into_raw(Box::new(LibraryHandle { library })) };
            0
        }
        Err(e) => fail(err, errlen, format!("library: {e}")),
    }
}

/// Metadata belongs to the parsed library; no second metallib parser in the plugin.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_library_is_dynamic(library: *const LibraryHandle) -> i32 {
    library
        .as_ref()
        .is_some_and(|h| h.library.library_type() == metal2vulkan::library::LibraryType::Dynamic)
        as i32
}

/// Only visible functions can be inputs to a Metal stitching graph.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_library_has_visible(library: *const LibraryHandle) -> i32 {
    library.as_ref().is_some_and(|h| {
        h.library
            .functions()
            .any(|f| matches!(f.stage, FunctionStage::Visible))
    }) as i32
}

/// Borrowed UTF-8, valid until the library is released. Not NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_library_install_name(
    library: *const LibraryHandle,
    len: *mut usize,
) -> *const u8 {
    let Some(len) = len.as_mut() else {
        return std::ptr::null();
    };
    *len = 0;
    let Some(name) = library.as_ref().and_then(|h| h.library.install_name()) else {
        return std::ptr::null();
    };
    *len = name.len();
    name.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_library_function_count(library: *mut LibraryHandle) -> u32 {
    library
        .as_ref()
        .map(|library| library.library.functions().count() as u32)
        .unwrap_or(0)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_library_function_name(
    library: *mut LibraryHandle,
    index: u32,
    out: *mut c_char,
    outlen: usize,
) -> i32 {
    let Some(library) = library.as_ref() else {
        return 1;
    };
    let Some(info) = library.library.functions().nth(index as usize) else {
        return 1;
    };
    write_err(out, outlen, info.name);
    0
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_function_type(
    library: *mut LibraryHandle,
    name: *const c_char,
) -> i32 {
    let Some(library) = library.as_ref() else {
        return -1;
    };
    let Ok(name) = cstr(name) else {
        return -1;
    };
    match library.library.function(name).map(|f| f.info().stage) {
        Ok(FunctionStage::Vertex) => 1,
        Ok(FunctionStage::Fragment) => 2,
        Ok(FunctionStage::Kernel) => 3,
        Ok(FunctionStage::Visible) => 5,
        Ok(FunctionStage::Intersection) => 6,
        Ok(FunctionStage::Mesh) => 7,
        Ok(FunctionStage::Object) => 8,
        _ => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_library_release(library: *mut LibraryHandle) {
    if !library.is_null() {
        unsafe { drop(Box::from_raw(library)) };
    }
}

pub(super) fn constants(
    ptr: *const RnConstant,
    count: u32,
) -> Result<FunctionConstantValues, String> {
    let mut values = FunctionConstantValues::defaults();
    if count == 0 {
        return Ok(values);
    }
    if ptr.is_null() {
        return Err("function constants are null".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
    for item in slice {
        let ty = DataType::try_from(item.ty).map_err(|e| format!("constant type: {e}"))?;
        let n = item.nbytes as usize;
        if n == 0 || n > item.bytes.len() {
            return Err("invalid function constant size".into());
        }
        let value = FunctionConstantValue::new(ty, item.bytes[..n].to_vec());
        let name = item
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(item.name.len());
        if name > 0 {
            let name = std::str::from_utf8(&item.name[..name])
                .map_err(|_| "constant name is not utf-8".to_string())?;
            values = values.with_name(name, value);
        } else {
            values = values.with_index(item.index, value);
        }
    }
    Ok(values)
}

fn stage_with(
    library: &Library,
    name: &str,
    constants: FunctionConstantValues,
) -> Result<StageSource, String> {
    let function = library.function(name).map_err(|e| format!("{name}: {e}"))?;
    let mut descriptor = FunctionDescriptor::new(function);
    descriptor.constants = constants;
    descriptor.specialized = true;
    Ok(StageSource::Function(descriptor))
}

fn stage(library: &Library, name: &str) -> Result<StageSource, String> {
    stage_with(library, name, FunctionConstantValues::defaults())
}

fn color_attachment(raw: &RnColorAttachment) -> Result<ColorAttachmentDescriptor, String> {
    let mut attachment = ColorAttachmentDescriptor::new(pixel_format(raw.pixel_format)?);
    attachment.blending_enabled = raw.blending != 0;
    attachment.source_rgb_blend_factor =
        BlendFactor::try_from(raw.src_rgb).map_err(|e| e.to_string())?;
    attachment.destination_rgb_blend_factor =
        BlendFactor::try_from(raw.dst_rgb).map_err(|e| e.to_string())?;
    attachment.rgb_blend_operation =
        BlendOperation::try_from(raw.rgb_op).map_err(|e| e.to_string())?;
    attachment.source_alpha_blend_factor =
        BlendFactor::try_from(raw.src_alpha).map_err(|e| e.to_string())?;
    attachment.destination_alpha_blend_factor =
        BlendFactor::try_from(raw.dst_alpha).map_err(|e| e.to_string())?;
    attachment.alpha_blend_operation =
        BlendOperation::try_from(raw.alpha_op).map_err(|e| e.to_string())?;
    attachment.write_mask = ColorWriteMask::try_from(raw.write_mask).map_err(|e| e.to_string())?;
    Ok(attachment)
}

pub(crate) fn vertex_descriptor(
    attrs: *const RnVertexAttr,
    attr_count: u32,
    layouts: *const RnVertexLayout,
    layout_count: u32,
) -> Result<Option<VertexDescriptor>, String> {
    if attr_count == 0 && layout_count == 0 {
        return Ok(None);
    }
    let mut descriptor = VertexDescriptor::new();
    if attr_count > 0 {
        if attrs.is_null() {
            return Err("vertex attributes are null".into());
        }
        for (index, attr) in unsafe { std::slice::from_raw_parts(attrs, attr_count as usize) }
            .iter()
            .enumerate()
        {
            if attr.format == 0 {
                continue;
            }
            let format = VertexFormat::try_from(attr.format)
                .map_err(|e| format!("vertex format {}: {e}", attr.format))?;
            descriptor.attributes.insert(
                index as u32,
                VertexAttributeDescriptor::new(format, attr.offset, attr.buffer_index),
            );
        }
    }
    if layout_count > 0 {
        if layouts.is_null() {
            return Err("vertex layouts are null".into());
        }
        for layout in unsafe { std::slice::from_raw_parts(layouts, layout_count as usize) } {
            let step_function =
                VertexStepFunction::try_from(layout.step_function).map_err(|e| e.to_string())?;
            if layout.stride == 0 && step_function != VertexStepFunction::Constant {
                continue;
            }
            if layout.stride == 0 && layout.step_rate == 0 {
                continue;
            }
            let mut item = VertexBufferLayoutDescriptor::new(if layout.stride == u32::MAX {
                None
            } else {
                Some(layout.stride)
            });
            item.step_function = step_function;
            item.step_rate = if step_function == VertexStepFunction::Constant {
                0
            } else {
                layout.step_rate.max(1)
            };
            descriptor.layouts.insert(layout.buffer_index, item);
        }
    }
    Ok(Some(descriptor))
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_pipeline(
    device: *mut DeviceHandle,
    library: *mut LibraryHandle,
    name: *const c_char,
    out: *mut *mut ComputeHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    rn_m2v_compute_pipeline_ex(device, library, name, std::ptr::null(), 0, out, err, errlen)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_pipeline_ex(
    device: *mut DeviceHandle,
    library: *mut LibraryHandle,
    name: *const c_char,
    values: *const RnConstant,
    count: u32,
    out: *mut *mut ComputeHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_compute_configured(
        device,
        library,
        name,
        values,
        count,
        std::ptr::null(),
        out,
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_configured(
    device: *mut DeviceHandle,
    library: *mut LibraryHandle,
    name: *const c_char,
    values: *const RnConstant,
    count: u32,
    config: *const Kernel,
    out: *mut *mut ComputeHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(library) = library.as_ref() else {
        return fail(err, errlen, "library is null");
    };
    let mut leases = None;
    let result = cstr(name)
        .map_err(str::to_string)
        .and_then(|name| stage_with(&library.library, name, constants(values, count)?))
        .and_then(|kernel| {
            let mut desc = ComputePipelineDescriptor::new(kernel);
            if let Some(k) = config.as_ref() {
                attach(&mut desc.kernel, &k.links)?;
                desc.support_indirect_command_buffers = k.indirect != 0;
                desc.max_total_threads_per_threadgroup = nonzero(k.max_threads);
                desc.required_threads_per_threadgroup = required(k.required);
                desc.threadgroup_size_is_multiple_of_execution_width = k.multiple != 0;
                desc.support_adding_binary_functions = k.add_binary != 0;
                if k.reflection.requested() {
                    k.reflection.compute(
                        desc.reflection(&metal2vulkan::Budget::standard())
                            .map_err(|e| e.to_string())?,
                    )?;
                }
            }
            device
                .device
                .new_compute_pipeline_state(&desc, |s| device.samplers.number(s.len(), &mut leases))
                .map_err(|e| format!("compute pipeline: {e}"))
        });
    match result {
        Ok(state) => {
            unsafe { *out = Box::into_raw(Box::new(ComputeHandle { state, leases })) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_release(state: *mut ComputeHandle) {
    if !state.is_null() {
        unsafe { drop(Box::from_raw(state)) };
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_pipeline(
    device: *mut DeviceHandle,
    library: *mut LibraryHandle,
    vertex: *const c_char,
    fragment: *const c_char,
    out: *mut *mut RenderHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(library) = library.as_ref() else {
        return fail(err, errlen, "library is null");
    };
    let mut leases = None;
    let result = (|| {
        let vertex = stage(&library.library, cstr(vertex).map_err(str::to_string)?)?;
        let fragment = stage(&library.library, cstr(fragment).map_err(str::to_string)?)?;
        let mut descriptor = RenderPipelineDescriptor::new(vertex);
        descriptor.fragment = Some(fragment);
        descriptor.color_attachments[0] =
            Some(ColorAttachmentDescriptor::new(PixelFormat::RGBA8Unorm));
        device
            .device
            .new_render_pipeline_state(&descriptor, |s| {
                device.samplers.number(s.len(), &mut leases)
            })
            .map_err(|e| format!("render pipeline: {e}"))
    })();
    match result {
        Ok(state) => {
            unsafe { *out = Box::into_raw(Box::new(RenderHandle::new(state, leases))) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

// Fast size gate on the state creation path. Avoid computing unrelated
// imageblock, threadgroup, and mesh properties for every small UI pipeline.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_code_bytes(state: *const RenderHandle) -> u64 {
    state.as_ref().map_or(0, |s| s.state.allocated_size())
}

// Best effort only. The runtime shares a finish with a racing first draw,
// and a failed speculative compile is retried normally by that draw.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_finish(state: *const RenderHandle) -> i32 {
    let Some(state) = state.as_ref() else {
        return 1;
    };
    i32::from(state.state.finish_pipeline().is_err())
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_release(state: *mut RenderHandle) {
    if !state.is_null() {
        unsafe { drop(Box::from_raw(state)) };
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_pipeline_ex(
    device: *mut DeviceHandle,
    vertex_library: *mut LibraryHandle,
    vertex: *const c_char,
    fragment_library: *mut LibraryHandle,
    fragment: *const c_char,
    color: *const RnColorAttachment,
    attrs: *const RnVertexAttr,
    attr_count: u32,
    layouts: *const RnVertexLayout,
    layout_count: u32,
    vertex_constants: *const RnConstant,
    vertex_constant_count: u32,
    fragment_constants: *const RnConstant,
    fragment_constant_count: u32,
    out: *mut *mut RenderHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(vertex_library) = vertex_library.as_ref() else {
        return fail(err, errlen, "vertex library is null");
    };
    let mut leases = None;
    let result = (|| {
        let vertex = stage_with(
            &vertex_library.library,
            cstr(vertex).map_err(str::to_string)?,
            constants(vertex_constants, vertex_constant_count)?,
        )?;
        let mut descriptor = RenderPipelineDescriptor::new(vertex);
        if !fragment.is_null() {
            let fragment_library = fragment_library
                .as_ref()
                .ok_or("fragment library is null")?;
            descriptor.fragment = Some(stage_with(
                &fragment_library.library,
                cstr(fragment).map_err(str::to_string)?,
                constants(fragment_constants, fragment_constant_count)?,
            )?);
        }
        if !color.is_null() {
            descriptor.color_attachments[0] = Some(color_attachment(unsafe { &*color })?);
        }
        descriptor.vertex_descriptor = vertex_descriptor(attrs, attr_count, layouts, layout_count)?;
        device
            .device
            .new_render_pipeline_state(&descriptor, |s| {
                device.samplers.number(s.len(), &mut leases)
            })
            .map_err(|e| format!("render pipeline: {e}"))
    })();
    match result {
        Ok(state) => {
            unsafe { *out = Box::into_raw(Box::new(RenderHandle::new(state, leases))) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_pipeline_full(
    device: *mut DeviceHandle,
    vertex_library: *mut LibraryHandle,
    vertex: *const c_char,
    fragment_library: *mut LibraryHandle,
    fragment: *const c_char,
    colors: *const RnColorAttachment,
    color_count: u32,
    depth_format: u32,
    stencil_format: u32,
    sample_count: u32,
    flags: u32,
    input_topology: u32,
    attrs: *const RnVertexAttr,
    attr_count: u32,
    layouts: *const RnVertexLayout,
    layout_count: u32,
    vertex_constants: *const RnConstant,
    vertex_constant_count: u32,
    fragment_constants: *const RnConstant,
    fragment_constant_count: u32,
    out: *mut *mut RenderHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_render_configured(
        device,
        vertex_library,
        vertex,
        fragment_library,
        fragment,
        colors,
        color_count,
        depth_format,
        stencil_format,
        sample_count,
        flags,
        input_topology,
        attrs,
        attr_count,
        layouts,
        layout_count,
        vertex_constants,
        vertex_constant_count,
        fragment_constants,
        fragment_constant_count,
        std::ptr::null(),
        out,
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_configured(
    device: *mut DeviceHandle,
    vertex_library: *mut LibraryHandle,
    vertex: *const c_char,
    fragment_library: *mut LibraryHandle,
    fragment: *const c_char,
    colors: *const RnColorAttachment,
    color_count: u32,
    depth_format: u32,
    stencil_format: u32,
    sample_count: u32,
    flags: u32,
    input_topology: u32,
    attrs: *const RnVertexAttr,
    attr_count: u32,
    layouts: *const RnVertexLayout,
    layout_count: u32,
    vertex_constants: *const RnConstant,
    vertex_constant_count: u32,
    fragment_constants: *const RnConstant,
    fragment_constant_count: u32,
    config: *const Graphics,
    out: *mut *mut RenderHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(vertex_library) = vertex_library.as_ref() else {
        return fail(err, errlen, "vertex library is null");
    };
    if color_count > 8 {
        return fail(err, errlen, "too many color attachments");
    }
    let mut leases = None;
    let result = (|| {
        let vertex = stage_with(
            &vertex_library.library,
            cstr(vertex).map_err(str::to_string)?,
            constants(vertex_constants, vertex_constant_count)?,
        )?;
        let mut descriptor = RenderPipelineDescriptor::new(vertex);
        if !fragment.is_null() {
            let fragment_library = fragment_library
                .as_ref()
                .ok_or("fragment library is null")?;
            descriptor.fragment = Some(stage_with(
                &fragment_library.library,
                cstr(fragment).map_err(str::to_string)?,
                constants(fragment_constants, fragment_constant_count)?,
            )?);
        }
        if color_count > 0 {
            if colors.is_null() {
                return Err("color attachments are null".into());
            }
            for (idx, item) in unsafe { std::slice::from_raw_parts(colors, color_count as usize) }
                .iter()
                .enumerate()
            {
                if item.pixel_format != 0 {
                    descriptor.color_attachments[idx] = Some(color_attachment(item)?);
                }
            }
        }
        if depth_format != 0 {
            descriptor.depth_format = Some(pixel_format(depth_format)?);
        }
        if stencil_format != 0 {
            descriptor.stencil_format = Some(pixel_format(stencil_format)?);
        }
        descriptor.raster_sample_count = sample_count.max(1);
        descriptor.alpha_to_coverage = (flags & 1) != 0;
        descriptor.alpha_to_one = (flags & 2) != 0;
        descriptor.rasterization_enabled = (flags & 4) == 0;
        descriptor.input_primitive_topology =
            PrimitiveTopologyClass::try_from(input_topology).map_err(|e| e.to_string())?;
        descriptor.vertex_descriptor = vertex_descriptor(attrs, attr_count, layouts, layout_count)?;
        if let Some(g) = config.as_ref() {
            use metal2vulkan::metal::*;
            let mut t = metal2vulkan::pipeline::TessellationDescriptor::default();
            t.max_tessellation_factor = g.max_factor;
            t.partition_mode =
                TessellationPartitionMode::try_from(g.partition).map_err(|e| e.to_string())?;
            t.factor_format =
                TessellationFactorFormat::try_from(g.format).map_err(|e| e.to_string())?;
            t.factor_step_function =
                TessellationFactorStepFunction::try_from(g.step).map_err(|e| e.to_string())?;
            t.output_winding_order = Winding::try_from(g.winding).map_err(|e| e.to_string())?;
            t.control_point_index_type =
                TessellationControlPointIndexType::try_from(g.control_type)
                    .map_err(|e| e.to_string())?;
            t.factor_scale_enabled = g.scale != 0;
            descriptor.tessellation = Some(t);
            descriptor.max_vertex_amplification_count = g.amplification.max(1);
            descriptor.support_indirect_command_buffers = flags & 8 != 0;
            descriptor.support_adding_vertex_binary_functions = flags & 16 != 0;
            descriptor.support_adding_fragment_binary_functions = flags & 32 != 0;
            attach(&mut descriptor.vertex, &g.links[0])?;
            if let Some(f) = descriptor.fragment.as_mut() {
                attach(f, &g.links[1])?;
            }
            if g.reflection.requested() {
                g.reflection.render(
                    descriptor
                        .reflection(&metal2vulkan::Budget::standard())
                        .map_err(|e| e.to_string())?,
                )?;
            }
        }
        device
            .device
            .new_render_pipeline_state(&descriptor, |s| {
                device.samplers.number(s.len(), &mut leases)
            })
            .map_err(|e| format!("render pipeline: {e}"))
    })();
    match result {
        Ok(state) => {
            unsafe { *out = Box::into_raw(Box::new(RenderHandle::new(state, leases))) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_access_covers_both_stages_and_unbound_writes() {
        use BindingAccess::{ReadOnly, ReadWrite, WriteOnly};
        let sampled = [(3, ReadOnly), (7, ReadOnly)];
        assert!(!render_may_write(false, sampled.into_iter()));
        assert!(render_may_write(true, sampled.into_iter()));
        for write in [WriteOnly, ReadWrite] {
            let written = [(3, write)];
            assert!(render_may_write(false, sampled.into_iter().chain(written)));
            assert!(render_may_write(false, written.into_iter().chain(sampled)));
        }
    }
}

use metal2vulkan_runtime::{LinkedFunction, MeshPipelineDescriptor};
#[repr(C)]
pub struct Function {
    pub(super) library: *const LibraryHandle,
    pub(super) name: *const c_char,
    alias: *const c_char,
    pub(super) values: *const RnConstant,
    pub(super) count: u32,
    specialized: u32,
    binary: u32,
    kind: u32,
}
#[repr(C)]
pub struct Links {
    items: *const Function,
    count: u32,
}
#[repr(C)]
pub struct Graphics {
    links: [Links; 2],
    max_factor: u32,
    partition: u32,
    format: u32,
    step: u32,
    winding: u32,
    control_type: u32,
    scale: u32,
    amplification: u32,
    reflection: ReflectionSink,
}
#[repr(C)]
pub struct Kernel {
    links: Links,
    indirect: u32,
    max_threads: u32,
    multiple: u32,
    required: [u32; 3],
    add_binary: u32,
    reflection: ReflectionSink,
}
#[repr(C)]
pub struct Mesh {
    object: Function,
    mesh: Function,
    fragment: Function,
    links: [Links; 3],
    colors: [RnColorAttachment; 8],
    depth: u32,
    stencil: u32,
    samples: u32,
    flags: u32,
    max_object: u32,
    max_mesh: u32,
    max_groups: u32,
    payload: u32,
    amplification: u32,
    object_threads: [u32; 3],
    mesh_threads: [u32; 3],
    reflection: ReflectionSink,
}
fn nonzero(n: u32) -> Option<u32> {
    (n != 0).then_some(n)
}
fn required(s: [u32; 3]) -> Option<[u32; 3]> {
    (s != [0; 3]).then_some(s)
}
impl Function {
    unsafe fn source(&self) -> Result<Option<StageSource>, String> {
        let Some(lib) = self.library.as_ref() else {
            return Ok(None);
        };
        Ok(Some(stage_with(
            &lib.library,
            cstr(self.name)?,
            constants(self.values, self.count)?,
        )?))
    }
    pub(super) unsafe fn linked(&self) -> Result<LinkedFunction, String> {
        let lib = self.library.as_ref().ok_or("missing linked library")?;
        let mut f = LinkedFunction::new(
            lib.library
                .function(cstr(self.name)?)
                .map_err(|e| e.to_string())?,
        );
        f.constants = constants(self.values, self.count)?;
        f.precompiled = self.binary != 0;
        f.specialized = self.specialized != 0;
        if !self.alias.is_null() {
            f.specialized_name = Some(cstr(self.alias)?.to_owned());
        }
        Ok(f)
    }
}
impl Links {
    pub(super) unsafe fn list(&self) -> Result<&[Function], String> {
        if self.count == 0 {
            return Ok(&[]);
        }
        if self.items.is_null() {
            return Err("missing linked functions".into());
        }
        Ok(std::slice::from_raw_parts(self.items, self.count as usize))
    }
}
unsafe fn attach(src: &mut StageSource, links: &Links) -> Result<(), String> {
    let StageSource::Function(fd) = src else {
        return Err("expected function source".into());
    };
    for f in links.list()? {
        let list = match f.kind {
            0 => &mut fd.linked.functions,
            1 => &mut fd.linked.private_functions,
            2 => &mut fd.linked.binary_functions,
            _ => return Err("unknown function list".into()),
        };
        list.push(f.linked()?);
    }
    Ok(())
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_mesh_pipeline(
    dev: *const DeviceHandle,
    desc: *const Mesh,
    out: *mut *mut RenderHandle,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    let Some(out) = out.as_mut() else {
        return fail(err, cap, "missing output");
    };
    *out = std::ptr::null_mut();
    advanced::finish(
        (|| {
            let d = dev.as_ref().ok_or("no device")?;
            let m = desc.as_ref().ok_or("no mesh descriptor")?;
            let mut p = MeshPipelineDescriptor::new(m.mesh.source()?.ok_or("no mesh function")?);
            p.object = m.object.source()?;
            p.fragment = m.fragment.source()?;
            if let Some(o) = &mut p.object {
                attach(o, &m.links[0])?;
            }
            attach(&mut p.mesh, &m.links[1])?;
            if let Some(f) = &mut p.fragment {
                attach(f, &m.links[2])?;
            }
            for (i, c) in m.colors.iter().enumerate() {
                if c.pixel_format != 0 {
                    p.color_attachments[i] = Some(color_attachment(c)?)
                }
            }
            if m.depth != 0 {
                p.depth_format = Some(pixel_format(m.depth)?)
            }
            if m.stencil != 0 {
                p.stencil_format = Some(pixel_format(m.stencil)?)
            }
            p.raster_sample_count = m.samples.max(1);
            p.alpha_to_coverage = m.flags & 1 != 0;
            p.alpha_to_one = m.flags & 2 != 0;
            p.rasterization_enabled = m.flags & 4 == 0;
            p.support_indirect_command_buffers = m.flags & 8 != 0;
            p.object_threadgroup_size_is_multiple_of_thread_execution_width = m.flags & 16 != 0;
            p.mesh_threadgroup_size_is_multiple_of_thread_execution_width = m.flags & 32 != 0;
            p.max_total_threads_per_mesh_threadgroup = nonzero(m.max_mesh);
            p.max_total_threads_per_object_threadgroup = nonzero(m.max_object);
            p.max_total_threadgroups_per_mesh_grid = nonzero(m.max_groups);
            p.payload_memory_length = nonzero(m.payload);
            p.max_vertex_amplification_count = m.amplification.max(1);
            p.required_threads_per_object_threadgroup = required(m.object_threads);
            p.required_threads_per_mesh_threadgroup = required(m.mesh_threads);
            if m.reflection.requested() {
                m.reflection.render(
                    p.reflection(&metal2vulkan::Budget::standard())
                        .map_err(|e| e.to_string())?,
                )?;
            }
            let mut leases = None;
            let state = d
                .device
                .new_mesh_render_pipeline_state(&p, |s| d.samplers.number(s.len(), &mut leases))
                .map_err(|e| e.to_string())?;
            *out = Box::into_raw(Box::new(RenderHandle::new(state, leases)));
            Ok(())
        })(),
        err,
        cap,
    )
}
