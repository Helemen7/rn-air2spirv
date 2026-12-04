//! The Vulkan physical device the translation describes itself against, read live from the
//! RADV ICD the plug-in loads. The description is the device's own answers — limits, features,
//! extensions and format support — so the translator refuses exactly what this GPU lacks and
//! nothing a profile guessed wrong. No Vulkan loader is involved: the ICD is opened directly
//! through `vk_icdGetInstanceProcAddr`, the same entry point the plug-in's `rn_vk.c` uses.
//!
//! The ICD is found as `RN_AIR_VK_ICD` when set, else as `libvulkan_radeon.dylib` beside this
//! library, which is where the plug-in bundle keeps it (`Contents/Resources/vk/`). The image
//! stays mapped and one instance stays alive for the process; only physical-device queries are
//! made — nothing is created on the device and no queue is touched.

use std::env;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::OnceLock;

use ash::vk::{self as avk, Handle};
use libc::{dladdr, dlopen, dlsym, Dl_info, RTLD_LOCAL, RTLD_NOW};

use m2v::device::{ApiVersion, DeviceDescription, EnableSet, VkExtension, VkFeature};

/// The loaded ICD: its image stays mapped and its instance alive for the process.
struct Icd {
    _image: *mut c_void,
    instance: ash::Instance,
}

/// Borrowed Vulkan handles handed in by RedNaviMTL (`rn_vk`), so we query the physical device
/// through the plug-in's already-open `VkInstance` without opening a second RADV probe device
/// (which would overwrite RADV's process-global `last_dev` and break `rn_bridge_scanout`).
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
pub const FLAG_SPARSE_RESIDENCY: u32 = 1 << 7;
#[allow(dead_code)]
pub const FLAG_SHADING_RATE: u32 = 1 << 8;
pub const FLAG_STENCIL_EXPORT: u32 = 1 << 9;
pub const FLAG_ATOMIC_FLOAT: u32 = 1 << 10;
pub const FLAG_DEPTH_CLIP_ENABLE: u32 = 1 << 11;
pub const FLAG_CUSTOM_BORDER_COLOR: u32 = 1 << 12;
pub const FLAG_SUBGROUP_EXT: u32 = 1 << 13;
pub const FLAG_ALL: u32 = (1 << 14) - 1;

// The raw handles are process-wide Vulkan objects; the ICD serializes its own queries.
unsafe impl Send for Icd {}
unsafe impl Sync for Icd {}

static ICD: OnceLock<Option<Icd>> = OnceLock::new();
// The first registration (or the first description without one) is frozen for the process: later callers get the frozen answer, never an upgrade.
static BORROWED: OnceLock<Option<Borrowed>> = OnceLock::new();
static SELF_TAG: u8 = 0;

/// Register the plug-in's already-open Vulkan handles before the first translation. Returns the flags
/// that are now registered: the supported subset of requested ones when this call set, or repeated,
/// the frozen registration; 0 for null handles, unknown flag bits, a conflict with the frozen
/// registration, or a profile already chosen without borrowed handles.
pub fn set_borrowed(instance: *mut c_void, physical_device: *mut c_void, gipa: *mut c_void, flags: u32) -> u32 {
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

/// The process's ICD, opened on first use (offline / standalone callers only).
fn icd() -> Option<&'static Icd> {
    ICD.get_or_init(open).as_ref()
}

/// A `DeviceDescription` of the physical device, restricted to the Vulkan 1.3 (or 1.2 fallback)
/// API version, features and extensions that `RedNaviMTL/rn_vk.c` actually enables on
/// `vkCreateDevice`. Uses the plug-in's borrowed `VkInstance` + `VkPhysicalDevice` when provided
/// so RADV's `last_dev` scanout device is never clobbered by a second probe instance.
pub fn describe() -> Option<DeviceDescription> {
    let query = |instance: &ash::Instance, pd: avk::PhysicalDevice| -> Option<DeviceDescription> {
        // SAFETY: `instance` and `pd` are live handles; `DeviceDescription::query` issues
        // read-only physical-device queries and never destroys `instance`.
        unsafe { DeviceDescription::query(instance, pd, ApiVersion::V1_3) }
            .or_else(|_| unsafe { DeviceDescription::query(instance, pd, ApiVersion::V1_2) })
            .ok()
    };
    let registered = BORROWED.get_or_init(|| None).as_ref();
    let desc = if let Some(b) = registered {
        let gipa: avk::PFN_vkGetInstanceProcAddr = unsafe { std::mem::transmute(b.gipa) };
        let static_fn = ash::StaticFn {
            get_instance_proc_addr: gipa,
        };
        let inst_handle = avk::Instance::from_raw(b.instance as u64);
        let pd_handle = avk::PhysicalDevice::from_raw(b.physical_device as u64);
        let instance = unsafe { ash::Instance::load(&static_fn, inst_handle) };
        query(&instance, pd_handle)?
    } else {
        let icd = icd()?;
        // SAFETY: the instance is live; enumeration is a physical-device-level query.
        let devices = unsafe { icd.instance.enumerate_physical_devices() }.ok()?;
        let device = devices.first().copied()?;
        query(&icd.instance, device)?
    };
    // Standalone offline callers (air_batch, prewarm) have no borrowed VkDevice; mirror the full
    // RADV feature set (each feature is still intersected with what the physical device exposes).
    let flags = registered.map_or(FLAG_ALL, |b| b.flags);
    let enabled = rn_vk_enables(&desc, flags);
    match desc.with_enabled(&enabled) {
        Ok(d) => Some(d),
        Err(err) => {
            eprintln!("rn-air2spirv: DeviceDescription::with_enabled rejected enable set: {err}");
            None
        }
    }
}

/// The exact feature/extension subset `RedNaviMTL/rn_vk.c` enables on its `VkDevice`
/// (intersected with what this physical device actually exposes).
fn rn_vk_enables(desc: &DeviceDescription, flags: u32) -> EnableSet {
    use VkExtension as E;
    use VkFeature as F;
    let mut set = EnableSet::new();
    let v1_3 = desc.api_version >= ApiVersion::V1_3;

    // Core Vulkan 1.0, 1.1 and 1.2 features enabled by rn_vk.c.
    const CORE_1_2_FEATURES: &[VkFeature] = &[
        // 1.0
        F::RobustBufferAccess,
        F::ShaderInt16,
        F::ShaderInt64,
        F::VertexPipelineStoresAndAtomics,
        F::FragmentStoresAndAtomics,
        F::SampleRateShading,
        F::DualSrcBlend,
        F::IndependentBlend,
        F::ShaderClipDistance,
        F::ShaderCullDistance,
        F::DrawIndirectFirstInstance,
        F::DepthClamp,
        F::DepthBiasClamp,
        F::FillModeNonSolid,
        F::AlphaToOne,
        F::MultiViewport,
        F::OcclusionQueryPrecise,
        F::ImageCubeArray,
        F::ShaderImageGatherExtended,
        F::SamplerAnisotropy,
        F::WideLines,
        F::ShaderStorageImageReadWithoutFormat,
        F::ShaderStorageImageWriteWithoutFormat,
        F::ShaderStorageImageExtendedFormats,
        F::ShaderStorageImageMultisample,
        F::ShaderStorageImageArrayDynamicIndexing,
        F::ShaderUniformBufferArrayDynamicIndexing,
        F::ShaderSampledImageArrayDynamicIndexing,
        F::ShaderStorageBufferArrayDynamicIndexing,
        F::GeometryShader,
        F::ShaderTessellationAndGeometryPointSize,
        F::MultiDrawIndirect,
        F::LogicOp,
        F::ShaderResourceMinLod,
        F::FullDrawIndexUint32,
        F::ShaderFloat64,
        // 1.1 (VkPhysicalDeviceVulkan11Features)
        F::StorageBuffer16BitAccess,
        F::UniformAndStorageBuffer16BitAccess,
        F::StoragePushConstant16,
        F::StorageInputOutput16,
        F::ShaderDrawParameters,
        // 1.2 (VkPhysicalDeviceVulkan12Features)
        F::ShaderFloat16,
        F::ShaderStorageImageArrayNonUniformIndexing,
        F::ShaderInt8,
        F::StorageBuffer8BitAccess,
        F::UniformAndStorageBuffer8BitAccess,
        F::StoragePushConstant8,
        F::ShaderBufferInt64Atomics,
        F::ShaderSharedInt64Atomics,
        F::BufferDeviceAddress,
        F::ScalarBlockLayout,
        F::UniformBufferStandardLayout,
        F::VulkanMemoryModel,
        F::VulkanMemoryModelDeviceScope,
        F::ShaderSubgroupExtendedTypes,
        F::ShaderOutputLayer,
        F::ShaderOutputViewportIndex,
        F::SamplerFilterMinmax,
        F::SamplerMirrorClampToEdge,
        F::DrawIndirectCount,
    ];
    for &f in CORE_1_2_FEATURES {
        if desc.features.contains(&f) {
            set.features.insert(f);
        }
    }

    // Core Vulkan 1.3 features enabled by rn_vk.c (VkPhysicalDeviceVulkan13Features).
    if v1_3 {
        const CORE_1_3_FEATURES: &[VkFeature] = &[
            F::RobustImageAccess,
            F::ShaderZeroInitializeWorkgroupMemory,
            F::ShaderDemoteToHelperInvocation,
            F::ShaderTerminateInvocation,
            F::SubgroupSizeControl,
            F::ComputeFullSubgroups,
            F::Maintenance4,
            F::Synchronization2,
            F::ExtendedDynamicState,
            F::ExtendedDynamicState2,
        ];
        for &f in CORE_1_3_FEATURES {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    } else {
        if desc.extensions.contains(&E::ExtExtendedDynamicState) {
            set.extensions.insert(E::ExtExtendedDynamicState);
            if desc.features.contains(&F::ExtendedDynamicState) {
                set.features.insert(F::ExtendedDynamicState);
            }
        }
        if desc.extensions.contains(&E::ExtExtendedDynamicState2) {
            set.extensions.insert(E::ExtExtendedDynamicState2);
            if desc.features.contains(&F::ExtendedDynamicState2) {
                set.features.insert(F::ExtendedDynamicState2);
            }
        }
    }

    // Extension-gated features enabled by rn_vk.c when the extension is exposed.
    if desc.extensions.contains(&E::ExtRobustness2) {
        set.extensions.insert(E::ExtRobustness2);
        // VUID-VkPhysicalDeviceRobustness2FeaturesKHR-robustBufferAccess2-04000 requires
        // robustBufferAccess alongside robustBufferAccess2.
        if set.features.contains(&F::RobustBufferAccess)
            && desc.features.contains(&F::RobustBufferAccess2)
        {
            set.features.insert(F::RobustBufferAccess2);
        }
        if desc.features.contains(&F::RobustImageAccess2) {
            set.features.insert(F::RobustImageAccess2);
        }
        if desc.features.contains(&F::NullDescriptor) {
            set.features.insert(F::NullDescriptor);
        }
    }
    if desc.extensions.contains(&E::KhrShaderFma) {
        set.extensions.insert(E::KhrShaderFma);
        for f in [F::ShaderFmaFloat16, F::ShaderFmaFloat32] {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    }
    if desc.extensions.contains(&E::KhrShaderSubgroupUniformControlFlow) {
        set.extensions.insert(E::KhrShaderSubgroupUniformControlFlow);
        if desc.features.contains(&F::ShaderSubgroupUniformControlFlow) {
            set.features.insert(F::ShaderSubgroupUniformControlFlow);
        }
    }
    if desc.extensions.contains(&E::KhrShaderMaximalReconvergence) {
        set.extensions.insert(E::KhrShaderMaximalReconvergence);
        if desc.features.contains(&F::ShaderMaximalReconvergence) {
            set.features.insert(F::ShaderMaximalReconvergence);
        }
    }
    if desc.extensions.contains(&E::KhrWorkgroupMemoryExplicitLayout) {
        set.extensions.insert(E::KhrWorkgroupMemoryExplicitLayout);
        for f in [
            F::WorkgroupMemoryExplicitLayout,
            F::WorkgroupMemoryExplicitLayoutScalarBlockLayout,
            F::WorkgroupMemoryExplicitLayout8BitAccess,
            F::WorkgroupMemoryExplicitLayout16BitAccess,
        ] {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    }
    if desc.extensions.contains(&E::ExtVertexAttributeDivisor) {
        set.extensions.insert(E::ExtVertexAttributeDivisor);
        for f in [
            F::VertexAttributeInstanceRateDivisor,
            F::VertexAttributeInstanceRateZeroDivisor,
        ] {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    }
    if desc.extensions.contains(&E::ExtProvokingVertex) {
        set.extensions.insert(E::ExtProvokingVertex);
        if desc.features.contains(&F::ProvokingVertexLast) {
            set.features.insert(F::ProvokingVertexLast);
        }
    }
    if desc.extensions.contains(&E::ExtExternalMemoryHost) {
        set.extensions.insert(E::ExtExternalMemoryHost);
    }
    // Order inside a draw: only when the plug-in registered that it enabled the colour access, and the device exposes both the extension and the feature (never depth or stencil).
    if flags & FLAG_ORDERED_COLOR != 0
        && desc.extensions.contains(&E::ExtRasterizationOrderAttachmentAccess)
        && desc.features.contains(&F::RasterizationOrderColorAttachmentAccess)
    {
        set.extensions.insert(E::ExtRasterizationOrderAttachmentAccess);
        set.features.insert(F::RasterizationOrderColorAttachmentAccess);
    }
    // Bindless / Argument Buffers Tier 2: Vulkan 1.2 descriptor indexing features.
    if flags & FLAG_DESCRIPTOR_INDEXING != 0 {
        const DESC_INDEXING_FEATURES: &[VkFeature] = &[
            F::RuntimeDescriptorArray,
            F::DescriptorBindingPartiallyBound,
            F::DescriptorBindingVariableDescriptorCount,
            F::DescriptorBindingUpdateUnusedWhilePending,
            F::DescriptorBindingSampledImageUpdateAfterBind,
            F::DescriptorBindingStorageImageUpdateAfterBind,
            F::DescriptorBindingStorageBufferUpdateAfterBind,
            F::DescriptorBindingUniformTexelBufferUpdateAfterBind,
            F::DescriptorBindingStorageTexelBufferUpdateAfterBind,
            F::ShaderSampledImageArrayNonUniformIndexing,
            F::ShaderStorageBufferArrayNonUniformIndexing,
            F::ShaderUniformTexelBufferArrayNonUniformIndexing,
            F::ShaderStorageTexelBufferArrayNonUniformIndexing,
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
    {
        set.extensions.insert(E::ExtFragmentShaderInterlock);
        for f in [F::FragmentShaderPixelInterlock, F::FragmentShaderSampleInterlock] {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    }
    // Barycentric coordinates / pull-model interpolation (VK_KHR_fragment_shader_barycentric).
    if flags & FLAG_BARYCENTRIC != 0
        && desc.extensions.contains(&E::KhrFragmentShaderBarycentric)
        && desc.features.contains(&F::FragmentShaderBarycentric)
    {
        set.extensions.insert(E::KhrFragmentShaderBarycentric);
        set.features.insert(F::FragmentShaderBarycentric);
    }
    // Hardware tessellation (tessellationShader).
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
    // Sparse texture residency (shaderResourceResidency).
    if flags & FLAG_SPARSE_RESIDENCY != 0 && desc.features.contains(&F::ShaderResourceResidency) {
        set.features.insert(F::ShaderResourceResidency);
    }
    // Fragment stencil export (VK_EXT_shader_stencil_export).
    if flags & FLAG_STENCIL_EXPORT != 0 && desc.extensions.contains(&E::ExtShaderStencilExport) {
        set.extensions.insert(E::ExtShaderStencilExport);
    }
    // Float32 atomics (VK_EXT_shader_atomic_float).
    if flags & FLAG_ATOMIC_FLOAT != 0 && desc.extensions.contains(&E::ExtShaderAtomicFloat) {
        set.extensions.insert(E::ExtShaderAtomicFloat);
        for f in [
            F::ShaderBufferFloat32Atomics,
            F::ShaderBufferFloat32AtomicAdd,
            F::ShaderSharedFloat32Atomics,
            F::ShaderSharedFloat32AtomicAdd,
        ] {
            if desc.features.contains(&f) {
                set.features.insert(f);
            }
        }
    }
    // Depth clip enable + unrestricted depth range.
    if flags & FLAG_DEPTH_CLIP_ENABLE != 0 {
        if desc.extensions.contains(&E::ExtDepthClipEnable)
            && desc.features.contains(&F::DepthClipEnable)
        {
            set.extensions.insert(E::ExtDepthClipEnable);
            set.features.insert(F::DepthClipEnable);
        }
        if desc.extensions.contains(&E::ExtDepthRangeUnrestricted) {
            set.extensions.insert(E::ExtDepthRangeUnrestricted);
        }
    }
    // Custom border color & border color swizzle.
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
    // Subgroup rotate & fragment full-quad control.
    if flags & FLAG_SUBGROUP_EXT != 0 {
        if desc.extensions.contains(&E::KhrShaderSubgroupRotate) {
            set.extensions.insert(E::KhrShaderSubgroupRotate);
            for f in [F::ShaderSubgroupRotate, F::ShaderSubgroupRotateClustered] {
                if desc.features.contains(&f) {
                    set.features.insert(f);
                }
            }
        }
        if desc.extensions.contains(&E::KhrShaderQuadControl)
            && desc.features.contains(&F::ShaderQuadControl)
        {
            set.extensions.insert(E::KhrShaderQuadControl);
            set.features.insert(F::ShaderQuadControl);
        }
    }
    // Close extension dependencies and enforce Vulkan co-enable & exposure invariants so
    // `DeviceDescription::with_enabled` never fails on partial ICDs (e.g. SwiftShader).
    if desc.extensions.contains(&E::KhrPortabilitySubset) {
        set.extensions.insert(E::KhrPortabilitySubset);
    }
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
    // VUID-VkDeviceCreateInfo-robustBufferAccess-10247
    if !desc.robust_buffer_access_update_after_bind && set.features.contains(&F::RobustBufferAccess) {
        set.features.remove(&F::DescriptorBindingStorageBufferUpdateAfterBind);
        set.features.remove(&F::DescriptorBindingUniformTexelBufferUpdateAfterBind);
        set.features.remove(&F::DescriptorBindingStorageTexelBufferUpdateAfterBind);
    }
    if !set.features.contains(&F::RobustBufferAccess) {
        set.features.remove(&F::RobustBufferAccess2);
    }
    if !set.features.contains(&F::Multiview) {
        set.features.remove(&F::MultiviewTessellationShader);
        set.features.remove(&F::MultiviewGeometryShader);
    }
    set.features
        .retain(|f| f.exposure().exposed(desc.api_version, &set.extensions));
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
    let symbol = |name: &std::ffi::CStr| unsafe { dlsym(image, name.as_ptr()) };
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
