//! Full pipeline compilation entry points backed by `metal2vulkan::Device`:
//! - `rn_air_translate_tessellation_pipeline_v1` (post-tessellation vertex + synthesized VS/TCS + optional FS)
//! - `rn_air_translate_mesh_pipeline_v1` (optional object + mesh + optional fragment)
//! - `rn_air_translate_tile_pipeline_v1` (tile render pipeline lowered to compute)

use crate::{
    bindless, check_layout_supported, device, enum_of, fill_info, function_constants,
    linked_definition, parse_dynamic_libraries, parse_render_state, reflect_binding, set_error,
    rn_air_binding, rn_air_const, rn_air_dynamic_library, rn_air_kernel_info,
    rn_air_linked_function, rn_air_render_state, Reflection, TranslationPermit, RN_AIR_FRAGMENT,
    RN_AIR_KERNEL, RN_AIR_VERTEX,
};
use m2v::library::{DynamicLibrary, Library};
use m2v::metal;
use m2v::pipeline::{
    DynamicLibraries, FunctionDescriptor, LinkedFunction, LinkedFunctions, MeshPipelineDescriptor,
    RenderPipelineDescriptor, SlotInterface, SlotRef, SpecKey, Stage, StageSource,
    TessellationDescriptor, TileRenderPipelineDescriptor, VertexAttributeDescriptor,
    VertexBufferLayoutDescriptor, VertexDescriptor,
};
use m2v::{vk, Budget};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void, CStr};

/// Stage tag stored in `rn_air_binding.metal_index >> 16` for unified multi-stage Set 0 layouts.
pub const RN_AIR_STAGE_SHIFT: u32 = 16;

fn stage_tag(stage: Stage) -> u32 {
    match stage {
        Stage::Vertex | Stage::Kernel => 0,
        Stage::Fragment => 1,
        Stage::Object => 2,
        Stage::Mesh => 3,
        _ => 0,
    }
}

#[repr(C)]
pub struct rn_air_stage_input {
    pub bitcode: *const c_void,
    pub bytes: usize,
    pub entry: *const c_char,
    pub consts: *const rn_air_const,
    pub nconsts: u32,
    pub links: *const rn_air_linked_function,
    pub nlinks: u32,
    pub libraries: *const rn_air_dynamic_library,
    pub nlibraries: u32,
}

#[repr(C)]
pub struct rn_air_vattr_desc {
    pub index: u32,
    pub format: u32,       // MTLVertexFormat
    pub offset: u32,
    pub buffer_index: u32,
}

#[repr(C)]
pub struct rn_air_vlayout_desc {
    pub buffer_index: u32,
    pub stride: u32,       // UINT32_MAX = MTLBufferLayoutStrideDynamic
    pub step_function: u32,// MTLVertexStepFunction
    pub step_rate: u32,
}

#[repr(C)]
pub struct rn_air_tess_desc {
    pub max_tessellation_factor: u32,
    pub partition_mode: u32,             // MTLTessellationPartitionMode
    pub factor_format: u32,              // MTLTessellationFactorFormat
    pub factor_step_function: u32,       // MTLTessellationFactorStepFunction
    pub output_winding_order: u32,       // MTLWinding
    pub control_point_index_type: u32,   // MTLTessellationControlPointIndexType
    pub factor_scale_enabled: u32,
    pub nvattr: u32,
    pub vattrs: *const rn_air_vattr_desc,
    pub nvlayout: u32,
    pub vlayouts: *const rn_air_vlayout_desc,
}

#[repr(C)]
pub struct rn_air_tess_result {
    pub vs_spirv: *mut u32,
    pub vs_bytes: usize,
    pub tcs_spirv: *mut u32,
    pub tcs_bytes: usize,
    pub tes_spirv: *mut u32,
    pub tes_bytes: usize,
    pub fs_spirv: *mut u32,
    pub fs_bytes: usize,
    pub patch_control_points: u32,
    pub tess_push_offset: u32,
    pub uses_heap: u32,
    pub push_bytes: u32,
    pub info: rn_air_kernel_info,
}

#[repr(C)]
pub struct rn_air_mesh_desc {
    pub payload_memory_length: u32,
    pub max_object_threads: u32,
    pub max_mesh_threads: u32,
    pub max_mesh_grid: u32,
    pub object_multiple_of_width: u32,
    pub mesh_multiple_of_width: u32,
    pub req_object_threads: [u32; 3],
    pub req_mesh_threads: [u32; 3],
}

#[repr(C)]
pub struct rn_air_mesh_result {
    pub ts_spirv: *mut u32,
    pub ts_bytes: usize,
    pub ms_spirv: *mut u32,
    pub ms_bytes: usize,
    pub fs_spirv: *mut u32,
    pub fs_bytes: usize,
    pub object_thread_execution_width: u32,
    pub mesh_thread_execution_width: u32,
    pub max_total_threads_per_object_threadgroup: u32,
    pub max_total_threads_per_mesh_threadgroup: u32,
    pub max_total_threadgroups_per_mesh_grid: u32,
    pub object_local_spec_ids: [u32; 4], // x, y, z, flat (UINT32_MAX if absent)
    pub mesh_local_spec_ids: [u32; 4],
    pub uses_heap: u32,
    pub push_bytes: u32,
    pub info: rn_air_kernel_info,
}

#[repr(C)]
pub struct rn_air_tile_desc {
    pub color_formats: [u32; 8], // MTLPixelFormat
    pub raster_sample_count: u32,
    pub threadgroup_size_matches_tile_size: u32,
    pub max_total_threads_per_threadgroup: u32,
    pub max_call_stack_depth: u32,
}

#[repr(C)]
pub struct rn_air_tile_result {
    pub spirv: *mut u32,
    pub spirv_bytes: usize,
    pub max_total_threads_per_threadgroup: u32,
    pub thread_execution_width: u32,
    pub local_spec_ids: [u32; 4],        // x, y, z, flat (UINT32_MAX if absent)
    pub render_area_spec_ids: [u32; 2],  // width, height (UINT32_MAX if absent)
    pub imageblock_spec_ids: [u32; 2],   // width, height (UINT32_MAX if absent)
    pub uses_heap: u32,
    pub info: rn_air_kernel_info,
}

unsafe fn build_stage_source(inp: &rn_air_stage_input) -> Result<StageSource, String> {
    if inp.bitcode.is_null() || inp.bytes == 0 || inp.entry.is_null() {
        return Err("missing stage bitcode or entry name".into());
    }
    let code = std::slice::from_raw_parts(inp.bitcode.cast::<u8>(), inp.bytes);
    let entry = CStr::from_ptr(inp.entry)
        .to_str()
        .map_err(|_| "stage entry name is not UTF-8")?;
    let lib = Library::from_air(code).map_err(|e| format!("stage {entry}: {e}"))?;
    let func = lib.function(entry).map_err(|e| format!("stage {entry}: {e}"))?;
    let consts = function_constants(code, inp.consts, inp.nconsts)?;
    let mut fd = FunctionDescriptor::new(func);
    fd.specialized = inp.nconsts != 0;
    fd.constants = consts;
    if inp.nlinks > 0 {
        if inp.links.is_null() {
            return Err("invalid stage linked functions".into());
        }
        let slice = std::slice::from_raw_parts(inp.links, inp.nlinks as usize);
        let mut lf = LinkedFunctions::new();
        for raw in slice {
            let def = linked_definition(raw)?;
            let llib = Library::from_air(def.code).map_err(|e| format!("linked {}: {e}", def.name))?;
            let lfunc = llib.function(def.name).map_err(|e| format!("linked {}: {e}", def.name))?;
            let mut item = LinkedFunction::new(lfunc);
            item.constants = def.constants;
            item.specialized = def.specialized;
            if let Some(alias) = def.alias {
                item.specialized_name = Some(alias.to_string());
            }
            if def.is_private {
                lf.private_functions.push(item);
            } else if def.is_binary {
                lf.binary_functions.push(item);
            } else {
                lf.functions.push(item);
            }
        }
        fd.linked = lf;
    }
    if inp.nlibraries > 0 {
        let libs: Vec<DynamicLibrary> = parse_dynamic_libraries(inp.libraries, inp.nlibraries)?;
        let mut dl = DynamicLibraries::new();
        dl.preloaded = libs;
        fd.libraries = dl;
    }
    Ok(StageSource::Function(fd))
}

fn export_spirv(words: Vec<u32>, out_ptr: *mut *mut u32, out_bytes: *mut usize) {
    let boxed = words.into_boxed_slice();
    let len = boxed.len() * 4;
    unsafe {
        *out_ptr = Box::into_raw(boxed) as *mut u32;
        *out_bytes = len;
    }
}

fn reflect_unified_pipeline(
    layout: &m2v::pipeline::PipelineLayout,
    slots: &BTreeMap<SlotRef, SlotInterface>,
    push_placements: &[(&m2v::pipeline::PushPlacement, Stage)],
    uses_heap: bool,
    tag_stages: bool,
) -> Result<(Reflection, u32), String> {
    let mut bindings = Vec::new();
    for set in &layout.sets {
        if set.set != 0 {
            continue;
        }
        for binding in &set.bindings {
            let start = bindings.len();
            reflect_binding(binding, slots, &mut bindings);
            if tag_stages && bindings.len() > start {
                use m2v::pipeline::BindingSource as B;
                let st = match binding.source {
                    B::Buffer(s) | B::Texture(s) | B::Sampler(s) => Some(s.stage),
                    B::SeparateTexture { texture, .. } => Some(texture.stage),
                    B::SeparateSampler { stage, .. } | B::HeapSampler { stage, .. } => {
                        Some(stage)
                    }
                    B::AccelerationStructure { slot, .. } => Some(slot.stage),
                    _ => None,
                };
                if let Some(st) = st {
                    let tag = stage_tag(st);
                    if tag != 0 {
                        for b in &mut bindings[start..] {
                            b.metal_index |= tag << RN_AIR_STAGE_SHIFT;
                        }
                    }
                }
            }
        }
    }
    if uses_heap {
        bindings.push(rn_air_binding {
            kind: bindless::RN_AIR_HEAP_MARKER,
            ..Default::default()
        });
    }
    let push_bytes = layout
        .push_constants
        .iter()
        .map(|r| r.offset.saturating_add(r.size))
        .max()
        .unwrap_or(0);
    for (placement, stage) in push_placements {
        for placed in &placement.fields {
            if let Some(mut pf) = reflect_single_push_field(placed) {
                if tag_stages && (pf.metal_index == bindless::RN_PUSH_SLOT_BIND_OFFSET
                    || pf.metal_index == bindless::RN_PUSH_SLOT_GUEST_BASE
                    || pf.metal_index == bindless::RN_PUSH_TEXTURE_LEVELS)
                {
                    pf.writable |= stage_tag(*stage) << RN_AIR_STAGE_SHIFT;
                }
                if !bindings.iter().any(|b| {
                    b.kind == bindless::RN_AIR_PUSH_FIELD
                        && b.binding == pf.binding
                        && b.metal_index == pf.metal_index
                }) {
                    bindings.push(pf);
                }
            }
        }
    }
    let refl = Reflection {
        bindings,
        local_size: [1, 1, 1],
        push_bytes,
        set: 0,
        render_targets: Vec::new(),
        uses_vertex_index: false,
        uses_instance_index: false,
        required_subgroup_size: 0,
        requires_full_subgroups: false,
        kernel_facts: None,
    };
    refl.check_binding_count("unified_pipeline")?;
    Ok((refl, push_bytes))
}

fn reflect_single_push_field(placed: &m2v::pipeline::PlacedField) -> Option<rn_air_binding> {
    use m2v::pipeline::{PushField as P, PushLoc};
    let PushLoc::Push { offset } = placed.loc else {
        return None;
    };
    let (kind, aux) = match placed.field {
        P::DispatchRegion => return None,
        P::RootTableAddress => (bindless::RN_PUSH_ROOT_TABLE_ADDR, 0),
        P::ExecutionStatusAddress => (bindless::RN_PUSH_EXEC_STATUS_ADDR, 0),
        P::SlotBindOffset(slot) => (bindless::RN_PUSH_SLOT_BIND_OFFSET, slot.index),
        P::SlotGuestBase(slot) => (bindless::RN_PUSH_SLOT_GUEST_BASE, slot.index),
        P::StageInRegion => (bindless::RN_PUSH_STAGE_IN_REGION, 0),
        P::TextureLevels(slot) => (bindless::RN_PUSH_TEXTURE_LEVELS, slot.index),
        P::InstanceCount(_) => (bindless::RN_PUSH_INSTANCE_COUNT, 0),
        P::TessellationFactorOffset => (bindless::RN_PUSH_TESS_FACTOR_OFFSET, 0),
        P::TessellationFactorInstanceStride => (bindless::RN_PUSH_TESS_FACTOR_STRIDE, 0),
        P::TessellationFactorScale => (bindless::RN_PUSH_TESS_FACTOR_SCALE, 0),
        P::ViewportCount => (bindless::RN_PUSH_VIEWPORT_COUNT, 0),
        P::RenderTargetArrayLength => (bindless::RN_PUSH_RT_ARRAY_LENGTH, 0),
        P::BaseVertexInstance => (bindless::RN_PUSH_BASE_VERTEX_INSTANCE, 0),
        P::VerticesPerPrimitive => (bindless::RN_PUSH_VERTICES_PER_PRIM, 0),
        P::PatchIndexOffset => (bindless::RN_PUSH_PATCH_INDEX_OFFSET, 0),
        P::PatchIndexBound => (bindless::RN_PUSH_PATCH_INDEX_BOUND, 0),
        P::ControlPointIndexOffset => (bindless::RN_PUSH_CTRL_POINT_INDEX_OFFSET, 0),
        P::AmplificationId => (bindless::RN_PUSH_AMPLIFICATION_ID, 0),
        P::AmplificationLayerOffset => (bindless::RN_PUSH_AMPLIFICATION_LAYER, 0),
        P::AmplificationViewportOffset => (bindless::RN_PUSH_AMPLIFICATION_VIEWPORT, 0),
        P::StageInStride(index) => (bindless::RN_PUSH_STAGE_IN_STRIDE, index),
        P::ShadowStencilState => (bindless::RN_PUSH_SHADOW_STENCIL_STATE, 0),
        P::ShaderTestsState => (bindless::RN_PUSH_SHADER_TESTS_STATE, 0),
        _ => return None,
    };
    Some(rn_air_binding {
        metal_index: kind,
        binding: offset,
        writable: aux,
        kind: bindless::RN_AIR_PUSH_FIELD,
        dim: placed.size,
        ..Default::default()
    })
}

fn extract_local_spec_ids(spec: &m2v::pipeline::SpecializationLayout) -> [u32; 4] {
    let mut ids = [u32::MAX; 4];
    for c in &spec.constants {
        match c.key {
            SpecKey::LocalSize(m2v::pipeline::Axis::X) => ids[0] = c.id,
            SpecKey::LocalSize(m2v::pipeline::Axis::Y) => ids[1] = c.id,
            SpecKey::LocalSize(m2v::pipeline::Axis::Z) => ids[2] = c.id,
            SpecKey::FlatLocalSize => ids[3] = c.id,
            _ => {}
        }
    }
    ids
}

#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_tessellation_pipeline_v1(
    vs: *const rn_air_stage_input,
    fs: *const rn_air_stage_input,
    rs: *const rn_air_render_state,
    tess: *const rn_air_tess_desc,
    out: *mut rn_air_tess_result,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if !out.is_null() {
        std::ptr::write_bytes(out, 0, 1);
    }
    if vs.is_null() || tess.is_null() || out.is_null() {
        set_error(err, errlen, "invalid tessellation pipeline argument");
        return 1;
    }
    let Some(dev) = device() else {
        set_error(err, errlen, "no Vulkan device description");
        return 1;
    };
    let _permit = TranslationPermit::acquire();
    let res = (|| -> Result<(), String> {
        let v_src = build_stage_source(&*vs)?;
        let f_src = if !fs.is_null() && !(*fs).bitcode.is_null() && (*fs).bytes > 0 {
            Some(build_stage_source(&*fs)?)
        } else {
            None
        };
        let mut rpd = RenderPipelineDescriptor::new(v_src);
        rpd.fragment = f_src;
        if !rs.is_null() {
            let (atts, rounding, _ds, sample_count, raster_en, a2c, call_depth) = parse_render_state(rs)?;
            rpd.color_attachments = atts;
            rpd.texture_write_rounding_mode = rounding;
            rpd.raster_sample_count = sample_count;
            rpd.rasterization_enabled = raster_en;
            rpd.alpha_to_coverage = a2c;
            rpd.max_fragment_call_stack_depth = call_depth;
        }
        let td = &*tess;
        let mut tdesc = TessellationDescriptor::default();
        if td.max_tessellation_factor > 0 {
            tdesc.max_tessellation_factor = td.max_tessellation_factor;
        }
        tdesc.partition_mode = enum_of::<metal::TessellationPartitionMode>(td.partition_mode, "tessellation partition mode", 0)?;
        tdesc.factor_format = enum_of::<metal::TessellationFactorFormat>(td.factor_format, "tessellation factor format", 0)?;
        tdesc.factor_step_function = enum_of::<metal::TessellationFactorStepFunction>(td.factor_step_function, "tessellation factor step", 0)?;
        tdesc.output_winding_order = enum_of::<metal::Winding>(td.output_winding_order, "tessellation winding", 0)?;
        tdesc.control_point_index_type = enum_of::<metal::TessellationControlPointIndexType>(td.control_point_index_type, "tessellation control point index type", 0)?;
        tdesc.factor_scale_enabled = td.factor_scale_enabled != 0;
        rpd.tessellation = Some(tdesc);
        if td.nvattr > 0 || td.nvlayout > 0 {
            let mut vd = VertexDescriptor::new();
            if td.nvattr > 0 && !td.vattrs.is_null() {
                for a in std::slice::from_raw_parts(td.vattrs, td.nvattr as usize) {
                    let fmt = enum_of::<metal::VertexFormat>(a.format, "vertex format", a.index as usize)?;
                    vd.attributes.insert(a.index, VertexAttributeDescriptor::new(fmt, a.offset, a.buffer_index));
                }
            }
            if td.nvlayout > 0 && !td.vlayouts.is_null() {
                for l in std::slice::from_raw_parts(td.vlayouts, td.nvlayout as usize) {
                    let stride = if l.stride == u32::MAX { None } else { Some(l.stride) };
                    let mut ld = VertexBufferLayoutDescriptor::new(stride);
                    ld.step_function = enum_of::<metal::VertexStepFunction>(l.step_function, "vertex step function", l.buffer_index as usize)?;
                    ld.step_rate = l.step_rate;
                    vd.layouts.insert(l.buffer_index, ld);
                }
            }
            rpd.vertex_descriptor = Some(vd);
        }
        let pipe = dev
            .compile_render_pipeline(&rpd, &Budget::standard())
            .map_err(|e| format!("tessellation pipeline: {e}"))?;
        check_layout_supported(&pipe.layout, RN_AIR_VERTEX, false)?;
        let Some(tstate) = pipe.graphics.tessellation else {
            return Err("vertex function is not a post-tessellation patch function".into());
        };
        let mut uses_heap = false;
        let mut vs_words = None;
        let mut tcs_words = None;
        let mut tes_words = None;
        let mut fs_words = None;
        for st in &pipe.stages {
            let mut words = st.spirv.to_vec();
            let (_dec, heap) = bindless::remap_sets_and_heap(&mut words, 0, &pipe.layout)?;
            uses_heap |= heap;
            match st.stage {
                vk::ShaderStage::VERTEX => vs_words = Some(words),
                vk::ShaderStage::TESSELLATION_CONTROL => tcs_words = Some(words),
                vk::ShaderStage::TESSELLATION_EVALUATION => tes_words = Some(words),
                vk::ShaderStage::FRAGMENT => fs_words = Some(words),
                _ => {}
            }
        }
        let (Some(vw), Some(tcw), Some(tew)) = (vs_words, tcs_words, tes_words) else {
            return Err("tessellation pipeline did not produce vertex + control + evaluation stages".into());
        };
        let push_list: Vec<_> = pipe.interface.push.iter().map(|p| (p, p.stage)).collect();
        let (refl, push_bytes) =
            reflect_unified_pipeline(&pipe.layout, &pipe.interface.slots, &push_list, uses_heap, true)?;
        fill_info(&mut (*out).info, &refl);
        (*out).patch_control_points = tstate.patch_control_points;
        (*out).tess_push_offset = tstate.push_offset;
        (*out).uses_heap = u32::from(uses_heap);
        (*out).push_bytes = push_bytes;
        export_spirv(vw, &mut (*out).vs_spirv, &mut (*out).vs_bytes);
        export_spirv(tcw, &mut (*out).tcs_spirv, &mut (*out).tcs_bytes);
        export_spirv(tew, &mut (*out).tes_spirv, &mut (*out).tes_bytes);
        if let Some(fw) = fs_words {
            export_spirv(fw, &mut (*out).fs_spirv, &mut (*out).fs_bytes);
        }
        Ok(())
    })();
    match res {
        Ok(()) => 0,
        Err(reason) => {
            set_error(err, errlen, &reason);
            1
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_mesh_pipeline_v1(
    os: *const rn_air_stage_input,
    ms: *const rn_air_stage_input,
    fs: *const rn_air_stage_input,
    rs: *const rn_air_render_state,
    mesh_desc: *const rn_air_mesh_desc,
    out: *mut rn_air_mesh_result,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if !out.is_null() {
        std::ptr::write_bytes(out, 0, 1);
        (*out).object_local_spec_ids = [u32::MAX; 4];
        (*out).mesh_local_spec_ids = [u32::MAX; 4];
    }
    if ms.is_null() || out.is_null() {
        set_error(err, errlen, "invalid mesh pipeline argument");
        return 1;
    }
    let Some(dev) = device() else {
        set_error(err, errlen, "no Vulkan device description");
        return 1;
    };
    let _permit = TranslationPermit::acquire();
    let res = (|| -> Result<(), String> {
        let m_src = build_stage_source(&*ms)?;
        let mut mpd = MeshPipelineDescriptor::new(m_src);
        if !os.is_null() && !(*os).bitcode.is_null() && (*os).bytes > 0 {
            mpd.object = Some(build_stage_source(&*os)?);
        }
        if !fs.is_null() && !(*fs).bitcode.is_null() && (*fs).bytes > 0 {
            mpd.fragment = Some(build_stage_source(&*fs)?);
        }
        if !rs.is_null() {
            let (atts, rounding, _ds, sample_count, raster_en, a2c, _call_depth) = parse_render_state(rs)?;
            mpd.color_attachments = atts;
            mpd.texture_write_rounding_mode = rounding;
            mpd.raster_sample_count = sample_count;
            mpd.rasterization_enabled = raster_en;
            mpd.alpha_to_coverage = a2c;
        }
        if !mesh_desc.is_null() {
            let md = &*mesh_desc;
            if md.payload_memory_length > 0 {
                mpd.payload_memory_length = Some(md.payload_memory_length);
            }
            if md.max_object_threads > 0 {
                mpd.max_total_threads_per_object_threadgroup = Some(md.max_object_threads);
            }
            if md.max_mesh_threads > 0 {
                mpd.max_total_threads_per_mesh_threadgroup = Some(md.max_mesh_threads);
            }
            if md.max_mesh_grid > 0 {
                mpd.max_total_threadgroups_per_mesh_grid = Some(md.max_mesh_grid);
            }
            mpd.object_threadgroup_size_is_multiple_of_thread_execution_width = md.object_multiple_of_width != 0;
            mpd.mesh_threadgroup_size_is_multiple_of_thread_execution_width = md.mesh_multiple_of_width != 0;
            if md.req_object_threads[0] > 0 && md.req_object_threads[1] > 0 && md.req_object_threads[2] > 0 {
                mpd.required_threads_per_object_threadgroup = Some(md.req_object_threads);
            }
            if md.req_mesh_threads[0] > 0 && md.req_mesh_threads[1] > 0 && md.req_mesh_threads[2] > 0 {
                mpd.required_threads_per_mesh_threadgroup = Some(md.req_mesh_threads);
            }
        }
        let pipe = dev
            .compile_mesh_pipeline(&mpd, &Budget::standard())
            .map_err(|e| format!("mesh pipeline: {e}"))?;
        check_layout_supported(&pipe.layout, RN_AIR_FRAGMENT, false)?;
        let mut uses_heap = false;
        let mut ts_words = None;
        let mut ms_words = None;
        let mut fs_words = None;
        let mut obj_specs = [u32::MAX; 4];
        let mut mesh_specs = [u32::MAX; 4];
        for st in &pipe.stages {
            let mut words = st.spirv.to_vec();
            let (_dec, heap) = bindless::remap_sets_and_heap(&mut words, 0, &pipe.layout)?;
            uses_heap |= heap;
            match st.stage {
                vk::ShaderStage::TASK_EXT => {
                    obj_specs = extract_local_spec_ids(&st.specialization);
                    ts_words = Some(words);
                }
                vk::ShaderStage::MESH_EXT => {
                    mesh_specs = extract_local_spec_ids(&st.specialization);
                    ms_words = Some(words);
                }
                vk::ShaderStage::FRAGMENT => fs_words = Some(words),
                _ => {}
            }
        }
        let Some(mw) = ms_words else {
            return Err("mesh pipeline requires native VK_EXT_mesh_shader (no MESH_EXT stage emitted)".into());
        };
        let push_list: Vec<_> = pipe.interface.push.iter().map(|p| (p, p.stage)).collect();
        let (refl, push_bytes) =
            reflect_unified_pipeline(&pipe.layout, &pipe.interface.slots, &push_list, uses_heap, true)?;
        fill_info(&mut (*out).info, &refl);
        if let Some(mi) = pipe.mesh_info {
            (*out).object_thread_execution_width = mi.object_thread_execution_width;
            (*out).mesh_thread_execution_width = mi.mesh_thread_execution_width;
            (*out).max_total_threads_per_object_threadgroup = mi.max_total_threads_per_object_threadgroup;
            (*out).max_total_threads_per_mesh_threadgroup = mi.max_total_threads_per_mesh_threadgroup;
            (*out).max_total_threadgroups_per_mesh_grid = mi.max_total_threadgroups_per_mesh_grid;
        }
        (*out).object_local_spec_ids = obj_specs;
        (*out).mesh_local_spec_ids = mesh_specs;
        (*out).uses_heap = u32::from(uses_heap);
        (*out).push_bytes = push_bytes;
        if let Some(tw) = ts_words {
            export_spirv(tw, &mut (*out).ts_spirv, &mut (*out).ts_bytes);
        }
        export_spirv(mw, &mut (*out).ms_spirv, &mut (*out).ms_bytes);
        if let Some(fw) = fs_words {
            export_spirv(fw, &mut (*out).fs_spirv, &mut (*out).fs_bytes);
        }
        Ok(())
    })();
    match res {
        Ok(()) => 0,
        Err(reason) => {
            set_error(err, errlen, &reason);
            1
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_tile_pipeline_v1(
    tile: *const rn_air_stage_input,
    desc: *const rn_air_tile_desc,
    out: *mut rn_air_tile_result,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if !out.is_null() {
        std::ptr::write_bytes(out, 0, 1);
        (*out).local_spec_ids = [u32::MAX; 4];
        (*out).render_area_spec_ids = [u32::MAX; 2];
        (*out).imageblock_spec_ids = [u32::MAX; 2];
    }
    if tile.is_null() || desc.is_null() || out.is_null() {
        set_error(err, errlen, "invalid tile pipeline argument");
        return 1;
    }
    let Some(dev) = device() else {
        set_error(err, errlen, "no Vulkan device description");
        return 1;
    };
    let _permit = TranslationPermit::acquire();
    let res = (|| -> Result<(), String> {
        let t_src = build_stage_source(&*tile)?;
        let mut tpd = TileRenderPipelineDescriptor::new(t_src);
        let d = &*desc;
        for i in 0..8 {
            let pf = metal::PixelFormat::try_from(d.color_formats[i])
                .map_err(|e| format!("tile color attachment {i}: {e}"))?;
            if pf != metal::PixelFormat::Invalid {
                tpd.color_attachment_formats[i] = Some(pf);
            }
        }
        tpd.raster_sample_count = d.raster_sample_count.max(1);
        tpd.threadgroup_size_matches_tile_size = d.threadgroup_size_matches_tile_size != 0;
        if d.max_total_threads_per_threadgroup > 0 {
            tpd.max_total_threads_per_threadgroup = Some(d.max_total_threads_per_threadgroup);
        }
        if d.max_call_stack_depth > 0 {
            tpd.max_call_stack_depth = d.max_call_stack_depth;
        }
        let pipe = dev
            .compile_tile_pipeline(&tpd, &Budget::standard())
            .map_err(|e| format!("tile pipeline: {e}"))?;
        check_layout_supported(&pipe.layout, RN_AIR_KERNEL, false)?;
        let mut words = pipe.stage.spirv.to_vec();
        let (_dec, uses_heap) = bindless::remap_sets_and_heap(&mut words, 0, &pipe.layout)?;
        let push_list: Vec<_> = pipe.interface.push.iter().map(|p| (p, p.stage)).collect();
        let (refl, _push_bytes) =
            reflect_unified_pipeline(&pipe.layout, &pipe.interface.slots, &push_list, uses_heap, false)?;
        fill_info(&mut (*out).info, &refl);
        (*out).max_total_threads_per_threadgroup = pipe.metal_info.max_total_threads_per_threadgroup;
        (*out).thread_execution_width = pipe.metal_info.thread_execution_width;
        (*out).local_spec_ids = extract_local_spec_ids(&pipe.stage.specialization);
        for c in &pipe.stage.specialization.constants {
            match c.key {
                SpecKey::RenderAreaWidth => (*out).render_area_spec_ids[0] = c.id,
                SpecKey::RenderAreaHeight => (*out).render_area_spec_ids[1] = c.id,
                SpecKey::ImageblockWidth => (*out).imageblock_spec_ids[0] = c.id,
                SpecKey::ImageblockHeight => (*out).imageblock_spec_ids[1] = c.id,
                _ => {}
            }
        }
        (*out).uses_heap = u32::from(uses_heap);
        export_spirv(words, &mut (*out).spirv, &mut (*out).spirv_bytes);
        Ok(())
    })();
    match res {
        Ok(()) => 0,
        Err(reason) => {
            set_error(err, errlen, &reason);
            1
        }
    }
}
