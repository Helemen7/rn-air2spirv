//! C ABI the thin Metal plug-in calls. Handles are owned boxes.

use crate::slots::{CommandLeases, Lease, Pool};
use crate::{cstr, write_err};
use metal2vulkan::library::{FunctionConstantValue, FunctionConstantValues, FunctionStage};
use metal2vulkan::metal::{
    BlendFactor, BlendOperation, ColorWriteMask, DataType, IndexType, PrimitiveTopologyClass,
    SamplerAddressMode, SamplerBorderColor, SamplerMinMagFilter, SamplerMipFilter, TextureSwizzle,
    TextureSwizzleChannels, VertexFormat, VertexStepFunction,
};
use metal2vulkan::pipeline::{VertexAttributeDescriptor, VertexBufferLayoutDescriptor};
use metal2vulkan_runtime::{
    BlitCommandEncoder, BlitOption, Block, Buffer, BufferLayout, ClearColor,
    ColorAttachmentDescriptor, CommandBuffer, CommandBufferStatus, CommandQueue, CompareFunction,
    ComputeCommandEncoder, ComputePipelineDescriptor, ComputePipelineState, DepthClipMode,
    DepthStencilDescriptor, DepthStencilState, Device, DeviceOptions, DispatchType, Fence,
    FunctionDescriptor, IndexBuffer, IndexClass, Instance, Library, LoadAction, MemoryClass,
    MultisampleDepthResolveFilter, MultisampleStencilResolveFilter, PixelFormat, PrimitiveType,
    Region, RenderCommandEncoder, RenderPassDescriptor, RenderPipelineDescriptor,
    RenderPipelineState, Resource, SamplerDescriptor, SamplerState, ScissorRect, StageSource,
    StencilDescriptor, StencilOperation, StorageMode, StoreAction, Texture, TextureDescriptor,
    TexturePlace, TextureType, TextureUsage, VertexDescriptor, Viewport, VisibilityResultMode,
};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_void};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct HostImportKey {
    pub(crate) surface_id: u32,
    pub(crate) ptr: usize,
    pub(crate) len: u64,
}

// One imported mapping and retain per IOSurface, including two-plane sources.
// A binding holds the parent alive even if it is evicted from the recent cache.
pub(crate) struct SharedHostImport {
    first: ImportedPlane,
    retry_x420: bool,
    chroma: Option<Box<ImportedPlane>>,
    _block: Block,
    surface_ctx: usize,
    sole_owner: Option<extern "C" fn(*mut c_void) -> i32>,
}

struct ImportedPlane {
    root: Mutex<Option<surface_root::Root>>,
    aliased: std::sync::atomic::AtomicBool,
    buffer: Buffer,
    start: u64,
    mirror: Option<surfaces::Mirror>,
}

#[derive(Clone)]
struct SurfaceBinding {
    owner: Arc<SharedHostImport>,
    chroma: bool,
}

impl std::ops::Deref for SurfaceBinding {
    type Target = ImportedPlane;
    fn deref(&self) -> &ImportedPlane {
        if self.chroma {
            self.owner
                .chroma
                .as_deref()
                .expect("validated chroma binding")
        } else {
            &self.owner.first
        }
    }
}

impl SurfaceBinding {
    fn same(&self, other: &Self) -> bool {
        self.chroma == other.chroma && Arc::ptr_eq(&self.owner, &other.owner)
    }
}

impl SharedHostImport {
    pub(crate) fn is_sole_owner(&self) -> bool {
        self.sole_owner
            .is_some_and(|f| f(self.surface_ctx as *mut c_void) != 0)
    }
}

pub(crate) struct CachedHostImport {
    pub(crate) key: HostImportKey,
    pub(crate) shared: Arc<SharedHostImport>,
}

#[derive(Default)]
pub(crate) struct HostImportCache {
    pub(crate) live: HashMap<HostImportKey, Weak<SharedHostImport>>,
    pub(crate) recent: VecDeque<CachedHostImport>,
    pub(crate) recent_bytes: u64,
}

// Drop host_cache before device and _instance so cached buffers/blocks and
// their retained IOSurface contexts release while VkDevice is still live.
pub struct DeviceHandle {
    host_cache: Mutex<HostImportCache>,
    pacing: Mutex<pacing::Pacing>,
    mirror_limit: u64,
    limits: DeviceLimits,
    textures: Pool,
    samplers: Pool,
    device: Device,
    _instance: Instance,
}

// The callback owns one retained context, including on early refusal. After
// import the runtime (not the wrapper object) decides when the pages are free.
struct Release {
    ctx: usize,
    release: Option<extern "C" fn(*mut c_void)>,
}
impl Drop for Release {
    fn drop(&mut self) {
        if let Some(f) = self.release {
            f(self.ctx as *mut c_void);
        }
    }
}

pub struct BufferHandle {
    buffer: Buffer,
    _block: metal2vulkan_runtime::Block,
}

pub struct LibraryHandle {
    library: Library,
}

pub struct ComputeHandle {
    state: ComputePipelineState,
    leases: Option<Lease>,
}

pub struct RenderHandle {
    state: RenderPipelineState,
    may_write_texture: bool,
    leases: Option<Lease>,
}

pub struct TextureHandle {
    texture: Texture,
    info: metal2vulkan_runtime::PixelFormatInfo,
    usage: TextureUsage,
    shared_host: Option<SurfaceBinding>,
    _buffer: Option<Buffer>,
    _block: Option<Block>,
    lease: Option<Lease>,
}

pub struct QueueHandle {
    serial: u64,
    queue: CommandQueue,
}

pub struct SamplerHandle {
    sampler: SamplerState,
    lease: Lease,
}

pub struct DepthStencilHandle {
    state: DepthStencilState,
}

pub struct CommandHandle {
    commands: CommandBuffer,
    compute: Option<ComputeCommandEncoder>,
    render: Option<RenderCommandEncoder>,
    blit: Option<BlitCommandEncoder>,
    leases: CommandLeases,
    surfaces: surfaces::Surfaces,
}

#[repr(C)]
pub struct RnVertexAttr {
    pub format: u32,
    pub offset: u32,
    pub buffer_index: u32,
}

#[repr(C)]
pub struct RnVertexLayout {
    pub buffer_index: u32,
    pub stride: u32,
    pub step_function: u32,
    pub step_rate: u32,
}

#[repr(C)]
pub struct RnColorAttachment {
    pub pixel_format: u32,
    pub blending: u32,
    pub src_rgb: u32,
    pub dst_rgb: u32,
    pub rgb_op: u32,
    pub src_alpha: u32,
    pub dst_alpha: u32,
    pub alpha_op: u32,
    pub write_mask: u32,
}

#[repr(C)]
pub struct RnConstant {
    pub index: u32,
    pub ty: u32,
    pub nbytes: u32,
    pub bytes: [u8; 32],
    pub name: [u8; 64],
}

#[repr(C)]
pub struct RnStencilDesc {
    pub failure_op: u32,
    pub depth_failure_op: u32,
    pub pass_op: u32,
    pub compare: u32,
    pub read_mask: u32,
    pub write_mask: u32,
}

#[repr(C)]
pub struct RnDepthStencilDesc {
    pub depth_compare: u32,
    pub depth_write: u32,
    pub front: RnStencilDesc,
    pub back: RnStencilDesc,
}

#[repr(C)]
pub struct RnTextureDesc {
    pub texture_type: u32,
    pub pixel_format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mipmap_level_count: u32,
    pub sample_count: u32,
    pub array_length: u32,
    pub usage: u32,
    pub swizzle_r: u8,
    pub swizzle_g: u8,
    pub swizzle_b: u8,
    pub swizzle_a: u8,
    pub swizzle_set: u32,
    pub storage_mode: u32,
}

#[repr(C)]
pub struct RnSamplerDesc {
    pub min_filter: u32,
    pub mag_filter: u32,
    pub mip_filter: u32,
    pub s_address: u32,
    pub t_address: u32,
    pub r_address: u32,
    pub border_color: u32,
    pub normalized: u32,
    pub lod_average: u32,
    pub max_anisotropy: u32,
    pub compare_function: u32,
    pub lod_min_clamp: f32,
    pub lod_max_clamp: f32,
}

#[repr(C)]
pub struct RnRenderColorPass {
    pub texture: *mut TextureHandle,
    pub level: u32,
    pub slice: u32,
    pub depth_plane: u32,
    pub load_action: u32,
    pub store_action: u32,
    pub clear_r: f64,
    pub clear_g: f64,
    pub clear_b: f64,
    pub clear_a: f64,
    pub resolve_texture: *mut TextureHandle,
    pub resolve_level: u32,
    pub resolve_slice: u32,
    pub resolve_depth_plane: u32,
}

#[repr(C)]
pub struct RnRenderDepthPass {
    pub texture: *mut TextureHandle,
    pub level: u32,
    pub slice: u32,
    pub load_action: u32,
    pub store_action: u32,
    pub clear_depth: f64,
    pub resolve_texture: *mut TextureHandle,
    pub resolve_level: u32,
    pub resolve_slice: u32,
    pub resolve_depth_plane: u32,
    pub resolve_filter: u32,
}

#[repr(C)]
pub struct RnRenderStencilPass {
    pub texture: *mut TextureHandle,
    pub level: u32,
    pub slice: u32,
    pub load_action: u32,
    pub store_action: u32,
    pub clear_stencil: u32,
    pub resolve_texture: *mut TextureHandle,
    pub resolve_level: u32,
    pub resolve_slice: u32,
    pub resolve_depth_plane: u32,
    pub resolve_filter: u32,
}

#[repr(C)]
pub struct RnRenderPassInfo {
    pub render_target_width: u32,
    pub render_target_height: u32,
    pub render_target_array_length: u32,
    pub default_raster_sample_count: u32,
    pub visibility_result_buffer: *mut BufferHandle,
}

fn fail(err: *mut c_char, errlen: usize, msg: impl AsRef<str>) -> i32 {
    write_err(err, errlen, msg.as_ref());
    1
}

// C callers keep handles alive for the call. Resources are shared (the same
// library can supply both stages). Only an encoder mutates its command handle.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_open(
    loader: *const c_char,
    icd: *const c_char,
    cache: *const c_char,
    out: *mut *mut DeviceHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let result: Result<DeviceHandle, String> = (|| {
        let loader = cstr(loader).map_err(str::to_string)?;
        let icd = cstr(icd).map_err(str::to_string)?;
        let instance = crate::direct_instance(loader, icd)?;
        let devices = instance
            .physical_devices()
            .map_err(|e| format!("physical devices: {e}"))?;
        let (physical, fp16) = devices
            .iter()
            .find_map(|p| p.check().ok().map(|caps| (p, caps.float16)))
            .ok_or_else(|| "no Vulkan device meets the runtime floor".to_string())?;

        let mut options = DeviceOptions::default();
        if !cache.is_null() {
            options.pipeline_cache_dir =
                Some(Path::new(cstr(cache).map_err(str::to_string)?).join(env!("M2V_REV")));
        }
        let device = Device::new(physical, options).map_err(|e| format!("Device::new: {e}"))?;
        let textures = Pool::grant(&device, IndexClass::Texture)?;
        let samplers = Pool::grant(&device, IndexClass::Sampler)?;
        Ok(DeviceHandle {
            host_cache: Mutex::new(HostImportCache::default()),
            pacing: Mutex::new(pacing::Pacing::default()),
            mirror_limit: surfaces::DEFAULT_LIMIT,
            limits: DeviceLimits::read(&device, fp16),
            textures,
            samplers,
            device,
            _instance: instance,
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_close(device: *mut DeviceHandle) {
    if !device.is_null() {
        unsafe { drop(Box::from_raw(device)) };
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_wait_idle(device: *mut DeviceHandle) -> i32 {
    device
        .as_ref()
        .map(|d| d.device.wait_idle(Duration::from_secs(5)).unwrap_or(false))
        .unwrap_or(false) as i32
}

// Exclude trailing pitch padding: Metal only requires the last row's pixels.
fn transfer_span(
    info: metal2vulkan_runtime::PixelFormatInfo,
    w: u32,
    h: u32,
    pitch: u64,
) -> Option<u64> {
    let (_, _, total) = transfer_span_3d(info, w, h, 1, pitch, 0)?;
    Some(total)
}

fn format_geometry(info: metal2vulkan_runtime::PixelFormatInfo) -> (u64, u64, u64) {
    let [bytes, bw, bh, _] = info.words;
    let (bw, bh) = if info.flags & 0x400 != 0 {
        (bw, bh)
    } else {
        (1, 1)
    };
    (bytes, bw, bh)
}

fn tight_row_bytes_raw(bytes: u64, bw: u64, w: u32) -> Option<u64> {
    if w == 0 || bytes == 0 || bw == 0 {
        return None;
    }
    u64::from(w).div_ceil(bw).checked_mul(bytes)
}

fn tight_row_bytes(info: metal2vulkan_runtime::PixelFormatInfo, w: u32) -> Option<u64> {
    let (bytes, bw, _) = format_geometry(info);
    tight_row_bytes_raw(bytes, bw, w)
}

fn transfer_span_3d_raw(
    bytes: u64,
    bw: u64,
    bh: u64,
    w: u32,
    h: u32,
    d: u32,
    bytes_per_row: u64,
    bytes_per_image: u64,
) -> Option<(u64, u64, u64)> {
    if w == 0 || h == 0 || d == 0 || bytes == 0 || bw == 0 || bh == 0 {
        return None;
    }
    let row = u64::from(w).div_ceil(bw).checked_mul(bytes)?;
    let rows = u64::from(h).div_ceil(bh);
    let bpr = if rows == 1 && bytes_per_row < row {
        row
    } else {
        bytes_per_row
    };
    if rows > 1 && bpr < row {
        return None;
    }
    let slice_span = (rows - 1).checked_mul(bpr)?.checked_add(row)?;
    let bpi = if d == 1 && bytes_per_image < slice_span {
        slice_span
    } else {
        bytes_per_image
    };
    if d > 1 && bpi < slice_span {
        return None;
    }
    let total = u64::from(d - 1)
        .checked_mul(bpi)?
        .checked_add(slice_span)
        .filter(|n| *n <= isize::MAX as u64)?;
    Some((bpr, bpi, total))
}

fn transfer_span_3d(
    info: metal2vulkan_runtime::PixelFormatInfo,
    w: u32,
    h: u32,
    d: u32,
    bytes_per_row: u64,
    bytes_per_image: u64,
) -> Option<(u64, u64, u64)> {
    let (bytes, bw, bh) = format_geometry(info);
    transfer_span_3d_raw(bytes, bw, bh, w, h, d, bytes_per_row, bytes_per_image)
}

#[cfg(feature = "fx314")]
mod fx314;

mod pacing;
pub use pacing::*;

mod damage;
mod handoff;
mod surface_root;
mod x420;
pub use x420::X420Layout;
mod surfaces;
pub use surfaces::*;

mod scanout;
pub use scanout::*;

mod resources;
pub use resources::*;

mod pipeline;
pub use pipeline::*;

#[cfg(test)]
mod layout_tests;

mod advanced;
pub use advanced::*;
mod arguments;
pub use arguments::*;
mod reflection;
pub use reflection::*;
mod functions;
pub use functions::*;
mod indirect;
pub use indirect::*;

mod encoding;
pub use encoding::*;

mod events;
pub use events::*;

mod commands;
pub use commands::*;

fn pixel_format(raw: u32) -> Result<PixelFormat, String> {
    PixelFormat::try_from(raw).map_err(|e| format!("pixel format {raw}: {e}"))
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_threadgroup_memory(device: *const DeviceHandle) -> u32 {
    device
        .as_ref()
        .map_or(0, |d| d.device.max_threadgroup_memory_length())
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_unified_memory(device: *const DeviceHandle) -> u32 {
    device
        .as_ref()
        .is_some_and(|d| d.device.has_unified_memory()) as u32
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_max_threads(state: *const ComputeHandle) -> u32 {
    state
        .as_ref()
        .map_or(0, |s| s.state.max_total_threads_per_threadgroup())
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_width(state: *const ComputeHandle) -> u32 {
    state
        .as_ref()
        .map_or(0, |s| s.state.thread_execution_width())
}
// Queried once from the same physical device the runtime actually opened.
// Separate return type preserves the layout of the existing caps entry point.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DeviceLimits {
    texture_1d: u32,
    texture_2d: u32,
    texture_3d: u32,
    cube: u32,
    layers: u32,
    texels: u32,
    constant_alignment: u64,
    fp16: u32,
}

impl DeviceLimits {
    fn read(device: &Device, fp16: bool) -> Self {
        let raw = device.raw();
        // SAFETY: both handles are borrowed from the same live runtime device.
        let limits = unsafe {
            raw.instance.get_physical_device_properties(raw.physical_device)
        }
        .limits;
        Self {
            texture_1d: limits.max_image_dimension1_d.min(16384),
            texture_2d: limits.max_image_dimension2_d.min(16384),
            texture_3d: limits.max_image_dimension3_d.min(2048),
            cube: limits.max_image_dimension_cube.min(16384),
            layers: limits.max_image_array_layers.min(2048),
            texels: limits.max_texel_buffer_elements.min(16 * 1024 * 1024),
            constant_alignment: limits.min_uniform_buffer_offset_alignment.max(256),
            fp16: u32::from(fp16),
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_limits(device: *const DeviceHandle) -> DeviceLimits {
    device.as_ref().map_or_else(DeviceLimits::default, |d| d.limits)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_min_linear_align(
    device: *const DeviceHandle,
    format: u32,
) -> u64 {
    let Some(device) = device.as_ref() else {
        return 0;
    };
    let Ok(pf) = pixel_format(format) else {
        return 0;
    };
    device
        .device
        .minimum_linear_texture_alignment(pf)
        .unwrap_or(0)
}
// Share the runtime's format geometry with Metal's linear row query.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_linear_row(
    device: *const DeviceHandle,
    format: u32,
    width: u32,
) -> u64 {
    let Some(d) = device.as_ref() else { return 0 };
    let Ok(pf) = pixel_format(format) else { return 0 };
    if width == 0 || width > d.limits.texture_2d {
        return 0;
    }
    let info = d.device.pixel_format_info(format.into());
    let align = d.device.minimum_linear_texture_alignment(pf).unwrap_or(0);
    if align == 0 {
        return 0;
    }
    tight_row_bytes(info, width)
        .and_then(|bytes| bytes.checked_next_multiple_of(align))
        .unwrap_or(0)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_min_texbuf_align(
    device: *const DeviceHandle,
    format: u32,
) -> u64 {
    let Some(device) = device.as_ref() else {
        return 0;
    };
    let Ok(pf) = pixel_format(format) else {
        return 0;
    };
    device
        .device
        .minimum_texture_buffer_alignment(pf)
        .unwrap_or(0)
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_read_write_tier(device: *const DeviceHandle) -> u32 {
    device
        .as_ref()
        .map_or(1, |d| d.device.read_write_texture_support() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_span_handles_1d_2d_and_3d_layouts() {
        // 1D / 1DArray upload with bytesPerRow == 0 and bytesPerImage == 0 (CoreDisplay LUT path).
        assert_eq!(
            transfer_span_3d_raw(4, 1, 1, 256, 1, 1, 0, 0),
            Some((1024, 1024, 1024))
        );
        assert_eq!(tight_row_bytes_raw(4, 1, 256), Some(1024));
        // 2D upload with trailing pitch padding excludes last row padding.
        assert_eq!(
            transfer_span_3d_raw(4, 1, 1, 4, 3, 1, 64, 0),
            Some((64, 144, 144))
        );
        // 2D upload with undersized pitch is rejected.
        assert_eq!(transfer_span_3d_raw(4, 1, 1, 4, 3, 1, 8, 0), None);
        // 3D upload with explicit bytesPerImage.
        assert_eq!(
            transfer_span_3d_raw(4, 1, 1, 4, 2, 3, 32, 128),
            Some((32, 128, 304))
        );
        // 3D upload with undersized bytesPerImage is rejected.
        assert_eq!(transfer_span_3d_raw(4, 1, 1, 4, 2, 3, 32, 16), None);
        // Block-compressed 4x4 BC7 layout (16 bytes per 4x4 block).
        assert_eq!(
            transfer_span_3d_raw(16, 4, 4, 6, 5, 1, 32, 0),
            Some((32, 64, 64))
        );
    }

    #[test]
    fn texture_needs_index_matches_runtime_reach_rules() {
        assert!(texture_needs_index(
            PixelFormat::BGRA8Unorm,
            TextureUsage::RENDER_TARGET
        ));
        assert!(texture_needs_index(
            PixelFormat::BGRA8Unorm,
            TextureUsage::SHADER_READ | TextureUsage::RENDER_TARGET
        ));
        assert!(!texture_needs_index(
            PixelFormat::Depth32Float,
            TextureUsage::RENDER_TARGET
        ));
        assert!(!texture_needs_index(
            PixelFormat::Depth24UnormStencil8,
            TextureUsage::RENDER_TARGET
        ));
        assert!(!texture_needs_index(
            PixelFormat::Stencil8,
            TextureUsage::RENDER_TARGET
        ));
        assert!(texture_needs_index(
            PixelFormat::Depth32Float,
            TextureUsage::SHADER_READ | TextureUsage::RENDER_TARGET
        ));
        assert!(texture_needs_index(
            PixelFormat::Depth32Float,
            TextureUsage::UNKNOWN
        ));
        assert!(!texture_needs_index(
            PixelFormat::BGRA8Unorm,
            TextureUsage::PIXEL_FORMAT_VIEW
        ));
        assert!(texture_needs_index(
            PixelFormat::BGRA8Unorm,
            TextureUsage::BLOCK_WRITES_ONLY
        ));
    }

    #[test]
    fn store_action_and_swizzle_and_constant_vertex_step_rules() {
        assert_eq!(encoding::parse_store_action(0), Ok(StoreAction::DontCare));
        assert_eq!(encoding::parse_store_action(1), Ok(StoreAction::Store));
        assert_eq!(
            encoding::parse_store_action(2),
            Ok(StoreAction::MultisampleResolve)
        );
        assert_eq!(
            encoding::parse_store_action(3),
            Ok(StoreAction::StoreAndMultisampleResolve)
        );
        assert_eq!(encoding::parse_store_action(4), Ok(StoreAction::Unknown));
        assert!(encoding::parse_store_action(5).is_err());

        let sw = resources::parse_swizzle(2, 3, 4, 1).unwrap();
        assert_eq!(sw.red, TextureSwizzle::Red);
        assert_eq!(sw.alpha, TextureSwizzle::One);
        assert!(resources::parse_swizzle(6, 3, 4, 5).is_err());

        let attrs = [RnVertexAttr {
            format: VertexFormat::Float4 as u32,
            offset: 0,
            buffer_index: 0,
        }];
        let layouts = [
            RnVertexLayout {
                buffer_index: 0,
                stride: 16,
                step_function: VertexStepFunction::Constant as u32,
                step_rate: 0,
            },
            RnVertexLayout {
                buffer_index: 1,
                stride: 0,
                step_function: VertexStepFunction::PerVertex as u32,
                step_rate: 1,
            },
            RnVertexLayout {
                buffer_index: 2,
                stride: u32::MAX,
                step_function: VertexStepFunction::PerVertex as u32,
                step_rate: 1,
            },
        ];
        let vd = pipeline::vertex_descriptor(attrs.as_ptr(), 1, layouts.as_ptr(), 3)
            .unwrap()
            .unwrap();
        assert_eq!(vd.layouts[&0].step_function, VertexStepFunction::Constant);
        assert_eq!(vd.layouts[&0].step_rate, 0);
        assert_eq!(vd.layouts[&0].stride, Some(16));
        assert!(!vd.layouts.contains_key(&1));
        assert_eq!(vd.layouts[&2].stride, None);

        assert_eq!(resources::parse_storage_mode(0), StorageMode::Shared);
        assert_eq!(resources::parse_storage_mode(1), StorageMode::Managed);
        assert_eq!(resources::parse_storage_mode(2), StorageMode::Private);
        assert_eq!(resources::parse_storage_mode(3), StorageMode::Memoryless);
        assert_eq!(resources::parse_storage_mode(99), StorageMode::Shared);
    }
}
