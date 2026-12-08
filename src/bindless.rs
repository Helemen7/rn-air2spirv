//! Bindless descriptor heap remapping, push-field reflection, and exact handle-table helpers
//! bridging `metal2vulkan` 0.2.0's set-1 heap and push placement to RedNaviMTL's canonical
//! set-2 bindless heap (`RN_VK_HEAP_SET = 2`).

use crate::{rn_air_binding, Decorations};
use m2v::bind::{handle_entry_flags, SamplerDescriptor, TextureFacts};
use m2v::metal::sampler::SamplerWord;
use m2v::metal::{
    CompareFunction, PixelFormat, SamplerAddressMode, SamplerBorderColor, SamplerMinMagFilter,
    SamplerMipFilter, SamplerReductionMode, TextureSwizzle, TextureSwizzleChannels, TextureType,
    TextureUsage,
};
use m2v::pipeline::{
    BindingSource, HandleClass, ImageAccess, ImageDim, ImageHandleClass, PipelineLayout,
    PushField, PushLoc, SampledType, StorageFormatClass,
};
use std::collections::BTreeMap;

/// Descriptor set index reserved by RedNaviMTL for the device-global bindless descriptor heap.
/// Set 0 = compute / vertex / mesh / tessellation, Set 1 = fragment, Set 2 = bindless heap,
/// Set 3 = fragment input attachments (`[[color(n)]]`).
pub const RN_VK_HEAP_SET: u32 = 2;

/// Extended `rn_air_binding.kind` codes matching `RedNaviMTL/rn_air.h`.
pub const RN_AIR_HANDLE_TABLE: u32 = 13;
pub const RN_AIR_SAMPLER_TABLE: u32 = 14;
pub const RN_AIR_ROOT_TABLE: u32 = 15;
pub const RN_AIR_FUNC_TABLE_DIR: u32 = 16;
pub const RN_AIR_EXEC_STATUS: u32 = 17;
pub const RN_AIR_TESS_FACTORS: u32 = 18;
pub const RN_AIR_IMAGEBLOCK: u32 = 19;
pub const RN_AIR_SHADOW_STENCIL: u32 = 20;
pub const RN_AIR_VISIBLE_FUNC_TABLE: u32 = 21;
pub const RN_AIR_INTERSECTION_FUNC_TABLE: u32 = 22;
pub const RN_AIR_ACCELERATION_STRUCTURE: u32 = 23;
pub const RN_AIR_TILE_ATTACHMENT: u32 = 24;
pub const RN_AIR_HEAP_MARKER: u32 = 25;
pub const RN_AIR_PUSH_FIELD: u32 = 26;

/// `RN_AIR_PUSH_FIELD` sub-kinds carried in `rn_air_binding.metal_index`.
pub const RN_PUSH_ROOT_TABLE_ADDR: u32 = 1;
pub const RN_PUSH_EXEC_STATUS_ADDR: u32 = 2;
pub const RN_PUSH_SLOT_BIND_OFFSET: u32 = 3;
pub const RN_PUSH_SLOT_GUEST_BASE: u32 = 4;
pub const RN_PUSH_STAGE_IN_REGION: u32 = 5;
pub const RN_PUSH_TEXTURE_LEVELS: u32 = 6;
pub const RN_PUSH_INSTANCE_COUNT: u32 = 7;
pub const RN_PUSH_TESS_FACTOR_OFFSET: u32 = 8;
pub const RN_PUSH_TESS_FACTOR_STRIDE: u32 = 9;
pub const RN_PUSH_TESS_FACTOR_SCALE: u32 = 10;
pub const RN_PUSH_VIEWPORT_COUNT: u32 = 11;
pub const RN_PUSH_RT_ARRAY_LENGTH: u32 = 12;
pub const RN_PUSH_BASE_VERTEX_INSTANCE: u32 = 13;
pub const RN_PUSH_VERTICES_PER_PRIM: u32 = 14;
pub const RN_PUSH_PATCH_INDEX_OFFSET: u32 = 15;
pub const RN_PUSH_PATCH_INDEX_BOUND: u32 = 16;
pub const RN_PUSH_CTRL_POINT_INDEX_OFFSET: u32 = 17;
pub const RN_PUSH_AMPLIFICATION_ID: u32 = 18;
pub const RN_PUSH_AMPLIFICATION_LAYER: u32 = 19;
pub const RN_PUSH_AMPLIFICATION_VIEWPORT: u32 = 20;
pub const RN_PUSH_STAGE_IN_STRIDE: u32 = 21;
pub const RN_PUSH_SHADOW_STENCIL_STATE: u32 = 22;
pub const RN_PUSH_SHADER_TESTS_STATE: u32 = 23;
pub const RN_PUSH_DISPATCH_REGION: u32 = 24;

/// Number of canonical bindings in RedNaviMTL's Set 2 bindless descriptor heap.
///
/// Layout (must match `RedNaviMTL/rn_vk.c` `RN_HEAP_BINDING_*` 1-for-1):
///   0..26  : Sampled images (9 shapes × 3 numeric types: Float, Uint, Sint)
///   27..32 : Depth-compare sampled images (2D, 2DArray, 2DMS, 2DMSArray, Cube, CubeArray)
///   33..59 : Formatless storage images (9 shapes × 3 numeric types: Float, Uint, Sint)
///   60..62 : Uniform texel buffers (Float, Uint, Sint)
///   63..65 : Storage texel buffers (Float, Uint, Sint)
///   66..69 : Samplers (compare ∈ {false, true} × integer ∈ {false, true})
///   70     : Function table storage buffers (`HandleClass::FunctionTable`)
pub const RN_HEAP_BINDING_COUNT: u32 = 71;

fn shape_index(dim: ImageDim, arrayed: bool, multisampled: bool) -> Option<u32> {
    match (dim, arrayed, multisampled) {
        (ImageDim::D1, false, false) => Some(0),
        (ImageDim::D1, true, false) => Some(1),
        (ImageDim::D2, false, false) => Some(2),
        (ImageDim::D2, true, false) => Some(3),
        (ImageDim::D2, false, true) => Some(4),
        (ImageDim::D2, true, true) => Some(5),
        (ImageDim::D3, false, false) => Some(6),
        (ImageDim::Cube, false, false) => Some(7),
        (ImageDim::Cube, true, false) => Some(8),
        _ => None,
    }
}

fn depth_shape_index(dim: ImageDim, arrayed: bool, multisampled: bool) -> Option<u32> {
    match (dim, arrayed, multisampled) {
        (ImageDim::D2, false, false) => Some(0),
        (ImageDim::D2, true, false) => Some(1),
        (ImageDim::D2, false, true) => Some(2),
        (ImageDim::D2, true, true) => Some(3),
        (ImageDim::Cube, false, false) => Some(4),
        (ImageDim::Cube, true, false) => Some(5),
        _ => None,
    }
}

fn numeric_index(ty: SampledType) -> Option<u32> {
    match ty {
        SampledType::Float => Some(0),
        SampledType::Uint => Some(1),
        SampledType::Sint => Some(2),
        _ => None,
    }
}

/// Maps a `metal2vulkan` heap `HandleClass` to its fixed canonical binding number in Set 2.
pub fn canonical_heap_binding(class: HandleClass) -> Option<u32> {
    match class {
        HandleClass::Image(ImageHandleClass {
            dim: ImageDim::Buffer,
            arrayed: false,
            multisampled: false,
            sampled_type,
            depth_compare: false,
            access,
            format,
            ..
        }) => {
            let ti = numeric_index(sampled_type)?;
            match (access, format) {
                (ImageAccess::Sampled, StorageFormatClass::NotStorage) => Some(60 + ti),
                (ImageAccess::Storage, StorageFormatClass::Unknown)
                | (ImageAccess::Storage, StorageFormatClass::Format(_)) => Some(63 + ti),
                _ => None,
            }
        }
        HandleClass::Image(img) => {
            if img.depth_compare {
                if img.access != ImageAccess::Sampled || img.sampled_type != SampledType::Float {
                    return None;
                }
                return Some(27 + depth_shape_index(img.dim, img.arrayed, img.multisampled)?);
            }
            let si = shape_index(img.dim, img.arrayed, img.multisampled)?;
            let ti = numeric_index(img.sampled_type)?;
            match img.access {
                ImageAccess::Sampled => Some(si * 3 + ti),
                ImageAccess::Storage => Some(33 + si * 3 + ti),
                _ => None,
            }
        }
        HandleClass::Sampler { compare, integer } => {
            Some(66 + (u32::from(compare) << 1) + u32::from(integer))
        }
        HandleClass::FunctionTable => Some(70),
        _ => None,
    }
}

const DECORATION_LOCATION: u32 = 30;
const DECORATION_BINDING: u32 = 33;
const DECORATION_DESCRIPTOR_SET: u32 = 34;
const DECORATION_BUILT_IN: u32 = 11;
const DECORATION_INPUT_ATTACHMENT_INDEX: u32 = 43;

/// Rewrites `DescriptorSet` and heap `Binding` decorations in `words`:
/// - Set 0 variables keep their bindings and move to `stage_set` (or Set 3 for input attachments).
/// - Set 1 (`HEAP_SET`) variables move to Set 2 (`RN_VK_HEAP_SET`) and their `Binding` literal is
///   rewritten to the canonical Set 2 binding for their `HandleClass`.
/// Returns `(decorations, uses_heap)`.
pub fn remap_sets_and_heap(
    words: &mut [u32],
    stage_set: u32,
    layout: &PipelineLayout,
) -> Result<(Decorations, bool), String> {
    let mut heap_binding_map: BTreeMap<u32, u32> = BTreeMap::new();
    for set in &layout.sets {
        if set.set != 1 {
            continue;
        }
        for b in &set.bindings {
            let BindingSource::Heap(class) = b.source else {
                return Err(format!(
                    "unexpected non-heap binding {} in descriptor set 1",
                    b.binding
                ));
            };
            let Some(canon) = canonical_heap_binding(class) else {
                return Err(format!(
                    "unsupported bindless heap class {class:?} at set 1 binding {}",
                    b.binding
                ));
            };
            heap_binding_map.insert(b.binding, canon);
        }
    }

    let mut d = Decorations {
        set_literal_at: BTreeMap::new(),
        input_attachments: Default::default(),
        locations: BTreeMap::new(),
        builtins: BTreeMap::new(),
        storage: BTreeMap::new(),
    };
    let mut binding_literal_at: BTreeMap<u32, (usize, u32)> = BTreeMap::new();

    let mut i = 5usize;
    while i < words.len() {
        let wc = (words[i] >> 16) as usize;
        if wc == 0 || i + wc > words.len() {
            break;
        }
        let opcode = words[i] & 0xffff;
        match opcode {
            71 if wc >= 3 => {
                let target = words[i + 1];
                match words[i + 2] {
                    DECORATION_DESCRIPTOR_SET if wc >= 4 => {
                        d.set_literal_at.insert(target, (i + 3, words[i + 3]));
                    }
                    DECORATION_BINDING if wc >= 4 => {
                        binding_literal_at.insert(target, (i + 3, words[i + 3]));
                    }
                    DECORATION_INPUT_ATTACHMENT_INDEX => {
                        d.input_attachments.insert(target);
                    }
                    DECORATION_LOCATION if wc >= 4 => {
                        d.locations.insert(target, words[i + 3]);
                    }
                    DECORATION_BUILT_IN if wc >= 4 => {
                        d.builtins.insert(target, words[i + 3]);
                    }
                    _ => {}
                }
            }
            59 if wc >= 4 => {
                d.storage.insert(words[i + 2], words[i + 3]);
            }
            _ => {}
        }
        i += wc;
    }

    let mut uses_heap = !heap_binding_map.is_empty();
    for (id, (set_at, original_set)) in &d.set_literal_at {
        if *original_set == 0 {
            words[*set_at] = if d.input_attachments.contains(id) {
                3
            } else {
                stage_set
            };
        } else if *original_set == 1 {
            uses_heap = true;
            words[*set_at] = RN_VK_HEAP_SET;
            if let Some(&(bind_at, orig_binding)) = binding_literal_at.get(id) {
                let Some(&canon) = heap_binding_map.get(&orig_binding) else {
                    return Err(format!(
                        "SPIR-V set 1 binding {orig_binding} has no heap class in pipeline layout"
                    ));
                };
                words[bind_at] = canon;
            }
        }
    }
    Ok((d, uses_heap))
}

/// Emits non-descriptor `RN_AIR_PUSH_FIELD` entries for push fields the runtime fills before draw
/// or dispatch. `DispatchRegion` at offset 0 is already implicit in compute's `dispatch_push_bytes`.
pub fn reflect_push_fields(
    function: &m2v::library::CompiledFunction,
    stage_is_kernel: bool,
    skip_texture_levels: bool,
    out: &mut Vec<rn_air_binding>,
) {
    for placed in &function.push_placement().fields {
        let PushLoc::Push { offset } = placed.loc else {
            continue;
        };
        let (sub_kind, aux) = match placed.field {
            PushField::DispatchRegion if stage_is_kernel && offset == 0 => continue,
            PushField::DispatchRegion => (RN_PUSH_DISPATCH_REGION, 0),
            PushField::TextureLevels(_) if skip_texture_levels => continue,
            PushField::RootTableAddress => (RN_PUSH_ROOT_TABLE_ADDR, 0),
            PushField::ExecutionStatusAddress => (RN_PUSH_EXEC_STATUS_ADDR, 0),
            PushField::SlotBindOffset(slot) => (RN_PUSH_SLOT_BIND_OFFSET, slot.index),
            PushField::SlotGuestBase(slot) => (RN_PUSH_SLOT_GUEST_BASE, slot.index),
            PushField::StageInRegion => (RN_PUSH_STAGE_IN_REGION, 0),
            PushField::TextureLevels(slot) => (RN_PUSH_TEXTURE_LEVELS, slot.index),
            PushField::InstanceCount(slot) => (RN_PUSH_INSTANCE_COUNT, slot.index),
            PushField::TessellationFactorOffset => (RN_PUSH_TESS_FACTOR_OFFSET, 0),
            PushField::TessellationFactorInstanceStride => (RN_PUSH_TESS_FACTOR_STRIDE, 0),
            PushField::TessellationFactorScale => (RN_PUSH_TESS_FACTOR_SCALE, 0),
            PushField::ViewportCount => (RN_PUSH_VIEWPORT_COUNT, 0),
            PushField::RenderTargetArrayLength => (RN_PUSH_RT_ARRAY_LENGTH, 0),
            PushField::BaseVertexInstance => (RN_PUSH_BASE_VERTEX_INSTANCE, 0),
            PushField::VerticesPerPrimitive => (RN_PUSH_VERTICES_PER_PRIM, 0),
            PushField::PatchIndexOffset => (RN_PUSH_PATCH_INDEX_OFFSET, 0),
            PushField::PatchIndexBound => (RN_PUSH_PATCH_INDEX_BOUND, 0),
            PushField::ControlPointIndexOffset => (RN_PUSH_CTRL_POINT_INDEX_OFFSET, 0),
            PushField::AmplificationId => (RN_PUSH_AMPLIFICATION_ID, 0),
            PushField::AmplificationLayerOffset => (RN_PUSH_AMPLIFICATION_LAYER, 0),
            PushField::AmplificationViewportOffset => (RN_PUSH_AMPLIFICATION_VIEWPORT, 0),
            PushField::StageInStride(slot) => (RN_PUSH_STAGE_IN_STRIDE, slot),
            PushField::ShadowStencilState => (RN_PUSH_SHADOW_STENCIL_STATE, 0),
            PushField::ShaderTestsState => (RN_PUSH_SHADER_TESTS_STATE, 0),
            _ => continue,
        };
        out.push(rn_air_binding {
            metal_index: sub_kind,
            binding: offset,
            writable: aux,
            kind: RN_AIR_PUSH_FIELD,
            dim: placed.size,
            ..Default::default()
        });
    }
}

fn swizzle_of(v: u8) -> TextureSwizzle {
    match v {
        0 => TextureSwizzle::Zero,
        1 => TextureSwizzle::One,
        2 => TextureSwizzle::Red,
        3 => TextureSwizzle::Green,
        4 => TextureSwizzle::Blue,
        5 => TextureSwizzle::Alpha,
        _ => TextureSwizzle::Red,
    }
}

/// Computes the exact `HandleTable` flags word `metal2vulkan`'s shader lookup expects for a
/// Metal texture of pixel format `mtl_pixel_format`, type `mtl_texture_type`, and packed swizzle
/// `r | (g << 8) | (b << 16) | (a << 24)` (`MTLTextureSwizzle` enum values; 0 = identity default).
#[no_mangle]
pub extern "C" fn rn_air_texture_handle_flags_v1(
    mtl_pixel_format: u32,
    mtl_texture_type: u32,
    swizzle_packed: u32,
) -> u32 {
    let Ok(pf) = PixelFormat::try_from(mtl_pixel_format) else {
        return 0;
    };
    let tt = TextureType::try_from(mtl_texture_type).unwrap_or(TextureType::Type2D);
    let swizzle = if swizzle_packed == 0 {
        TextureSwizzleChannels::DEFAULT
    } else {
        TextureSwizzleChannels {
            red: swizzle_of((swizzle_packed & 0xff) as u8),
            green: swizzle_of(((swizzle_packed >> 8) & 0xff) as u8),
            blue: swizzle_of(((swizzle_packed >> 16) & 0xff) as u8),
            alpha: swizzle_of(((swizzle_packed >> 24) & 0xff) as u8),
        }
    };
    let mut facts = TextureFacts::new(tt, pf);
    facts.usage = TextureUsage::SHADER_READ | TextureUsage::SHADER_WRITE;
    facts.swizzle = swizzle;
    handle_entry_flags(&facts)
}

/// Computes the exact `SamplerTable` flags word (`SamplerWord`) `metal2vulkan`'s shader lookup
/// expects for an argument-buffer `MTLSamplerState`.
#[no_mangle]
pub extern "C" fn rn_air_sampler_word_v1(
    min_filter: u32,
    mag_filter: u32,
    mip_filter: u32,
    addr_s: u32,
    addr_t: u32,
    addr_r: u32,
    pixel_coords: u32,
    border: u32,
    lod_min: f32,
    lod_max: f32,
    compare_op: u32,
    max_anisotropy: u32,
    reduction: u32,
) -> u32 {
    let mut desc = SamplerDescriptor::default();
    desc.min_filter = if min_filter != 0 {
        SamplerMinMagFilter::Linear
    } else {
        SamplerMinMagFilter::Nearest
    };
    desc.mag_filter = if mag_filter != 0 {
        SamplerMinMagFilter::Linear
    } else {
        SamplerMinMagFilter::Nearest
    };
    desc.mip_filter = match mip_filter {
        1 => SamplerMipFilter::Nearest,
        2 => SamplerMipFilter::Linear,
        _ => SamplerMipFilter::NotMipmapped,
    };
    let addr = |a: u32| match a {
        0 => SamplerAddressMode::ClampToZero,
        1 => SamplerAddressMode::ClampToEdge,
        2 => SamplerAddressMode::Repeat,
        3 => SamplerAddressMode::MirrorRepeat,
        4 => SamplerAddressMode::ClampToBorderColor,
        5 => SamplerAddressMode::MirrorClampToEdge,
        _ => SamplerAddressMode::ClampToEdge,
    };
    desc.s_address_mode = addr(addr_s);
    desc.t_address_mode = addr(addr_t);
    desc.r_address_mode = addr(addr_r);
    desc.normalized_coordinates = pixel_coords == 0;
    desc.border_color = match border {
        1 => SamplerBorderColor::OpaqueBlack,
        2 => SamplerBorderColor::OpaqueWhite,
        _ => SamplerBorderColor::TransparentBlack,
    };
    desc.lod_min_clamp = lod_min;
    desc.lod_max_clamp = lod_max;
    desc.compare_function = match compare_op {
        1 => CompareFunction::Less,
        2 => CompareFunction::Equal,
        3 => CompareFunction::LessEqual,
        4 => CompareFunction::Greater,
        5 => CompareFunction::NotEqual,
        6 => CompareFunction::GreaterEqual,
        7 => CompareFunction::Always,
        _ => CompareFunction::Never,
    };
    desc.max_anisotropy = max_anisotropy.clamp(1, 16);
    desc.reduction_mode = match reduction {
        1 => SamplerReductionMode::Minimum,
        2 => SamplerReductionMode::Maximum,
        _ => SamplerReductionMode::WeightedAverage,
    };
    SamplerWord::of(&desc).0
}
