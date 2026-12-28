// SPDX-License-Identifier: LGPL-3.0-or-later
//! Render and mesh pipeline states, depth-stencil states, render passes and the render command encoder.

use std::ffi::{c_char, c_void};
use std::ptr::null_mut;
use std::sync::Arc;

use metal2vulkan::metal::{self, BlendFactor, BlendOperation, CompareFunction, PixelFormat, StencilOperation, VertexFormat, VertexStepFunction};
use metal2vulkan::metal::state::{DepthStencilDescriptor, StencilDescriptor};
use metal2vulkan::pipeline::{FunctionDescriptor, LinkedFunction, 
    ColorAttachmentDescriptor, MeshPipelineDescriptor, NumberedSampler, RenderPipelineDescriptor, StageSource, TessellationDescriptor, VertexAttributeDescriptor,
    VertexBufferLayoutDescriptor, VertexDescriptor,
};
use metal2vulkan_runtime as rt;

use crate::encode::usage;
use crate::{call, function_descriptor, text, give, heap::Heap, sampler::Sampler, take, texture::Texture, Buffer, Constant, Device, Indices};

/// A function of a pipeline descriptor; no name: none.
#[repr(C)]
pub struct Function {
    library: *const rt::Library,
    name: *const c_char,
    constants: *const Constant,
    nconstants: u32,
    specialized: u32,
    specialized_name: *const c_char,
    // The stage's linked functions: `nfunctions` of `functions`, then `nprivate` private and `nbinary` binary ones.
    linked: *const Function,
    nfunctions: u32,
    nprivate: u32,
    nbinary: u32,
}

impl Function {
    pub(crate) unsafe fn linked_function(&self) -> Result<LinkedFunction, String> {
        let d = function_descriptor(self.library, self.name, self.constants, self.nconstants, self.specialized != 0)?;
        let mut f = LinkedFunction::new(d.function).with_specialized(self.specialized != 0);
        if self.nconstants != 0 {
            f = f.with_constants(d.constants);
        }
        if let Some(name) = text(self.specialized_name)? {
            f = f.with_specialized_name(name);
        }
        Ok(f)
    }

    /// None: no name, so no function.
    pub(crate) unsafe fn described(&self) -> Result<Option<FunctionDescriptor>, String> {
        if self.name.is_null() {
            return Ok(None);
        }
        let mut d = function_descriptor(self.library, self.name, self.constants, self.nconstants, self.specialized != 0)?;
        let n = (self.nfunctions + self.nprivate + self.nbinary) as usize;
        for k in 0..n {
            let f = (*self.linked.add(k)).linked_function()?;
            let list = if k < self.nfunctions as usize {
                &mut d.linked.functions
            } else if k < (self.nfunctions + self.nprivate) as usize {
                &mut d.linked.private_functions
            } else {
                &mut d.linked.binary_functions
            };
            list.push(f);
        }
        Ok(Some(d))
    }
}

#[repr(C)]
pub struct Color {
    pixel_format: u32,
    blending: u32,
    source_rgb: u32,
    destination_rgb: u32,
    rgb_operation: u32,
    source_alpha: u32,
    destination_alpha: u32,
    alpha_operation: u32,
    write_mask: u32,
}

#[repr(C)]
pub struct Attribute {
    index: u32,
    format: u32,
    offset: u32,
    buffer_index: u32,
}

#[repr(C)]
pub struct Layout {
    index: u32,
    stride: u32, // u32::MAX: given at each bind
    step_function: u32,
    step_rate: u32,
}

#[repr(C)]
pub struct PipelineDescriptor {
    vertex: Function,
    fragment: Function,
    object: Function,
    mesh: Function, // a name here: a mesh pipeline, and vertex is not read
    attributes: *const Attribute,
    nattributes: u32,
    layouts: *const Layout,
    nlayouts: u32,
    color: [Color; 8],
    depth_format: u32,
    stencil_format: u32,
    sample_count: u32,
    alpha_to_coverage: u32,
    alpha_to_one: u32,
    rasterization: u32,
    topology: u32,
    max_amplification: u32,
    tess_max_factor: u32,
    tess_partition: u32,
    tess_factor_format: u32,
    tess_step_function: u32,
    tess_winding: u32,
    tess_index_type: u32,
    tess_factor_scale: u32,
    payload_length: u32,
    max_object_threads: u32,
    max_mesh_threads: u32,
    max_mesh_groups: u32,
    private: Private,
}

/// MTLRenderPipelineDescriptor's private properties, which OpenGL on Metal sets. `set` 0: Metal's defaults, the other fields unread.
#[repr(C)]
pub struct Private {
    set: u32,
    open_gl: u32,
    alpha_test: u32,
    alpha_function: u32,
    logic_operation_enabled: u32,
    logic_operation: u32,
    point_smooth: u32,
    sample_coverage: f32,
    sample_mask: u64,
}

macro_rules! of {
    ($ty:ty, $v:expr) => {
        <$ty>::try_from($v).map_err(|e| e.to_string())?
    };
}

pub(crate) enum Described {
    Vertex(RenderPipelineDescriptor),
    Mesh(MeshPipelineDescriptor),
}

impl PipelineDescriptor {
    unsafe fn stage(f: &Function) -> Result<Option<StageSource>, String> {
        Ok(f.described()?.map(StageSource::Function))
    }

    fn colors(&self) -> Result<[Option<ColorAttachmentDescriptor>; 8], String> {
        let mut out: [Option<ColorAttachmentDescriptor>; 8] = Default::default();
        for (slot, c) in out.iter_mut().zip(&self.color).filter(|(_, c)| c.pixel_format != 0) {
            let mut a = ColorAttachmentDescriptor::new(of!(PixelFormat, c.pixel_format));
            a.blending_enabled = c.blending != 0;
            a.source_rgb_blend_factor = of!(BlendFactor, c.source_rgb);
            a.destination_rgb_blend_factor = of!(BlendFactor, c.destination_rgb);
            a.rgb_blend_operation = of!(BlendOperation, c.rgb_operation);
            a.source_alpha_blend_factor = of!(BlendFactor, c.source_alpha);
            a.destination_alpha_blend_factor = of!(BlendFactor, c.destination_alpha);
            a.alpha_blend_operation = of!(BlendOperation, c.alpha_operation);
            a.write_mask = of!(metal::ColorWriteMask, c.write_mask);
            *slot = Some(a);
        }
        Ok(out)
    }

    pub(crate) unsafe fn to_rt(&self) -> Result<Described, String> {
        let format = |v: u32| -> Result<Option<PixelFormat>, String> {
            Ok(match v {
                0 => None,
                v => Some(of!(PixelFormat, v)),
            })
        };
        if let Some(mesh) = Self::stage(&self.mesh)? {
            let mut d = MeshPipelineDescriptor::new(mesh);
            d.object = Self::stage(&self.object)?;
            d.fragment = Self::stage(&self.fragment)?;
            d.color_attachments = self.colors()?;
            d.depth_format = format(self.depth_format)?;
            d.stencil_format = format(self.stencil_format)?;
            d.raster_sample_count = self.sample_count;
            d.alpha_to_coverage = self.alpha_to_coverage != 0;
            d.alpha_to_one = self.alpha_to_one != 0;
            d.rasterization_enabled = self.rasterization != 0;
            d.max_vertex_amplification_count = self.max_amplification.max(1);
            d.payload_memory_length = Some(self.payload_length).filter(|&n| n != 0);
            d.max_total_threads_per_object_threadgroup = Some(self.max_object_threads).filter(|&n| n != 0);
            d.max_total_threads_per_mesh_threadgroup = Some(self.max_mesh_threads).filter(|&n| n != 0);
            d.max_total_threadgroups_per_mesh_grid = Some(self.max_mesh_groups).filter(|&n| n != 0);
            return Ok(Described::Mesh(d));
        }
        let mut d = RenderPipelineDescriptor::new(Self::stage(&self.vertex)?.ok_or("no vertex function")?);
        d.fragment = Self::stage(&self.fragment)?;
        if self.nattributes != 0 {
            let mut v = VertexDescriptor::new();
            for a in std::slice::from_raw_parts(self.attributes, self.nattributes as usize) {
                v.attributes.insert(a.index, VertexAttributeDescriptor::new(of!(VertexFormat, a.format), a.offset, a.buffer_index));
            }
            for l in std::slice::from_raw_parts(self.layouts, self.nlayouts as usize) {
                let mut layout = VertexBufferLayoutDescriptor::new(Some(l.stride).filter(|&s| s != u32::MAX));
                layout.step_function = of!(VertexStepFunction, l.step_function);
                layout.step_rate = l.step_rate;
                v.layouts.insert(l.index, layout);
            }
            d.vertex_descriptor = Some(v);
        }
        d.color_attachments = self.colors()?;
        d.depth_format = format(self.depth_format)?;
        d.stencil_format = format(self.stencil_format)?;
        d.raster_sample_count = self.sample_count;
        d.alpha_to_coverage = self.alpha_to_coverage != 0;
        d.alpha_to_one = self.alpha_to_one != 0;
        d.rasterization_enabled = self.rasterization != 0;
        d.input_primitive_topology = of!(metal::PrimitiveTopologyClass, self.topology);
        d.max_vertex_amplification_count = self.max_amplification.max(1);
        let p = &self.private;
        if p.set != 0 {
            d.private.open_gl_mode_enabled = p.open_gl != 0;
            d.private.alpha_test_enabled = p.alpha_test != 0;
            d.private.alpha_test_function = p.alpha_function.into();
            d.private.logic_operation_enabled = p.logic_operation_enabled != 0;
            d.private.logic_operation = p.logic_operation.into();
            d.private.point_smooth_enabled = p.point_smooth != 0;
            d.private.sample_coverage = p.sample_coverage;
            d.private.sample_mask = p.sample_mask;
        }
        // Read by the runtime for a post-tessellation vertex function alone, as Metal does.
        let mut t = TessellationDescriptor::default();
        t.max_tessellation_factor = self.tess_max_factor;
        t.partition_mode = of!(metal::TessellationPartitionMode, self.tess_partition);
        t.factor_format = of!(metal::TessellationFactorFormat, self.tess_factor_format);
        t.factor_step_function = of!(metal::TessellationFactorStepFunction, self.tess_step_function);
        t.output_winding_order = of!(metal::Winding, self.tess_winding);
        t.control_point_index_type = of!(metal::TessellationControlPointIndexType, self.tess_index_type);
        t.factor_scale_enabled = self.tess_factor_scale != 0;
        d.tessellation = Some(t);
        Ok(Described::Vertex(d))
    }
}

/// A render pipeline state with the sampler indices of its constexpr samplers.
pub struct Pipeline {
    state: Option<rt::RenderPipelineState>,
    ids: Vec<u32>,
    samplers: Arc<Indices>,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.state = None;
        self.samplers.free().extend(self.ids.drain(..));
    }
}

fn add_dynamic_libs(stage: &mut metal2vulkan::pipeline::StageSource, pre: &metal2vulkan::pipeline::DynamicLibraries, extra: &metal2vulkan::pipeline::DynamicLibraries) {
    let metal2vulkan::pipeline::StageSource::Function(ref mut f) = stage else { return; };
    for l in &pre.preloaded { f.libraries = std::mem::take(&mut f.libraries).with_preloaded(l.clone()); }
    for l in &extra.preloaded { f.libraries = std::mem::take(&mut f.libraries).with_preloaded(l.clone()); }
}

fn apply_dynamic_libs(described: &mut Described, pre: &metal2vulkan::pipeline::DynamicLibraries, vertex: &metal2vulkan::pipeline::DynamicLibraries, fragment: &metal2vulkan::pipeline::DynamicLibraries) {
    match described {
        Described::Vertex(d) => {
            add_dynamic_libs(&mut d.vertex, pre, vertex);
            if let Some(f) = d.fragment.as_mut() { add_dynamic_libs(f, pre, fragment); }
        }
        Described::Mesh(d) => {
            add_dynamic_libs(&mut d.mesh, pre, vertex);
            if let Some(f) = d.object.as_mut() { add_dynamic_libs(f, pre, vertex); }
            if let Some(f) = d.fragment.as_mut() { add_dynamic_libs(f, pre, fragment); }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_pipeline_new(d: *mut Device, descriptor: *const PipelineDescriptor) -> *mut Pipeline {
    rn_rt_render_pipeline_new_preloaded(d, descriptor, std::ptr::null(), 0, std::ptr::null(), 0, std::ptr::null(), 0)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_pipeline_new_preloaded(
    d: *mut Device,
    descriptor: *const PipelineDescriptor,
    preloaded: *const crate::DynamicLibrary,
    npreloaded: u32,
    vertex_preloaded: *const crate::DynamicLibrary,
    nvertex_preloaded: u32,
    fragment_preloaded: *const crate::DynamicLibrary,
    nfragment_preloaded: u32,
) -> *mut Pipeline {
    call(null_mut(), || {
        let pre = crate::dynamic_libraries(preloaded, npreloaded)?;
        let vertex = crate::dynamic_libraries(vertex_preloaded, nvertex_preloaded)?;
        let fragment = crate::dynamic_libraries(fragment_preloaded, nfragment_preloaded)?;
        let d = &*d;
        let mut described = (*descriptor).to_rt()?;
        apply_dynamic_libs(&mut described, &pre, &vertex, &fragment);
        let samplers = d.samplers.clone();
        let mut made = Pipeline { state: None, ids: Vec::new(), samplers: samplers.clone() };
        let ids = &mut made.ids;
        let number = |wanted: &[NumberedSampler]| {
            let mut free = samplers.free();
            let n = wanted.len().min(free.len());
            ids.extend(free.drain(..n));
            Ok(ids.clone())
        };
        let state = match &described {
            Described::Vertex(v) => d.device.new_render_pipeline_state(v, number),
            Described::Mesh(m) => d.device.new_mesh_render_pipeline_state(m, number),
        };
        let state = state.map_err(|e| e.to_string())?;
        state.finish_pipeline().map_err(|e| e.to_string())?;
        made.state = Some(state);
        Ok(give(made))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_pipeline_free(p: *mut Pipeline) {
    take(p)
}

#[repr(C)]
pub struct Stencil {
    compare: u32,
    stencil_fail: u32,
    depth_fail: u32,
    pass: u32,
    read_mask: u32,
    write_mask: u32,
}

#[repr(C)]
pub struct DepthStencil {
    depth_compare: u32,
    depth_write: u32,
    front: Stencil,
    back: Stencil,
}

impl Stencil {
    fn to_rt(&self) -> Result<StencilDescriptor, String> {
        let mut s = StencilDescriptor::default();
        s.stencil_compare_function = of!(CompareFunction, self.compare);
        s.stencil_failure_operation = of!(StencilOperation, self.stencil_fail);
        s.depth_failure_operation = of!(StencilOperation, self.depth_fail);
        s.depth_stencil_pass_operation = of!(StencilOperation, self.pass);
        s.read_mask = self.read_mask;
        s.write_mask = self.write_mask;
        Ok(s)
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_depth_stencil_new(d: *mut Device, s: *const DepthStencil) -> *mut rt::DepthStencilState {
    call(null_mut(), || {
        let s = &*s;
        let mut out = DepthStencilDescriptor::default();
        out.depth_compare_function = of!(CompareFunction, s.depth_compare);
        out.depth_write_enabled = s.depth_write != 0;
        out.front_face_stencil = s.front.to_rt()?;
        out.back_face_stencil = s.back.to_rt()?;
        Ok(give((*d).device.new_depth_stencil_state(&out)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_depth_stencil_free(s: *mut rt::DepthStencilState) {
    take(s)
}

#[repr(C)]
pub struct Attachment {
    texture: *const Texture,
    resolve: *const Texture,
    level: u32,
    slice: u32,
    depth_plane: u32,
    resolve_level: u32,
    resolve_slice: u32,
    resolve_depth_plane: u32,
    load: u32,
    store: u32,
    resolve_filter: u32,
    clear: [f64; 4],
}

#[repr(C)]
pub struct Pass {
    color: [Attachment; 8],
    depth: Attachment,
    stencil: Attachment,
    width: u32,
    height: u32,
    sample_count: u32,
    array_length: u32,
    visibility: *const Buffer,
    visibility_type: u32,
    sample_positions: *const [f32; 2],
    nsample_positions: u32,
    open_gl: u32,
}

fn load(v: u32) -> Result<rt::LoadAction, String> {
    Ok(match v {
        0 => rt::LoadAction::DontCare,
        1 => rt::LoadAction::Load,
        2 => rt::LoadAction::Clear,
        v => return Err(format!("MTLLoadAction {v}")),
    })
}

fn store(v: u32) -> Result<rt::StoreAction, String> {
    use rt::StoreAction as S;
    Ok(match v {
        0 => S::DontCare,
        1 => S::Store,
        2 => S::MultisampleResolve,
        3 => S::StoreAndMultisampleResolve,
        4 => S::Unknown,
        5 => S::CustomSampleDepthStore,
        v => return Err(format!("MTLStoreAction {v}")),
    })
}

unsafe fn texture(t: *const Texture) -> Option<rt::Texture> {
    t.as_ref().map(|t| t.texture.clone())
}

impl Pass {
    unsafe fn to_rt(&self) -> Result<rt::RenderPassDescriptor, String> {
        let mut d = rt::RenderPassDescriptor::default();
        d.open_gl_mode_enabled = self.open_gl != 0;
        for (to, a) in d.color_attachments.iter_mut().zip(&self.color) {
            if a.texture.is_null() {
                continue;
            }
            to.texture = texture(a.texture);
            to.resolve_texture = texture(a.resolve);
            (to.level, to.slice, to.depth_plane) = (a.level, a.slice, a.depth_plane);
            (to.resolve_level, to.resolve_slice, to.resolve_depth_plane) = (a.resolve_level, a.resolve_slice, a.resolve_depth_plane);
            (to.load_action, to.store_action) = (load(a.load)?, store(a.store)?);
            to.clear_color = rt::ClearColor { red: a.clear[0], green: a.clear[1], blue: a.clear[2], alpha: a.clear[3] };
        }
        let a = &self.depth;
        if !a.texture.is_null() {
            let to = &mut d.depth_attachment;
            to.texture = texture(a.texture);
            to.resolve_texture = texture(a.resolve);
            (to.level, to.slice) = (a.level, a.slice);
            (to.resolve_level, to.resolve_slice, to.resolve_depth_plane) = (a.resolve_level, a.resolve_slice, a.resolve_depth_plane);
            (to.load_action, to.store_action) = (load(a.load)?, store(a.store)?);
            to.clear_depth = a.clear[0];
            to.depth_resolve_filter = match a.resolve_filter {
                0 => rt::MultisampleDepthResolveFilter::Sample0,
                1 => rt::MultisampleDepthResolveFilter::Min,
                2 => rt::MultisampleDepthResolveFilter::Max,
                v => return Err(format!("MTLMultisampleDepthResolveFilter {v}")),
            };
        }
        let a = &self.stencil;
        if !a.texture.is_null() {
            let to = &mut d.stencil_attachment;
            to.texture = texture(a.texture);
            to.resolve_texture = texture(a.resolve);
            (to.level, to.slice) = (a.level, a.slice);
            (to.resolve_level, to.resolve_slice, to.resolve_depth_plane) = (a.resolve_level, a.resolve_slice, a.resolve_depth_plane);
            (to.load_action, to.store_action) = (load(a.load)?, store(a.store)?);
            to.clear_stencil = a.clear[0] as u32;
            to.stencil_resolve_filter = match a.resolve_filter {
                0 => rt::MultisampleStencilResolveFilter::Sample0,
                1 => rt::MultisampleStencilResolveFilter::DepthResolvedSample,
                v => return Err(format!("MTLMultisampleStencilResolveFilter {v}")),
            };
        }
        (d.render_target_width, d.render_target_height) = (self.width, self.height);
        d.default_raster_sample_count = self.sample_count;
        d.render_target_array_length = self.array_length;
        d.visibility_result_buffer = self.visibility.as_ref().map(|b| b.buffer.clone());
        d.visibility_result_type = match self.visibility_type {
            0 => rt::VisibilityResultType::Reset,
            1 => rt::VisibilityResultType::Accumulate,
            v => return Err(format!("MTLVisibilityResultType {v}")),
        };
        if self.nsample_positions != 0 {
            let p = std::slice::from_raw_parts(self.sample_positions, self.nsample_positions as usize);
            d.sample_positions = p.iter().map(|&[x, y]| rt::SamplePosition { x, y }).collect();
        }
        Ok(d)
    }
}

type Recorded = Box<dyn FnOnce(&mut rt::RenderCommandEncoder) -> Result<(), rt::Error>>;

/// The runtime has no parallel render encoder: a child of one records its calls, which its parent's encoder then makes in the children's order (rn_rt_render_replay).
pub enum Encoder {
    Direct(rt::RenderCommandEncoder),
    Recording(Vec<Recorded>),
}

pub(crate) unsafe fn on(e: *mut Encoder, f: impl FnOnce(&mut rt::RenderCommandEncoder) -> Result<(), rt::Error> + 'static) -> i32 {
    match &mut *e {
        Encoder::Direct(r) => call(0, || f(r).map(|()| 1).map_err(|e| e.to_string())),
        Encoder::Recording(list) => {
            list.push(Box::new(f));
            1
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_begin(c: *mut rt::CommandBuffer, pass: *const Pass) -> *mut Encoder {
    call(null_mut(), || {
        let pass = (*pass).to_rt()?;
        (*c).render_command_encoder(&pass).map(|e| give(Encoder::Direct(e))).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub extern "C" fn rn_rt_render_recorder() -> *mut Encoder {
    give(Encoder::Recording(Vec::new()))
}

/// Makes a child's calls on the parent's encoder and frees the child. Every call is made; the first refusal is the answer.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_replay(parent: *mut Encoder, child: *mut Encoder) -> i32 {
    let child = *Box::from_raw(child);
    call(0, || {
        let (Encoder::Direct(to), Encoder::Recording(list)) = (&mut *parent, child) else {
            return Err("a replay takes an encoder and a recorder".into());
        };
        let mut refused = None;
        for f in list {
            if let Err(e) = f(to) {
                refused.get_or_insert_with(|| e.to_string());
            }
        }
        refused.map_or(Ok(1), Err)
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_end(e: *mut Encoder) {
    call((), || {
        if let Encoder::Direct(r) = *Box::from_raw(e) {
            r.end_encoding();
        }
        Ok(())
    })
}

unsafe fn buffer(b: *const Buffer) -> Option<rt::Buffer> {
    b.as_ref().map(|b| b.buffer.clone())
}

unsafe fn bytes(p: *const c_void, length: usize) -> Vec<u8> {
    if length == 0 || p.is_null() {
        Vec::new()
    } else {
        std::slice::from_raw_parts(p.cast::<u8>(), length).to_vec()
    }
}

/// An argument of an enum the runtime takes: an unknown value refuses the call.
macro_rules! value {
    ($ty:ty, $v:expr) => {
        match <$ty>::try_from($v) {
            Ok(v) => v,
            Err(e) => return call(0, || Err(e.to_string())),
        }
    };
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_pipeline(e: *mut Encoder, p: *const Pipeline) -> i32 {
    let Some(state) = p.as_ref().and_then(|p| p.state.clone()) else { return call(0, || Err("no pipeline".into())) };
    on(e, move |r| r.set_render_pipeline_state(&state))
}

// stage: 0 vertex, 1 fragment, 2 object, 3 mesh.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_buffer(e: *mut Encoder, stage: u32, b: *const Buffer, offset: u64, index: u32) -> i32 {
    let b = buffer(b);
    on(e, move |r| match stage {
        0 => r.set_vertex_buffer(b.as_ref(), offset, index),
        1 => r.set_fragment_buffer(b.as_ref(), offset, index),
        2 => r.set_object_buffer(b.as_ref(), offset, index),
        _ => r.set_mesh_buffer(b.as_ref(), offset, index),
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_buffer_offset(e: *mut Encoder, stage: u32, offset: u64, index: u32) -> i32 {
    on(e, move |r| match stage {
        0 => r.set_vertex_buffer_offset(offset, index),
        1 => r.set_fragment_buffer_offset(offset, index),
        2 => r.set_object_buffer_offset(offset, index),
        _ => r.set_mesh_buffer_offset(offset, index),
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_bytes(e: *mut Encoder, stage: u32, p: *const c_void, length: usize, index: u32) -> i32 {
    let b = bytes(p, length);
    on(e, move |r| match stage {
        0 => r.set_vertex_bytes(&b, index),
        1 => r.set_fragment_bytes(&b, index),
        2 => r.set_object_bytes(&b, index),
        _ => r.set_mesh_bytes(&b, index),
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_vertex_buffer_stride(e: *mut Encoder, b: *const Buffer, offset: u64, stride: u64, index: u32) -> i32 {
    let b = buffer(b);
    on(e, move |r| r.set_vertex_buffer_with_attribute_stride(b.as_ref(), offset, stride, index))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_vertex_buffer_offset_stride(e: *mut Encoder, offset: u64, stride: u64, index: u32) -> i32 {
    on(e, move |r| r.set_vertex_buffer_offset_with_attribute_stride(offset, stride, index))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_vertex_bytes_stride(e: *mut Encoder, p: *const c_void, length: usize, stride: u64, index: u32) -> i32 {
    let b = bytes(p, length);
    on(e, move |r| r.set_vertex_bytes_with_attribute_stride(&b, stride, index))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_texture(e: *mut Encoder, stage: u32, t: *const Texture, index: u32) -> i32 {
    let t = texture(t);
    on(e, move |r| match stage {
        0 => r.set_vertex_texture(t.as_ref(), index),
        1 => r.set_fragment_texture(t.as_ref(), index),
        2 => r.set_object_texture(t.as_ref(), index),
        _ => r.set_mesh_texture(t.as_ref(), index),
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_sampler(e: *mut Encoder, stage: u32, s: *const Sampler, index: u32) -> i32 {
    let s = s.as_ref().map(|s| s.state.clone());
    on(e, move |r| match stage {
        0 => r.set_vertex_sampler_state(s.as_ref(), index),
        1 => r.set_fragment_sampler_state(s.as_ref(), index),
        2 => r.set_object_sampler_state(s.as_ref(), index),
        _ => r.set_mesh_sampler_state(s.as_ref(), index),
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_sampler_lod(e: *mut Encoder, stage: u32, s: *const Sampler, min: f32, max: f32, index: u32) -> i32 {
    let s = s.as_ref().map(|s| s.state.clone());
    on(e, move |r| match stage {
        0 => r.set_vertex_sampler_state_with_lod_clamps(s.as_ref(), min, max, index),
        1 => r.set_fragment_sampler_state_with_lod_clamps(s.as_ref(), min, max, index),
        2 => r.set_object_sampler_state_with_lod_clamps(s.as_ref(), min, max, index),
        _ => r.set_mesh_sampler_state_with_lod_clamps(s.as_ref(), min, max, index),
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_object_threadgroup_memory(e: *mut Encoder, length: u32, index: u32) -> i32 {
    on(e, move |r| r.set_object_threadgroup_memory_length(length, index))
}

/// MTLViewport's six doubles.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_viewports(e: *mut Encoder, v: *const [f64; 6], count: u32) -> i32 {
    let list: Vec<rt::Viewport> = std::slice::from_raw_parts(v, count as usize)
        .iter()
        .map(|&[origin_x, origin_y, width, height, znear, zfar]| rt::Viewport { origin_x, origin_y, width, height, znear, zfar })
        .collect();
    on(e, move |r| if list.len() == 1 { r.set_viewport(list[0]) } else { r.set_viewports(&list) })
}

/// MTLScissorRect's four integers.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_scissors(e: *mut Encoder, v: *const [u64; 4], count: u32) -> i32 {
    let list: Vec<rt::ScissorRect> =
        std::slice::from_raw_parts(v, count as usize).iter().map(|&[x, y, width, height]| rt::ScissorRect { x, y, width, height }).collect();
    on(e, move |r| {
        if list.len() == 1 {
            r.set_scissor_rect(list[0]);
            Ok(())
        } else {
            r.set_scissor_rects(&list)
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_cull_mode(e: *mut Encoder, mode: u32) -> i32 {
    let mode = value!(rt::CullMode, mode);
    on(e, move |r| {
        r.set_cull_mode(mode);
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_winding(e: *mut Encoder, winding: u32) -> i32 {
    let winding = value!(rt::Winding, winding);
    on(e, move |r| {
        r.set_front_facing_winding(winding);
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_fill_mode(e: *mut Encoder, mode: u32) -> i32 {
    let mode = value!(rt::TriangleFillMode, mode);
    on(e, move |r| r.set_triangle_fill_mode(mode))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_depth_clip(e: *mut Encoder, mode: u32) -> i32 {
    let mode = value!(rt::DepthClipMode, mode);
    on(e, move |r| r.set_depth_clip_mode(mode))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_depth_stencil(e: *mut Encoder, s: *const rt::DepthStencilState) -> i32 {
    let s = s.as_ref().cloned();
    on(e, move |r| r.set_depth_stencil_state(s.as_ref()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_alpha_test_reference(e: *mut Encoder, value: f32) -> i32 {
    on(e, move |r| {
        r.set_alpha_test_reference_value(value);
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_provoking_vertex(e: *mut Encoder, last: u32) -> i32 {
    on(e, move |r| r.set_provoking_vertex_mode(if last != 0 { rt::ProvokingVertexMode::LastVertex } else { rt::ProvokingVertexMode::FirstVertex }))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_restart(e: *mut Encoder, mode: u32, index: u32, lists: u32) -> i32 {
    use rt::PrimitiveRestart as P;
    on(e, move |r| {
        r.set_primitive_restart(match (mode, lists != 0) {
            (0, _) => P::Never,
            (1, false) => P::AllOnes,
            (1, true) => P::AllOnesInLists,
            (_, false) => P::Index(index),
            (_, true) => P::IndexInLists(index),
        })
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_depth_bias(e: *mut Encoder, bias: f32, slope: f32, clamp: f32) -> i32 {
    on(e, move |r| {
        r.set_depth_bias(bias, slope, clamp);
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_stencil_reference(e: *mut Encoder, front: u32, back: u32) -> i32 {
    on(e, move |r| {
        r.set_stencil_front_back_reference_value(front, back);
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_blend_color(e: *mut Encoder, red: f32, green: f32, blue: f32, alpha: f32) -> i32 {
    on(e, move |r| {
        r.set_blend_color(red, green, blue, alpha);
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_line_width(e: *mut Encoder, width: f32) -> i32 {
    on(e, move |r| {
        r.set_line_width(width);
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_visibility(e: *mut Encoder, mode: u32, offset: u64) -> i32 {
    let mode = match mode {
        0 => rt::VisibilityResultMode::Disabled,
        1 => rt::VisibilityResultMode::Boolean,
        2 => rt::VisibilityResultMode::Counting,
        m => return call(0, || Err(format!("MTLVisibilityResultMode {m}"))),
    };
    on(e, move |r| r.set_visibility_result_mode(mode, offset))
}

/// attachment: 0 to 7 colour, 8 depth, 9 stencil.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_store_action(e: *mut Encoder, attachment: u32, action: u32) -> i32 {
    let action = match store(action) {
        Ok(a) => a,
        Err(why) => return call(0, || Err(why)),
    };
    on(e, move |r| match attachment {
        8 => r.set_depth_store_action(action),
        9 => r.set_stencil_store_action(action),
        i => r.set_color_store_action(action, i as usize),
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_draw(e: *mut Encoder, primitive: u32, start: u32, count: u32, instances: u32, base_instance: u32) -> i32 {
    let primitive = value!(rt::PrimitiveType, primitive);
    on(e, move |r| r.draw_primitives(primitive, start, count, instances, base_instance))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_draw_indirect(e: *mut Encoder, primitive: u32, args: *const Buffer, offset: u64) -> i32 {
    let primitive = value!(rt::PrimitiveType, primitive);
    let Some(args) = buffer(args) else { return call(0, || Err("no indirect buffer".into())) };
    on(e, move |r| r.draw_primitives_indirect(primitive, &args, offset))
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn rn_rt_render_draw_indexed(
    e: *mut Encoder,
    primitive: u32,
    count: u32,
    index_type: u32,
    indices: *const Buffer,
    offset: u64,
    instances: u32,
    base_vertex: i32,
    base_instance: u32,
) -> i32 {
    let primitive = value!(rt::PrimitiveType, primitive);
    let index_type = value!(rt::IndexType, index_type);
    let Some(indices) = buffer(indices) else { return call(0, || Err("no index buffer".into())) };
    on(e, move |r| {
        let indices = rt::IndexBuffer { buffer: &indices, offset, index_type };
        r.draw_indexed_primitives(primitive, count, indices, instances, base_vertex, base_instance)
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_draw_indexed_indirect(
    e: *mut Encoder,
    primitive: u32,
    index_type: u32,
    indices: *const Buffer,
    offset: u64,
    args: *const Buffer,
    args_offset: u64,
) -> i32 {
    let primitive = value!(rt::PrimitiveType, primitive);
    let index_type = value!(rt::IndexType, index_type);
    let (Some(indices), Some(args)) = (buffer(indices), buffer(args)) else { return call(0, || Err("no index or indirect buffer".into())) };
    on(e, move |r| r.draw_indexed_primitives_indirect(primitive, rt::IndexBuffer { buffer: &indices, offset, index_type }, &args, args_offset))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_draw_mesh_threadgroups(e: *mut Encoder, groups: *const [u32; 3], object: *const [u32; 3], mesh: *const [u32; 3]) -> i32 {
    let (g, o, m) = (*groups, *object, *mesh);
    on(e, move |r| r.draw_mesh_threadgroups(g, o, m))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_draw_mesh_threads(e: *mut Encoder, grid: *const [u32; 3], object: *const [u32; 3], mesh: *const [u32; 3]) -> i32 {
    let (g, o, m) = (*grid, *object, *mesh);
    on(e, move |r| r.draw_mesh_threads(g, o, m))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_draw_mesh_indirect(e: *mut Encoder, args: *const Buffer, offset: u64, object: *const [u32; 3], mesh: *const [u32; 3]) -> i32 {
    let Some(args) = buffer(args) else { return call(0, || Err("no indirect buffer".into())) };
    let (o, m) = (*object, *mesh);
    on(e, move |r| r.draw_mesh_threadgroups_indirect(&args, offset, o, m))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_tess_factor_buffer(e: *mut Encoder, b: *const Buffer, offset: u64, instance_stride: u64) -> i32 {
    let b = buffer(b);
    on(e, move |r| r.set_tessellation_factor_buffer(b.as_ref(), offset, instance_stride))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_set_tess_factor_scale(e: *mut Encoder, scale: f32) -> i32 {
    on(e, move |r| {
        r.set_tessellation_factor_scale(scale);
        Ok(())
    })
}

/// indices: the control points' (draw_indexed_patches), null for draw_patches; patches: the patch index buffer, or null.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn rn_rt_render_draw_patches(
    e: *mut Encoder,
    control_points: u32,
    start: u32,
    count: u32,
    patches: *const Buffer,
    patches_offset: u64,
    indices: *const Buffer,
    indices_offset: u64,
    instances: u32,
    base_instance: u32,
) -> i32 {
    let (patches, indices) = (buffer(patches), buffer(indices));
    on(e, move |r| {
        let patches = patches.as_ref().map(|b| (b, patches_offset));
        match &indices {
            None => r.draw_patches(control_points, start, count, patches, instances, base_instance),
            Some(i) => {
                let indices = rt::PatchIndexBuffers { patches, control_points: (i, indices_offset) };
                r.draw_indexed_patches(control_points, start, count, indices, instances, base_instance)
            }
        }
    })
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn rn_rt_render_draw_patches_indirect(
    e: *mut Encoder,
    control_points: u32,
    patches: *const Buffer,
    patches_offset: u64,
    indices: *const Buffer,
    indices_offset: u64,
    args: *const Buffer,
    args_offset: u64,
) -> i32 {
    let (patches, indices) = (buffer(patches), buffer(indices));
    let Some(args) = buffer(args) else { return call(0, || Err("no indirect buffer".into())) };
    on(e, move |r| {
        let patches = patches.as_ref().map(|b| (b, patches_offset));
        match &indices {
            None => r.draw_patches_indirect(control_points, patches, &args, args_offset),
            Some(i) => {
                let indices = rt::PatchIndexBuffers { patches, control_points: (i, indices_offset) };
                r.draw_indexed_patches_indirect(control_points, indices, &args, args_offset)
            }
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_use_buffer(e: *mut Encoder, b: *const Buffer, bits: u32) -> i32 {
    let (Some(usage), Some(b)) = (usage(bits), buffer(b)) else { return 1 };
    on(e, move |r| r.use_resource(rt::Resource::Buffer(&b), usage))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_use_texture(e: *mut Encoder, t: *const Texture, bits: u32) -> i32 {
    let (Some(usage), Some(t)) = (usage(bits), texture(t)) else { return 1 };
    on(e, move |r| r.use_resource(rt::Resource::Texture(&t), usage))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_use_heap(e: *mut Encoder, h: *const Heap) -> i32 {
    let block = (*h).block();
    on(e, move |r| r.use_heap(block))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_update_fence(e: *mut Encoder, f: *const rt::Fence) -> i32 {
    let f = (*f).clone();
    on(e, move |r| r.update_fence(&f))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_wait_fence(e: *mut Encoder, f: *const rt::Fence) -> i32 {
    let f = (*f).clone();
    on(e, move |r| r.wait_for_fence(&f))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_render_barrier(e: *mut Encoder) -> i32 {
    on(e, |r| r.memory_barrier())
}

/// The positions of `count` samples, x and y each, into `out`; 0 where the runtime refuses the count.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_default_sample_positions(d: *mut Device, count: u32, out: *mut [f32; 2]) -> i32 {
    call(0, || {
        let positions = (*d).device.default_sample_positions(count).map_err(|e| e.to_string())?;
        for (i, p) in positions.iter().take(count as usize).enumerate() {
            *out.add(i) = [p.x, p.y];
        }
        Ok(1)
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_programmable_sample_positions(d: *const Device) -> i32 {
    i32::from((*d).device.programmable_sample_positions_supported())
}

impl Pipeline {
    pub(crate) fn state(&self) -> &rt::RenderPipelineState {
        self.state.as_ref().expect("a pipeline that was handed out has its state")
    }
}
