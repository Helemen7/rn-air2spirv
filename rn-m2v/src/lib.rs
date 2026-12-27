//! External LGPL seam between the RedNavi Metal plug-in and metal2vulkan-runtime.
//! The BSD-3 plug-in loads this library; the translator and the runtime stay
//! outside the RedNavi tree.

mod abi;
mod slots;

use metal2vulkan_runtime::Instance;
use std::ffi::{c_char, CStr};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::OnceLock;

pub use abi::*;

pub(crate) fn write_err(err: *mut c_char, errlen: usize, msg: &str) {
    if err.is_null() || errlen == 0 {
        return;
    }
    let bytes = msg.as_bytes();
    let n = bytes.len().min(errlen - 1);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), err as *mut u8, n);
        *err.add(n) = 0;
    }
}

pub(crate) fn cstr<'a>(p: *const c_char) -> Result<&'a str, &'static str> {
    if p.is_null() {
        return Err("a required path is missing");
    }
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .map_err(|_| "a path is not UTF-8")
}

// RedNavi's global passthrough shim deliberately does not run in WindowServer.
// Use the upstream exclusive loader API instead. The runtime can tear devices
// down asynchronously, so the ICD must outlive even the last C device handle.
// Keep a single pin per plugin image and reject attempts to mix different ICDs.
fn direct_instance(loader: &str, icd: &str) -> Result<Instance, String> {
    static DRIVER: OnceLock<(PathBuf, libloading::Library)> = OnceLock::new();
    let path = Path::new(icd)
        .canonicalize()
        .map_err(|e| format!("ICD path: {e}"))?;
    if DRIVER.get().is_none() {
        let lib = unsafe { libloading::Library::new(&path) }.map_err(|e| format!("ICD: {e}"))?;
        let _ = DRIVER.set((path.clone(), lib));
    }
    let (loaded, lib) = DRIVER.get().ok_or("ICD unavailable")?;
    if loaded != &path {
        return Err("different ICD already active".into());
    }
    let get_proc =
        unsafe { lib.get::<ash::vk::PFN_vkGetInstanceProcAddr>(b"vk_icdGetInstanceProcAddr\0") }
            .map_err(|e| format!("ICD entry point: {e}"))?;
    unsafe { Instance::with_drivers(Some(Path::new(loader)), &[], &[*get_proc]) }
        .map_err(|e| format!("exclusive RADV instance: {e}"))
}

/// Open the consumer's Vulkan loader and ICD, then check every physical device
/// against the metal2vulkan-runtime floor. Query only: no VkDevice is created.
pub fn probe_floor(loader: &str, icd: &str) -> Result<String, String> {
    let instance = direct_instance(loader, icd)?;
    let devices = instance
        .physical_devices()
        .map_err(|e| format!("physical devices: {e}"))?;
    if devices.is_empty() {
        return Err("the runtime listed no Vulkan device".into());
    }
    let mut report = String::new();
    let mut met = 0usize;
    for (i, device) in devices.iter().enumerate() {
        match device.check() {
            Ok(_) => {
                met += 1;
                report.push_str(&format!(
                    "device {i}: meets the metal2vulkan-runtime floor\n"
                ));
            }
            Err(below) => {
                report.push_str(&format!("device {i}: {below}\n"));
            }
        }
    }
    if met == 0 {
        Err(report)
    } else {
        Ok(report)
    }
}

/// 0: at least one device meets the floor. err holds the report.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_probe_floor(
    loader: *const c_char,
    icd: *const c_char,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let result = cstr(loader)
        .map_err(str::to_string)
        .and_then(|loader| cstr(icd).map_err(str::to_string).map(|icd| (loader, icd)))
        .and_then(|(loader, icd)| probe_floor(loader, icd));
    match result {
        Ok(report) => {
            write_err(err, errlen, &report);
            0
        }
        Err(msg) => {
            write_err(err, errlen, &msg);
            1
        }
    }
}
