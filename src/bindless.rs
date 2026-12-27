//! Identity-domain set layout constants, push-field reflection, and resource-ID word helpers
//! matching `metal2vulkan` (`eee796c78`) natively — zero SPIR-V descriptor-set rewriting.
//!
//! Layout:
//! - Set 0: per-pipeline descriptors (`Buffer`, `AccelerationStructure`)
//! - Set 1: device-global identity-domain heap (7 fixed `UPDATE_AFTER_BIND` arrays):
//!     0: `SAMPLED_IMAGE` (`RN_IDENTITY_TEXTURES`)
//!     1: `STORAGE_IMAGE` (`RN_IDENTITY_TEXTURES`)
//!     2: `SAMPLER` plain (`RN_IDENTITY_SAMPLERS`)
//!     3: `SAMPLER` depth-compare (`RN_IDENTITY_SAMPLERS`)
//!     4: `SAMPLER` integer (`RN_IDENTITY_SAMPLERS`)
//!     5: `UNIFORM_TEXEL_BUFFER` (`RN_IDENTITY_TEXTURES`)
//!     6: `STORAGE_TEXEL_BUFFER` (`RN_IDENTITY_TEXTURES`)
//! - Set 2: optional second-plane `SAMPLED_IMAGE` array (`RN_IDENTITY_TEXTURES`, binding 0)
//! - Set 3: optional fragment `INPUT_ATTACHMENT`s (binding `c`, input attachment index `c`)

use crate::{rn_air_binding, RN_AIR_SAMPLER_EXT};
use m2v::bind::SamplerDescriptor;
use m2v::metal::resource_word::TextureWord;
use m2v::metal::sampler::SamplerWord;
use m2v::metal::format::{YCbCrMatrix, YCbCrRange};
use m2v::metal::{
    CompareFunction, PixelFormat, SamplerAddressMode, SamplerBorderColor, SamplerMinMagFilter,
    SamplerMipFilter, SamplerReductionMode, TextureSwizzle, TextureSwizzleChannels,
};
use m2v::pipeline::{
    PipelineLayout, PushField, PushLoc, PushPlacement, SampledType, SamplerRef, SlotClass, Stage,
};
use std::ffi::c_int;

pub const RN_IDENTITY_SET: u32 = 1;
pub const RN_SECOND_PLANE_SET: u32 = 2;
pub const RN_INPUT_ATTACHMENT_SET: u32 = 3;
pub const RN_IDENTITY_BINDING_COUNT: u32 = 7;
pub const RN_IDENTITY_TEXTURES: u32 = 65_536;
pub const RN_IDENTITY_SAMPLERS: u32 = 4_000;
pub const RN_SEQ_CST_FENCE_WORD: u32 = 256;

/// Extended `rn_air_binding.kind` codes matching `RedNaviMTL/rn_air.h`.
#[allow(dead_code)]
pub const RN_AIR_HANDLE_TABLE: u32 = 13;
#[allow(dead_code)]
pub const RN_AIR_SAMPLER_TABLE: u32 = 14;
#[allow(dead_code)]
pub const RN_AIR_ROOT_TABLE: u32 = 15;
#[allow(dead_code)]
pub const RN_AIR_FUNC_TABLE_DIR: u32 = 16;
#[allow(dead_code)]
pub const RN_AIR_EXEC_STATUS: u32 = 17;
#[allow(dead_code)]
pub const RN_AIR_TESS_FACTORS: u32 = 18;
#[allow(dead_code)]
pub const RN_AIR_IMAGEBLOCK: u32 = 19;
#[allow(dead_code)]
pub const RN_AIR_SHADOW_STENCIL: u32 = 20;
pub const RN_AIR_VISIBLE_FUNC_TABLE: u32 = 21;
pub const RN_AIR_INTERSECTION_FUNC_TABLE: u32 = 22;
pub const RN_AIR_ACCELERATION_STRUCTURE: u32 = 23;
#[allow(dead_code)]
pub const RN_AIR_TILE_ATTACHMENT: u32 = 24;
pub const RN_AIR_HEAP_MARKER: u32 = 25;
pub const RN_AIR_PUSH_FIELD: u32 = 26;
/// Identity-domain constexpr sampler pushed as a `u32` sampler-array index.
/// `binding` holds the push offset (or arg-table offset when bit 31 is set),
/// `metal_index` holds the sampler array kind (0 plain, 1 compare, 2 integer),
/// and the sampler descriptor fields mirror `RN_AIR_STATIC_SAMPLER`.
pub const RN_AIR_STATIC_PUSH_SAMPLER: u32 = 28;
/// Reflected fixed-function vertex attribute from `m2v::pipeline::VertexInputState`.
/// `binding` holds the dense SPIR-V `Location` (or `u32::MAX` sentinel when `vertex_descriptor`
/// was supplied and zero fixed-function attributes are active), `metal_index` holds the Metal
/// vertex buffer index, `writable` holds the Vulkan `VkFormat` raw enum, and `dim` holds the
/// byte offset.
pub const RN_AIR_VERTEX_ATTR: u32 = 29;

/// Bit set in `rn_air_binding.binding` when a reflected push field lives inside the stage's
/// `ArgumentTable` parameter block (`PushField::ArgumentTableAddress`) rather than direct push
/// constants.
pub const RN_PUSH_LOC_ARG_TABLE_BIT: u32 = 0x8000_0000;

/// `RN_AIR_PUSH_FIELD` sub-kinds carried in `rn_air_binding.metal_index`.
#[allow(dead_code)]
pub const RN_PUSH_ROOT_TABLE_ADDR: u32 = 1;
#[allow(dead_code)]
pub const RN_PUSH_EXEC_STATUS_ADDR: u32 = 2;
pub const RN_PUSH_SLOT_BIND_OFFSET: u32 = 3;
pub const RN_PUSH_SLOT_GUEST_BASE: u32 = 4;
pub const RN_PUSH_STAGE_IN_REGION: u32 = 5;
pub const RN_PUSH_TEXTURE_LEVELS: u32 = 6;
pub const RN_PUSH_INSTANCE_COUNT: u32 = 7;
#[allow(dead_code)]
pub const RN_PUSH_TESS_FACTOR_OFFSET: u32 = 8;
#[allow(dead_code)]
pub const RN_PUSH_TESS_FACTOR_STRIDE: u32 = 9;
pub const RN_PUSH_TESS_FACTOR_SCALE: u32 = 10;
pub const RN_PUSH_VIEWPORT_COUNT: u32 = 11;
pub const RN_PUSH_RT_ARRAY_LENGTH: u32 = 12;
#[allow(dead_code)]
pub const RN_PUSH_BASE_VERTEX_INSTANCE: u32 = 13;
#[allow(dead_code)]
pub const RN_PUSH_VERTICES_PER_PRIM: u32 = 14;
#[allow(dead_code)]
pub const RN_PUSH_PATCH_INDEX_OFFSET: u32 = 15;
#[allow(dead_code)]
pub const RN_PUSH_PATCH_INDEX_BOUND: u32 = 16;
#[allow(dead_code)]
pub const RN_PUSH_CTRL_POINT_INDEX_OFFSET: u32 = 17;
#[allow(dead_code)]
pub const RN_PUSH_AMPLIFICATION_ID: u32 = 18;
#[allow(dead_code)]
pub const RN_PUSH_AMPLIFICATION_LAYER: u32 = 19;
#[allow(dead_code)]
pub const RN_PUSH_AMPLIFICATION_VIEWPORT: u32 = 20;
pub const RN_PUSH_STAGE_IN_STRIDE: u32 = 21;
#[allow(dead_code)]
pub const RN_PUSH_SHADOW_STENCIL_STATE: u32 = 22;
#[allow(dead_code)]
pub const RN_PUSH_SHADER_TESTS_STATE: u32 = 23;
pub const RN_PUSH_DISPATCH_REGION: u32 = 24;
// ABI v4 identity-domain push fields (`metal2vulkan` eee796c78).
pub const RN_PUSH_ARGUMENT_TABLE_ADDR: u32 = 25;
pub const RN_PUSH_INDIRECT_RANGE: u32 = 26;
pub const RN_PUSH_INDIRECT_SEQUENCE: u32 = 27;
pub const RN_PUSH_INDIRECT_BASE: u32 = 28;
pub const RN_PUSH_INDIRECT_RECORDS: u32 = 29;
pub const RN_PUSH_INDIRECT_LAYOUT: u32 = 30;
pub const RN_PUSH_GROUP_COUNTS_ADDR: u32 = 31;
pub const RN_PUSH_STENCIL_BIT: u32 = 32;
pub const RN_PUSH_FETCHED_COLOR: u32 = 33;
pub const RN_PUSH_FETCHED_PLANE: u32 = 34;
pub const RN_PUSH_VERTEX_BUFFER_STRIDE: u32 = 35;
pub const RN_PUSH_TESS_FACTOR_INSTANCE_STRIDE: u32 = 36;
pub const RN_PUSH_TEXTURE_LEVEL_BASE: u32 = 37;
pub const RN_PUSH_DEPTH_RANGE_FOLD: u32 = 38;
pub const RN_PUSH_VIEWPORT_FOLD: u32 = 39;
pub const RN_PUSH_TEXTURE_INTEGER_CHANNELS: u32 = 40;
pub const RN_PUSH_BICUBIC_TEXELS: u32 = 41;
pub const RN_PUSH_TEXTURE_ROWS: u32 = 42;
pub const RN_PUSH_ALPHA_TEST_REF: u32 = 43;
pub const RN_PUSH_SAMPLE_POSITIONS: u32 = 44;
#[allow(dead_code)]
pub const RN_PUSH_CONSTEXPR_SAMPLER: u32 = 45;
pub const RN_PUSH_TESS_FACTOR_ADDR: u32 = 46;
pub const RN_PUSH_PATCH_INDEX_ADDR: u32 = 47;
pub const RN_PUSH_CTRL_POINT_INDEX_ADDR: u32 = 48;
pub const RN_PUSH_PRIVATE_ARENA_ADDR: u32 = 49;
pub const RN_PUSH_CONSTANT_DATA_ADDR: u32 = 50;
pub const RN_PUSH_TEXTURE_SIZE: u32 = 51;
pub const RN_PUSH_ZERO_ADDR: u32 = 52;
pub const RN_PUSH_SLOT_BOUNDS: u32 = 53;
pub const RN_PUSH_TAIL_WORD: u32 = 54;

/// C ABI descriptor returned by `rn_air_identity_constants_v1`.
#[repr(C)]
pub struct rn_air_identity_constants {
    pub identity_set: u32,
    pub second_plane_set: u32,
    pub input_attachment_set: u32,
    pub identity_binding_count: u32,
    pub identity_textures: u32,
    pub identity_samplers: u32,
    pub seq_cst_fence_word: u32,
    pub reserved: u32,
}

#[no_mangle]
pub unsafe extern "C" fn rn_air_identity_constants_v1(
    out: *mut rn_air_identity_constants,
    bytes: usize,
) -> c_int {
    if out.is_null() || bytes != std::mem::size_of::<rn_air_identity_constants>() {
        return 1;
    }
    out.write(rn_air_identity_constants {
        identity_set: RN_IDENTITY_SET,
        second_plane_set: RN_SECOND_PLANE_SET,
        input_attachment_set: RN_INPUT_ATTACHMENT_SET,
        identity_binding_count: RN_IDENTITY_BINDING_COUNT,
        identity_textures: RN_IDENTITY_TEXTURES,
        identity_samplers: RN_IDENTITY_SAMPLERS,
        seq_cst_fence_word: RN_SEQ_CST_FENCE_WORD,
        reserved: 0,
    });
    0
}

/// Bitmask of descriptor sets present in `layout` (bit `s` set when set `s` exists).
pub fn layout_set_mask(layout: &PipelineLayout) -> u32 {
    let mut mask = 0u32;
    for set in &layout.sets {
        if set.set < 32 {
            mask |= 1u32 << set.set;
        }
    }
    mask
}

fn stage_tag(stage: Stage) -> u32 {
    match stage {
        Stage::Vertex | Stage::Kernel => 0,
        Stage::Fragment => 1,
        Stage::Object => 2,
        Stage::Mesh => 3,
        _ => 0,
    }
}

fn slot_class_code(class: SlotClass) -> u32 {
    match class {
        SlotClass::Buffer => 0,
        SlotClass::Texture => 1,
        SlotClass::Sampler => 2,
    }
}

fn encode_slot_aux(slot: m2v::pipeline::SlotRef) -> u32 {
    (slot_class_code(slot.class) << 24) | (stage_tag(slot.stage) << 16) | (slot.index & 0xffff)
}

fn sampled_type_code(ty: SampledType) -> u32 {
    match ty {
        SampledType::Float => 0,
        SampledType::Uint => 1,
        SampledType::Sint => 2,
        _ => 0,
    }
}

fn constexpr_sampler_binding(
    offset_word: u32,
    sampler: m2v::pipeline::CombinedSampler,
) -> Option<rn_air_binding> {
    let SamplerRef::Constexpr(words) = sampler.sampler else {
        return None;
    };
    let s = m2v_air::abi::SamplerState::from_words(words)?;
    let array_kind = if sampler.compare {
        1u32
    } else if sampler.integer {
        2u32
    } else {
        0u32
    };
    let mut b = rn_air_binding {
        metal_index: array_kind,
        binding: offset_word,
        writable: 0,
        kind: RN_AIR_STATIC_PUSH_SAMPLER,
        ..Default::default()
    };
    crate::fill_sampler(&mut b, &s, false);
    // Preserve RN_AIR_SAMPLER_EXT + compare/aniso/reduction already encoded by fill_sampler.
    let _ = RN_AIR_SAMPLER_EXT;
    Some(b)
}

/// Emit `RN_AIR_PUSH_FIELD` (and `RN_AIR_STATIC_PUSH_SAMPLER`) entries for every placed field of
/// `placement`, preserving exact offsets (with `RN_PUSH_LOC_ARG_TABLE_BIT` for fields placed in
/// the stage's `ArgumentTable` parameter block).
pub fn reflect_push_fields(placement: &PushPlacement, out: &mut Vec<rn_air_binding>) {
    for placed in &placement.fields {
        let offset_word = match placed.loc {
            PushLoc::Push { offset } => offset,
            PushLoc::ArgumentTable { offset } => offset | RN_PUSH_LOC_ARG_TABLE_BIT,
            _ => continue,
        };
        let (kind, aux) = match placed.field {
            PushField::ArgumentTableAddress => (RN_PUSH_ARGUMENT_TABLE_ADDR, 0),
            PushField::IndirectRange => (RN_PUSH_INDIRECT_RANGE, 0),
            PushField::IndirectSequence => (RN_PUSH_INDIRECT_SEQUENCE, 0),
            PushField::IndirectBase => (RN_PUSH_INDIRECT_BASE, 0),
            PushField::IndirectRecords => (RN_PUSH_INDIRECT_RECORDS, 0),
            PushField::IndirectLayout => (RN_PUSH_INDIRECT_LAYOUT, 0),
            PushField::DispatchRegion => (RN_PUSH_DISPATCH_REGION, 0),
            PushField::GroupCountsAddress => (RN_PUSH_GROUP_COUNTS_ADDR, 0),
            PushField::SlotBindOffset(slot) => (RN_PUSH_SLOT_BIND_OFFSET, encode_slot_aux(slot)),
            PushField::StencilBit => (RN_PUSH_STENCIL_BIT, 0),
            PushField::FetchedColor { color, texels } => {
                (RN_PUSH_FETCHED_COLOR, (color & 0xff) | (sampled_type_code(texels) << 8))
            }
            PushField::FetchedPlane { color } => (RN_PUSH_FETCHED_PLANE, color),
            PushField::SlotGuestBase(slot) => (RN_PUSH_SLOT_GUEST_BASE, encode_slot_aux(slot)),
            PushField::VertexBufferStride(buf) => (RN_PUSH_VERTEX_BUFFER_STRIDE, buf),
            PushField::StageInRegion => (RN_PUSH_STAGE_IN_REGION, 0),
            PushField::TessellationFactorInstanceStride => (RN_PUSH_TESS_FACTOR_INSTANCE_STRIDE, 0),
            PushField::TessellationFactorScale => (RN_PUSH_TESS_FACTOR_SCALE, 0),
            PushField::TextureLevels(slot) => (RN_PUSH_TEXTURE_LEVELS, encode_slot_aux(slot)),
            PushField::TextureLevelBase(slot) => (RN_PUSH_TEXTURE_LEVEL_BASE, encode_slot_aux(slot)),
            PushField::InstanceCount(slot) => (RN_PUSH_INSTANCE_COUNT, encode_slot_aux(slot)),
            PushField::ViewportCount => (RN_PUSH_VIEWPORT_COUNT, 0),
            PushField::RenderTargetArrayLength => (RN_PUSH_RT_ARRAY_LENGTH, 0),
            PushField::StageInStride(idx) => (RN_PUSH_STAGE_IN_STRIDE, idx),
            PushField::DepthRangeFold => (RN_PUSH_DEPTH_RANGE_FOLD, 0),
            PushField::ViewportFold => (RN_PUSH_VIEWPORT_FOLD, 0),
            PushField::TextureIntegerChannels(slot) => {
                (RN_PUSH_TEXTURE_INTEGER_CHANNELS, encode_slot_aux(slot))
            }
            PushField::BicubicTexels(slot) => (RN_PUSH_BICUBIC_TEXELS, encode_slot_aux(slot)),
            PushField::TextureRows(slot) => (RN_PUSH_TEXTURE_ROWS, encode_slot_aux(slot)),
            PushField::AlphaTestReference => (RN_PUSH_ALPHA_TEST_REF, 0),
            PushField::SamplePositions => (RN_PUSH_SAMPLE_POSITIONS, 0),
            PushField::ConstexprSampler(sampler) => {
                if let Some(sb) = constexpr_sampler_binding(offset_word, sampler) {
                    out.push(sb);
                }
                continue;
            }
            PushField::TessellationFactorAddress => (RN_PUSH_TESS_FACTOR_ADDR, 0),
            PushField::PatchIndexAddress => (RN_PUSH_PATCH_INDEX_ADDR, 0),
            PushField::ControlPointIndexAddress => (RN_PUSH_CTRL_POINT_INDEX_ADDR, 0),
            PushField::PrivateArenaAddress => (RN_PUSH_PRIVATE_ARENA_ADDR, 0),
            PushField::ConstantDataAddress => (RN_PUSH_CONSTANT_DATA_ADDR, 0),
            PushField::TextureSize(slot) => (RN_PUSH_TEXTURE_SIZE, encode_slot_aux(slot)),
            PushField::ZeroAddress => (RN_PUSH_ZERO_ADDR, 0),
            PushField::SlotBounds(slot) => (RN_PUSH_SLOT_BOUNDS, encode_slot_aux(slot)),
            PushField::TailWord => (RN_PUSH_TAIL_WORD, 0),
            _ => continue,
        };
        out.push(rn_air_binding {
            metal_index: kind,
            binding: offset_word,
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

fn decode_swizzle(swizzle_packed: u32) -> TextureSwizzleChannels {
    if swizzle_packed == 0 {
        TextureSwizzleChannels::DEFAULT
    } else {
        TextureSwizzleChannels {
            red: swizzle_of((swizzle_packed & 0xff) as u8),
            green: swizzle_of(((swizzle_packed >> 8) & 0xff) as u8),
            blue: swizzle_of(((swizzle_packed >> 16) & 0xff) as u8),
            alpha: swizzle_of(((swizzle_packed >> 24) & 0xff) as u8),
        }
    }
}

/// Computes the exact identity-domain `TextureWord` (upper 32 bits of `gpuResourceID`) for a
/// Metal texture of pixel format `mtl_pixel_format` and packed swizzle
/// `r | (g << 8) | (b << 16) | (a << 24)` (`0` = identity default).
#[no_mangle]
pub extern "C" fn rn_air_texture_handle_flags_v1(
    mtl_pixel_format: u32,
    _mtl_texture_type: u32,
    swizzle_packed: u32,
) -> u32 {
    let Ok(pf) = PixelFormat::try_from(mtl_pixel_format) else {
        return 0;
    };
    TextureWord::of(pf, decode_swizzle(swizzle_packed))
        .map_or(0, |w| w.0)
}

/// Computes the identity-domain `TextureWord` for a two-plane YCbCr texture over an IOSurface.
/// `full_range`: 0 = video range, nonzero = full range.
/// `matrix`: 0 = BT.601, 1 = BT.709, 2 = BT.2020.
#[no_mangle]
pub extern "C" fn rn_air_ycbcr_texture_word_v1(
    mtl_pixel_format: u32,
    swizzle_packed: u32,
    full_range: u32,
    matrix: u32,
) -> u32 {
    let Ok(pf) = PixelFormat::try_from(mtl_pixel_format) else {
        return 0;
    };
    let range = if full_range != 0 {
        YCbCrRange::Full
    } else {
        YCbCrRange::Video
    };
    let matrix = match matrix {
        1 => YCbCrMatrix::Bt709,
        2 => YCbCrMatrix::Bt2020,
        _ => YCbCrMatrix::Bt601,
    };
    TextureWord::of_ycbcr(pf, decode_swizzle(swizzle_packed), range, matrix)
        .map_or(0, |w| w.0)
}

/// Computes the exact identity-domain `SamplerWord` (upper 32 bits of `gpuResourceID`) for an
/// `MTLSamplerState`.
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
    let mut desc = SamplerDescriptor::new();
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

/// Append `RN_AIR_VERTEX_ATTR` entries describing the pipeline's fixed-function vertex input
/// attributes (with dense SPIR-V `Location` assignments and exact Vulkan formats from
/// `metal2vulkan`). When `has_vertex_descriptor` is true and no fixed-function attributes are
/// active (e.g. all pulled or unread), emits a single sentinel (`binding = u32::MAX`) so the
/// caller knows the reflection is authoritative.
pub fn reflect_vertex_input(
    vi: &m2v::pipeline::VertexInputState,
    has_vertex_descriptor: bool,
    out: &mut Vec<rn_air_binding>,
) {
    if vi.attributes.is_empty() {
        if has_vertex_descriptor {
            out.push(rn_air_binding {
                metal_index: 0,
                binding: u32::MAX,
                writable: 0,
                kind: RN_AIR_VERTEX_ATTR,
                dim: 0,
                ..Default::default()
            });
        }
        return;
    }
    for attr in &vi.attributes {
        let buffer_index = vi
            .bindings
            .iter()
            .find(|b| b.binding == attr.binding)
            .map(|b| b.buffer_index)
            .unwrap_or(attr.binding);
        out.push(rn_air_binding {
            metal_index: buffer_index,
            binding: attr.location,
            writable: attr.format.as_raw() as u32,
            kind: RN_AIR_VERTEX_ATTR,
            dim: attr.offset,
            ..Default::default()
        });
    }
}
