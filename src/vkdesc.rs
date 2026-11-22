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

use ash::vk as avk;
use libc::{dladdr, dlopen, dlsym, Dl_info, RTLD_LOCAL, RTLD_NOW};

use m2v::device::{ApiVersion, DeviceDescription, EnableSet, VkExtension, VkFeature};

/// The loaded ICD: its image stays mapped and its instance alive for the process.
struct Icd {
    _image: *mut c_void,
    instance: ash::Instance,
}

// The raw handles are process-wide Vulkan objects; the ICD serializes its own queries.
unsafe impl Send for Icd {}
unsafe impl Sync for Icd {}

static ICD: OnceLock<Option<Icd>> = OnceLock::new();
static SELF_TAG: u8 = 0;

/// The process's ICD, opened on first use.
fn icd() -> Option<&'static Icd> {
    ICD.get_or_init(open).as_ref()
}

/// A `DeviceDescription` of the first physical device the ICD reports, restricted to the
/// Vulkan 1.2 API version, features and extensions that `RedNaviMTL/rn_vk.c` actually enables
/// when it calls `vkCreateDevice`, so emitted SPIR-V never requires an unenabled extension or
/// feature (such as `VK_KHR_maintenance8`, `VK_KHR_shader_fma`, or `VK_KHR_shader_float_controls2`).
pub fn describe() -> Option<DeviceDescription> {
    let icd = icd()?;
    // SAFETY: the instance is live; enumeration is a physical-device-level query.
    let devices = unsafe { icd.instance.enumerate_physical_devices() }.ok()?;
    let device = devices.first().copied()?;
    // SAFETY: `device` was enumerated from `icd.instance`, and the instance was created with
    // apiVersion 1.3; querying at V1_2 matches rn_vk.c's Vulkan 1.2 device creation.
    let desc = unsafe { DeviceDescription::query(&icd.instance, device, ApiVersion::V1_2) }.ok()?;
    let enabled = rn_vk_enables(&desc);
    desc.with_enabled(&enabled).ok()
}

/// The exact feature/extension subset `RedNaviMTL/rn_vk.c` enables on its `VkDevice`
/// (intersected with what this physical device actually exposes).
fn rn_vk_enables(desc: &DeviceDescription) -> EnableSet {
    use VkFeature as F;
    let mut set = EnableSet::new();
    // Core 1.0 + Vulkan 1.2 features enabled by rn_vk.c (VkPhysicalDeviceFeatures +
    // VkPhysicalDeviceVulkan12Features).
    const WANT_FEATURES: &[VkFeature] = &[
        F::RobustBufferAccess,
        F::ShaderInt8,
        F::ShaderInt16,
        F::ShaderInt64,
        F::ShaderFloat16,
        F::StorageBuffer8BitAccess,
        F::UniformAndStorageBuffer8BitAccess,
        F::ShaderBufferInt64Atomics,
        F::ShaderSharedInt64Atomics,
        F::BufferDeviceAddress,
        F::ScalarBlockLayout,
        F::UniformBufferStandardLayout,
        F::VulkanMemoryModel,
        F::VulkanMemoryModelDeviceScope,
        F::VertexPipelineStoresAndAtomics,
        F::FragmentStoresAndAtomics,
        F::SampleRateShading,
        F::DualSrcBlend,
        F::IndependentBlend,
        F::ShaderClipDistance,
        F::ShaderOutputLayer,
        F::ShaderOutputViewportIndex,
        F::DrawIndirectFirstInstance,
        F::DepthClamp,
        F::FillModeNonSolid,
        F::ImageCubeArray,
        F::ShaderImageGatherExtended,
        F::SamplerAnisotropy,
        F::SamplerFilterMinmax,
        F::SamplerMirrorClampToEdge,
        F::ShaderStorageImageReadWithoutFormat,
        F::ShaderStorageImageWriteWithoutFormat,
        F::ShaderSubgroupExtendedTypes,
    ];
    for &f in WANT_FEATURES {
        if desc.features.contains(&f) {
            set.features.insert(f);
        }
    }
    if desc.extensions.contains(&VkExtension::ExtExternalMemoryHost) {
        set.extensions.insert(VkExtension::ExtExternalMemoryHost);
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
