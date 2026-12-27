//! The Vulkan device description the translator compiles against: queried live from the ICD —
//! its API version, features, extensions and format support — so the translator refuses exactly
//! what this GPU lacks and lowers for everything it actually enables.
//!
//! The ICD is found as `RN_AIR_VK_ICD` when set, else as `libvulkan_radeon.dylib` beside this
//! library (the bundle layout), else `None` (no device description, every translation refused).
//! A caller that already holds live Vulkan handles registers them with `set_borrowed` before the
//! first translation so the translator never opens a second ICD instance.

use ash::vk::{self as avk, Handle};
use m2v::device::{ApiVersion, Device, DeviceDescription, EnableSet, VkExtension, VkFeature};
use std::env;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::OnceLock;

extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dladdr(addr: *const c_void, info: *mut Dl_info) -> i32;
}

const RTLD_NOW: i32 = 2;
const RTLD_LOCAL: i32 = 4;

#[repr(C)]
struct Dl_info {
    dli_fname: *const c_char,
    dli_fbase: *mut c_void,
    dli_sname: *const c_char,
    dli_saddr: *mut c_void,
}

struct Icd {
    _image: *mut c_void,
    instance: ash::Instance,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Borrowed {
    instance: usize,
    physical_device: usize,
    gipa: usize,
    /// Optional device features the plug-in actually enabled on its VkDevice (`FLAG_*`).
    flags: u32,
}

/// `rn_air_set_vk_device_features_v1` flags matching `RedNaviMTL/rn_air.h` (`RN_AIR_VK_*`).
pub const FLAG_ORDERED_COLOR: u32 = 1 << 0;
pub const FLAG_DESCRIPTOR_INDEXING: u32 = 1 << 1;
pub const FLAG_PIXEL_INTERLOCK: u32 = 1 << 2;
pub const FLAG_BARYCENTRIC: u32 = 1 << 3;
pub const FLAG_TESSELLATION: u32 = 1 << 4;
pub const FLAG_MESH_SHADER: u32 = 1 << 5;
pub const FLAG_RAY_TRACING: u32 = 1 << 6;
#[allow(dead_code)]
pub const FLAG_SPARSE_RESIDENCY: u32 = 1 << 7;
#[allow(dead_code)]
pub const FLAG_SHADING_RATE: u32 = 1 << 8;
pub const FLAG_STENCIL_EXPORT: u32 = 1 << 9;
pub const FLAG_ATOMIC_FLOAT: u32 = 1 << 10;
pub const FLAG_DEPTH_CLIP_ENABLE: u32 = 1 << 11;
pub const FLAG_CUSTOM_BORDER_COLOR: u32 = 1 << 12;
pub const FLAG_SUBGROUP_EXT: u32 = 1 << 13;
pub const FLAG_TILE_IMAGE: u32 = 1 << 14;
pub const FLAG_FEEDBACK_LOOP: u32 = 1 << 15;
pub const FLAG_LINE_RASTER: u32 = 1 << 16;
pub const FLAG_PIPELINE_ROBUSTNESS: u32 = 1 << 17;
pub const FLAG_COOP_MATRIX: u32 = 1 << 18;
pub const FLAG_ALL: u32 = (1 << 19) - 1;

// The raw handles are process-wide Vulkan objects; the ICD serializes its own queries.
unsafe impl Send for Icd {}
unsafe impl Sync for Icd {}

static ICD: OnceLock<Option<Icd>> = OnceLock::new();
// The first registration (or the first description without one) is frozen for the process:
// later callers get the frozen answer, never an upgrade.
static BORROWED: OnceLock<Option<Borrowed>> = OnceLock::new();
static SUPPORTED_FLAGS: OnceLock<u32> = OnceLock::new();
static SELF_TAG: u8 = 0;

/// Register the plug-in's already-open Vulkan handles before the first translation. Returns the
/// flags that are registered (the requested subset on success, 0 on null handles, unknown flag
/// bits, or conflict with a frozen registration).
pub fn set_borrowed(
    instance: *mut c_void,
    physical_device: *mut c_void,
    gipa: *mut c_void,
    flags: u32,
) -> u32 {
    if instance.is_null() || physical_device.is_null() || gipa.is_null() || flags & !FLAG_ALL != 0 {
        return 0;
    }
    let wanted = Borrowed {
        instance: instance as usize,
        physical_device: physical_device as usize,
        gipa: gipa as usize,
        flags,
    };
    match BORROWED.set(Some(wanted)) {
        Ok(()) => flags,
        Err(_) => match BORROWED.get() {
            Some(Some(frozen)) if *frozen == wanted => flags,
            _ => 0,
        },
    }
}

/// Which `FLAG_*` bits the live Vulkan physical device supports (0 if no device could be queried).
pub fn supported_flags() -> u32 {
    if let Some(&f) = SUPPORTED_FLAGS.get() {
        return f;
    }
    let _ = device();
    SUPPORTED_FLAGS.get().copied().unwrap_or(0)
}

/// The process's cached `Device`, derived from live Vulkan queries via `Device::from_queries`.
pub fn device() -> Option<&'static Device> {
    static DEVICE: OnceLock<Option<Device>> = OnceLock::new();
    DEVICE.get_or_init(|| {
        let desc = describe()?;
        match Device::from_queries(desc) {
            Ok(d) => Some(d),
            Err(err) => {
                eprintln!("rn-air2spirv: Device::from_queries refused device description: {err}");
                None
            }
        }
    }).as_ref()
}

/// The process's cached `DeviceDescription`, restricted to the Vulkan 1.3 (or 1.2 fallback)
/// features and extensions enabled by the plug-in (or recommended enables for standalone callers).
pub fn describe() -> Option<DeviceDescription> {
    let query = |instance: &ash::Instance, pd: avk::PhysicalDevice| -> Option<DeviceDescription> {
        // SAFETY: `instance` and `pd` are live handles; `DeviceDescription::query` issues
        // read-only physical-device queries.
        unsafe { DeviceDescription::query(instance, pd, ApiVersion::V1_3) }
            .or_else(|_| unsafe { DeviceDescription::query(instance, pd, ApiVersion::V1_2) })
            .ok()
    };
    let registered = *BORROWED.get_or_init(|| None);
    let desc = if let Some(b) = registered {
        // SAFETY: caller promised `gipa`, `instance` and `physical_device` stay live for the
        // process lifetime (`set_borrowed` freezes them before first translation).
        let gipa: avk::PFN_vkGetInstanceProcAddr = unsafe { std::mem::transmute(b.gipa) };
        let entry = unsafe {
            ash::Entry::from_static_fn(ash::StaticFn {
                get_instance_proc_addr: gipa,
            })
        };
        let instance =
            unsafe { ash::Instance::load(entry.static_fn(), avk::Instance::from_raw(b.instance as u64)) };
        let pd = avk::PhysicalDevice::from_raw(b.physical_device as u64);
        query(&instance, pd)?
    } else {
        let icd = ICD.get_or_init(open).as_ref()?;
        let devices = unsafe { icd.instance.enumerate_physical_devices() }.ok()?;
        let mut found = None;
        for pd in devices {
            let props = unsafe { icd.instance.get_physical_device_properties(pd) };
            let candidate = query(&icd.instance, pd);
            if candidate.is_none() {
                continue;
            }
            if props.device_type == avk::PhysicalDeviceType::DISCRETE_GPU {
                found = candidate;
                break;
            }
            if found.is_none() {
                found = candidate;
            }
        }
        found?
    };

    let _ = SUPPORTED_FLAGS.set(detect_supported_flags(&desc));
    let flags = registered.map_or(FLAG_ALL, |b| b.flags);
    let enabled = rn_vk_enables(&desc, flags);
    match desc.clone().with_enabled(&enabled) {
        Ok(restricted) => Some(restricted),
        Err(err) => {
            eprintln!("rn-air2spirv: DeviceDescription::with_enabled rejected enable set: {err}");
            None
        }
    }
}

fn detect_supported_flags(desc: &DeviceDescription) -> u32 {
    use VkExtension as E;
    use VkFeature as F;
    let mut f = 0u32;
    if desc.extensions.contains(&E::ExtRasterizationOrderAttachmentAccess)
        && desc.features.contains(&F::RasterizationOrderColorAttachmentAccess)
    {
        f |= FLAG_ORDERED_COLOR;
    }
    if desc.features.contains(&F::RuntimeDescriptorArray)
        && desc.features.contains(&F::DescriptorBindingPartiallyBound)
    {
        f |= FLAG_DESCRIPTOR_INDEXING;
    }
    if desc.extensions.contains(&E::ExtFragmentShaderInterlock)
        && desc.features.contains(&F::FragmentShaderPixelInterlock)
    {
        f |= FLAG_PIXEL_INTERLOCK;
    }
    if desc.extensions.contains(&E::KhrFragmentShaderBarycentric)
        && desc.features.contains(&F::FragmentShaderBarycentric)
    {
        f |= FLAG_BARYCENTRIC;
    }
    if desc.features.contains(&F::TessellationShader) {
        f |= FLAG_TESSELLATION;
    }
    if desc.extensions.contains(&E::ExtMeshShader)
        && desc.features.contains(&F::TaskShader)
        && desc.features.contains(&F::MeshShader)
    {
        f |= FLAG_MESH_SHADER;
    }
    if desc.extensions.contains(&E::KhrDeferredHostOperations)
        && desc.extensions.contains(&E::KhrAccelerationStructure)
        && desc.extensions.contains(&E::KhrRayQuery)
        && desc.features.contains(&F::AccelerationStructure)
        && desc.features.contains(&F::RayQuery)
    {
        f |= FLAG_RAY_TRACING;
    }
    if desc.extensions.contains(&E::ExtShaderStencilExport) {
        f |= FLAG_STENCIL_EXPORT;
    }
    if desc.extensions.contains(&E::ExtShaderAtomicFloat) {
        f |= FLAG_ATOMIC_FLOAT;
    }
    if desc.extensions.contains(&E::ExtDepthRangeUnrestricted) {
        f |= FLAG_DEPTH_CLIP_ENABLE;
    }
    if desc.extensions.contains(&E::ExtCustomBorderColor) {
        f |= FLAG_CUSTOM_BORDER_COLOR;
    }
    if desc.extensions.contains(&E::KhrShaderQuadControl)
        && desc.features.contains(&F::ShaderQuadControl)
    {
        f |= FLAG_SUBGROUP_EXT;
    }
    if desc.extensions.contains(&E::ExtShaderTileImage)
        && desc.features.contains(&F::ShaderTileImageColorReadAccess)
    {
        f |= FLAG_TILE_IMAGE;
    }
    if desc.extensions.contains(&E::ExtAttachmentFeedbackLoopLayout)
        && desc.features.contains(&F::AttachmentFeedbackLoopLayout)
    {
        f |= FLAG_FEEDBACK_LOOP;
    }
    if desc.extensions.contains(&E::ExtLineRasterization)
        && desc.features.contains(&F::BresenhamLines)
    {
        f |= FLAG_LINE_RASTER;
    }
    if desc.extensions.contains(&E::ExtPipelineRobustness)
        && desc.features.contains(&F::PipelineRobustness)
    {
        f |= FLAG_PIPELINE_ROBUSTNESS;
    }
    if desc.extensions.contains(&E::KhrCooperativeMatrix) {
        f |= FLAG_COOP_MATRIX;
    }
    f
}

/// Build the enabled feature/extension set from the device's recommended base enables plus any
/// optional `FLAG_*` capabilities enabled by the plug-in, closing all Vulkan dependencies and
/// exposure rules so `DeviceDescription::with_enabled` accepts partial ICDs cleanly.
fn rn_vk_enables(desc: &DeviceDescription, flags: u32) -> EnableSet {
    use VkExtension as E;
    use VkFeature as F;
    let mut set = desc.recommended_enables();

    // Order inside a draw (rasterization-order color attachment access).
    if flags & FLAG_ORDERED_COLOR != 0
        && desc.extensions.contains(&E::ExtRasterizationOrderAttachmentAccess)
        && desc.features.contains(&F::RasterizationOrderColorAttachmentAccess)
    {
        set.extensions.insert(E::ExtRasterizationOrderAttachmentAccess);
        set.features.insert(F::RasterizationOrderColorAttachmentAccess);
    }
    // Bindless / Identity-domain descriptor indexing features.
    if flags & FLAG_DESCRIPTOR_INDEXING != 0 {
        const DESC_INDEXING_FEATURES: &[VkFeature] = &[
            F::RuntimeDescriptorArray,
            F::DescriptorBindingPartiallyBound,
            F::DescriptorBindingUpdateUnusedWhilePending,
            F::DescriptorBindingSampledImageUpdateAfterBind,
            F::DescriptorBindingStorageImageUpdateAfterBind,
            F::DescriptorBindingUniformTexelBufferUpdateAfterBind,
            F::DescriptorBindingStorageTexelBufferUpdateAfterBind,
            F::ShaderSampledImageArrayNonUniformIndexing,
            F::ShaderStorageImageArrayNonUniformIndexing,
            F::ShaderStorageBufferArrayNonUniformIndexing,
            F::ShaderUniformTexelBufferArrayNonUniformIndexing,
            F::ShaderStorageTexelBufferArrayNonUniformIndexing,
            F::ShaderUniformBufferArrayDynamicIndexing,
            F::ShaderSampledImageArrayDynamicIndexing,
            F::ShaderStorageBufferArrayDynamicIndexing,
            F::ShaderStorageImageArrayDynamicIndexing,
            F::ShaderUniformTexelBufferArrayDynamicIndexing,
            F::ShaderStorageTexelBufferArrayDynamicIndexing,
            F::ShaderInputAttachmentArrayDynamicIndexing,
        ];
        for &f in DESC_INDEXING_FEATURES {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    }
    // Raster Order Groups (VK_EXT_fragment_shader_interlock).
    if flags & FLAG_PIXEL_INTERLOCK != 0
        && desc.extensions.contains(&E::ExtFragmentShaderInterlock)
        && desc.features.contains(&F::FragmentShaderPixelInterlock)
    {
        set.extensions.insert(E::ExtFragmentShaderInterlock);
        set.features.insert(F::FragmentShaderPixelInterlock);
    }
    // Barycentric coordinates / pull-model interpolation.
    if flags & FLAG_BARYCENTRIC != 0
        && desc.extensions.contains(&E::KhrFragmentShaderBarycentric)
        && desc.features.contains(&F::FragmentShaderBarycentric)
    {
        set.extensions.insert(E::KhrFragmentShaderBarycentric);
        set.features.insert(F::FragmentShaderBarycentric);
    }
    // Hardware tessellation.
    if flags & FLAG_TESSELLATION != 0 && desc.features.contains(&F::TessellationShader) {
        set.features.insert(F::TessellationShader);
    }
    // Mesh & Object shaders (VK_EXT_mesh_shader).
    if flags & FLAG_MESH_SHADER != 0 && desc.extensions.contains(&E::ExtMeshShader) {
        set.extensions.insert(E::ExtMeshShader);
        for f in [F::TaskShader, F::MeshShader] {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    }
    // Hardware Ray Tracing (VK_KHR_acceleration_structure + VK_KHR_ray_query).
    if flags & FLAG_RAY_TRACING != 0
        && desc.extensions.contains(&E::KhrDeferredHostOperations)
        && desc.extensions.contains(&E::KhrAccelerationStructure)
        && desc.extensions.contains(&E::KhrRayQuery)
        && desc.features.contains(&F::AccelerationStructure)
        && desc.features.contains(&F::RayQuery)
    {
        set.extensions.insert(E::KhrDeferredHostOperations);
        set.extensions.insert(E::KhrAccelerationStructure);
        set.extensions.insert(E::KhrRayQuery);
        set.features.insert(F::AccelerationStructure);
        set.features.insert(F::RayQuery);
    }
    // Fragment stencil export.
    if flags & FLAG_STENCIL_EXPORT != 0 && desc.extensions.contains(&E::ExtShaderStencilExport) {
        set.extensions.insert(E::ExtShaderStencilExport);
    }
    // Float atomics (including fp16/fp32 min/max via VK_EXT_shader_atomic_float2 when present).
    if flags & FLAG_ATOMIC_FLOAT != 0 && desc.extensions.contains(&E::ExtShaderAtomicFloat) {
        set.extensions.insert(E::ExtShaderAtomicFloat);
        if desc.extensions.contains(&E::ExtShaderAtomicFloat2) {
            set.extensions.insert(E::ExtShaderAtomicFloat2);
        }
        for f in [
            F::ShaderBufferFloat32Atomics,
            F::ShaderSharedFloat32Atomics,
            F::ShaderImageFloat32Atomics,
            F::ShaderBufferFloat16Atomics,
            F::ShaderSharedFloat16Atomics,
        ] {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    }
    // Unrestricted depth range.
    if flags & FLAG_DEPTH_CLIP_ENABLE != 0
        && desc.extensions.contains(&E::ExtDepthRangeUnrestricted)
    {
        set.extensions.insert(E::ExtDepthRangeUnrestricted);
    }
    // Custom border color & swizzle.
    if flags & FLAG_CUSTOM_BORDER_COLOR != 0 && desc.extensions.contains(&E::ExtCustomBorderColor) {
        set.extensions.insert(E::ExtCustomBorderColor);
        if desc.extensions.contains(&E::ExtBorderColorSwizzle) {
            set.extensions.insert(E::ExtBorderColorSwizzle);
            for f in [F::BorderColorSwizzle, F::BorderColorSwizzleFromImage] {
                if desc.features.contains(&f) {
                    set.features.insert(f);
                }
            }
        }
    }
    // Fragment full-quad control.
    if flags & FLAG_SUBGROUP_EXT != 0
        && desc.extensions.contains(&E::KhrShaderQuadControl)
        && desc.features.contains(&F::ShaderQuadControl)
    {
        set.extensions.insert(E::KhrShaderQuadControl);
        set.features.insert(F::ShaderQuadControl);
    }
    // Tile image color read access (VK_EXT_shader_tile_image).
    if flags & FLAG_TILE_IMAGE != 0
        && desc.extensions.contains(&E::ExtShaderTileImage)
        && desc.features.contains(&F::ShaderTileImageColorReadAccess)
    {
        set.extensions.insert(E::ExtShaderTileImage);
        set.features.insert(F::ShaderTileImageColorReadAccess);
    }
    // Attachment feedback loop layout (VK_EXT_attachment_feedback_loop_layout).
    if flags & FLAG_FEEDBACK_LOOP != 0
        && desc.extensions.contains(&E::ExtAttachmentFeedbackLoopLayout)
        && desc.features.contains(&F::AttachmentFeedbackLoopLayout)
    {
        set.extensions.insert(E::ExtAttachmentFeedbackLoopLayout);
        set.features.insert(F::AttachmentFeedbackLoopLayout);
    }
    // Bresenham line rasterization (VK_EXT_line_rasterization).
    if flags & FLAG_LINE_RASTER != 0
        && desc.extensions.contains(&E::ExtLineRasterization)
        && desc.features.contains(&F::BresenhamLines)
    {
        set.extensions.insert(E::ExtLineRasterization);
        set.features.insert(F::BresenhamLines);
    }
    // Per-pipeline robustness (VK_EXT_pipeline_robustness).
    if flags & FLAG_PIPELINE_ROBUSTNESS != 0
        && desc.extensions.contains(&E::ExtPipelineRobustness)
        && desc.features.contains(&F::PipelineRobustness)
    {
        set.extensions.insert(E::ExtPipelineRobustness);
        set.features.insert(F::PipelineRobustness);
    }
    // Cooperative matrix / WMMA (e.g. Navi 33 / RDNA 3).
    if flags & FLAG_COOP_MATRIX != 0 && desc.extensions.contains(&E::KhrCooperativeMatrix) {
        set.extensions.insert(E::KhrCooperativeMatrix);
    }
    // Always pass through useful core/optional extensions that improve shader parity.
    for ext in [
        E::KhrMaintenance8,
        E::KhrFormatFeatureFlags2,
        E::Ext4444Formats,
        E::KhrDynamicRenderingLocalRead,
        E::KhrShaderMaximalReconvergence,
        E::KhrShaderSubgroupUniformControlFlow,
        E::KhrComputeShaderDerivatives,
        E::ExtExtendedDynamicState2,
    ] {
        if desc.extensions.contains(&ext) {
            set.extensions.insert(ext);
        }
    }
    for feat in [
        F::Maintenance8,
        F::ExtendedDynamicState2,
        F::DynamicRenderingLocalRead,
        F::ShaderMaximalReconvergence,
        F::ShaderSubgroupUniformControlFlow,
        F::ComputeDerivativeGroupLinear,
        F::DepthBiasClamp,
        F::DrawIndirectCount,
        F::LogicOp,
        F::AlphaToOne,
    ] {
        if desc.features.contains(&feat) {
            set.features.insert(feat);
        }
    }
    if desc.extensions.contains(&E::KhrPortabilitySubset) {
        set.extensions.insert(E::KhrPortabilitySubset);
    }
    // Close extension dependencies and drop unsatisfied ones.
    loop {
        let mut add = Vec::new();
        let mut drop_ext = Vec::new();
        for &e in &set.extensions {
            let mut ok = true;
            for req in e.requires(desc.api_version) {
                if !desc.extensions.contains(&req) {
                    ok = false;
                    break;
                }
                if !set.extensions.contains(&req) {
                    add.push(req);
                }
            }
            if !ok {
                drop_ext.push(e);
            }
        }
        if add.is_empty() && drop_ext.is_empty() {
            break;
        }
        for e in add {
            set.extensions.insert(e);
        }
        for e in drop_ext {
            set.extensions.remove(&e);
        }
    }
    if !set.features.contains(&F::Multiview) {
        set.features.remove(&F::MultiviewTessellationShader);
    }
    set.features
        .retain(|f| f.exposure().exposed(desc.api_version, &set.extensions));
    // Re-ensure required base features stay consistent with `desc.features`.
    set.features.retain(|f| desc.features.contains(f));
    set.extensions.retain(|e| desc.extensions.contains(e));
    set
}

fn open() -> Option<Icd> {
    let path = icd_path()?;
    let c_path = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: `c_path` is a valid C string for the call; the returned handle is checked.
    let image = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
    if image.is_null() {
        return None;
    }
    // SAFETY: `image` is a live handle; a missing symbol answers null.
    let symbol = |name: &CStr| unsafe { dlsym(image, name.as_ptr()) };
    let gipa = {
        let p = symbol(c"vkGetInstanceProcAddr");
        if p.is_null() {
            symbol(c"vk_icdGetInstanceProcAddr")
        } else {
            p
        }
    };
    if gipa.is_null() {
        return None;
    }
    // vkGetInstanceProcAddr and vk_icdGetInstanceProcAddr share one signature.
    let gipa: avk::PFN_vkGetInstanceProcAddr = unsafe { std::mem::transmute(gipa) };
    // SAFETY: `gipa` resolves through the ICD for the process's lifetime (`_image` never
    // unloads), which is the lifetime `Entry` requires of its function pointers.
    let entry = unsafe {
        ash::Entry::from_static_fn(ash::StaticFn {
            get_instance_proc_addr: gipa,
        })
    };
    let app = avk::ApplicationInfo::default().api_version(avk::API_VERSION_1_3);
    let create = avk::InstanceCreateInfo::default().application_info(&app);
    // SAFETY: `create` is a valid instance-create info with no enabled layers or extensions.
    let instance = unsafe { entry.create_instance(&create, None) }.ok()?;
    Some(Icd {
        _image: image,
        instance,
    })
}

/// Where the ICD library is: `RN_AIR_VK_ICD`, else the sibling the plug-in bundle ships.
fn icd_path() -> Option<PathBuf> {
    if let Some(path) = env::var_os("RN_AIR_VK_ICD") {
        return Some(PathBuf::from(path));
    }
    // SAFETY: `SELF_TAG` is a static of this image, so `dladdr` names this library's path.
    let mut info: Dl_info = unsafe { std::mem::zeroed() };
    let found = unsafe { dladdr(&SELF_TAG as *const u8 as *const c_void, &mut info) };
    if found == 0 || info.dli_fname.is_null() {
        return None;
    }
    // SAFETY: `dladdr` filled `dli_fname` with a NUL-terminated path.
    let self_path = unsafe { CStr::from_ptr(info.dli_fname as *const c_char) }
        .to_str()
        .ok()?;
    let sibling = std::path::Path::new(self_path)
        .parent()?
        .join("libvulkan_radeon.dylib");
    sibling.is_file().then_some(sibling)
}
