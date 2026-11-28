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

/// `rn_air_set_vk_device_features_v1` flag: VK_EXT_rasterization_order_attachment_access, colour access.
pub const FLAG_ORDERED_COLOR: u32 = 1;

// The raw handles are process-wide Vulkan objects; the ICD serializes its own queries.
unsafe impl Send for Icd {}
unsafe impl Sync for Icd {}

static ICD: OnceLock<Option<Icd>> = OnceLock::new();
// The first registration (or the first description without one) is frozen for the process: later callers get the frozen answer, never an upgrade.
static BORROWED: OnceLock<Option<Borrowed>> = OnceLock::new();
static SELF_TAG: u8 = 0;

/// Register the plug-in's already-open Vulkan handles before the first translation. Returns the flags
/// that are now registered: the requested ones when this call set, or repeated, the frozen registration;
/// 0 for null handles, unknown flag bits, a conflict with the frozen registration, or a profile already
/// chosen without borrowed handles.
pub fn set_borrowed(instance: *mut c_void, physical_device: *mut c_void, gipa: *mut c_void, flags: u32) -> u32 {
    if instance.is_null() || physical_device.is_null() || gipa.is_null() || flags & !FLAG_ORDERED_COLOR != 0 {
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
    let enabled = rn_vk_enables(&desc, registered.map_or(0, |b| b.flags));
    desc.with_enabled(&enabled).ok()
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
