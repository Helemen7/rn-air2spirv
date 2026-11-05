//! C interface between the RedNavi Metal plug-in and metal2vulkan (the interface is `RedNaviMTL/rn_air.h` in the RedNavi repository).
//! One function of a metallib goes in as LLVM bitcode, a validated SPIR-V module for a compute pipeline comes out, with the list of its buffer bindings.
//! Kernels are translated with `KernelDispatch::Workgroups`: Metal's `dispatchThreadgroups:` always covers whole threadgroups, so one pipeline with a fixed local size
//! (specialization constants 0, 1, 2) is enough and the module has no dispatch-region push constants.

use metal2vulkan::passes::{Stage, TransformOptions};
use metal2vulkan::reflect::{KernelDispatch, ResourceAccess, ResourceKind};
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicU64, Ordering};

pub const RN_AIR_MAX_BINDINGS: usize = 32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RnAirBinding {
    pub metal_index: u32,
    pub binding: u32,
    pub writable: u32,
    /// 0 buffer, 1 sampled texture, 2 storage image, 3 sampler.
    pub kind: u32,
    /// For textures: 0 = 1D, 1 = 2D, 2 = 3D, 3 = cube, 4 = buffer; arrayed textures add 8. 0 for the rest.
    pub dim: u32,
}

#[repr(C)]
pub struct RnAirKernelInfo {
    pub binding_count: u32,
    pub bindings: [RnAirBinding; RN_AIR_MAX_BINDINGS],
    pub local_size: [u32; 3],
    pub local_size_spec_ids: [u32; 3],
}

static SCRATCH: AtomicU64 = AtomicU64::new(0);

fn put_err(err: *mut c_char, errlen: usize, msg: &str) {
    if err.is_null() || errlen == 0 {
        return;
    }
    let n = msg.len().min(errlen - 1);
    unsafe {
        std::ptr::copy_nonoverlapping(msg.as_ptr(), err as *mut u8, n);
        *err.add(n) = 0;
    }
}

fn translate(bitcode: &[u8]) -> Result<(Vec<u8>, metal2vulkan::reflect::ShaderReflection), String> {
    let dir = std::env::temp_dir().join(format!("rn_air2spirv-{}-{}", std::process::id(), SCRATCH.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).map_err(|e| format!("scratch directory: {e}"))?;
    let path = dir.join("in.air");
    let result = std::fs::write(&path, bitcode).map_err(|e| format!("scratch file: {e}")).and_then(|_| {
        let options = TransformOptions::default().with_kernel_dispatch(KernelDispatch::Workgroups)?;
        metal2vulkan::translate_reflected_with_options(path.to_str().ok_or("scratch path")?, Stage::Kernel, &dir, options)
    });
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Returns 0 on success; otherwise a one-line reason in `err`. On success `*spirv` points to `*spirv_bytes` bytes, to be released with `rn_air_free`.
///
/// # Safety
/// The pointers must be valid as described in rn_air.h.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    info: *mut RnAirKernelInfo,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let outcome = std::panic::catch_unwind(|| -> Result<(Vec<u8>, RnAirKernelInfo), String> {
        if bitcode.is_null() || bytes == 0 {
            return Err("empty bitcode".into());
        }
        let data = std::slice::from_raw_parts(bitcode as *const u8, bytes);
        let (spv, reflection) = translate(data)?;
        if let Some(p) = std::env::var_os("RN_AIR_DEBUG_SPV") { let _ = std::fs::write(p, &spv); }
        if spv.len() % 4 != 0 {
            return Err("SPIR-V of a size that is not a whole number of words".into());
        }
        let mut out = RnAirKernelInfo { binding_count: 0, bindings: [RnAirBinding::default(); RN_AIR_MAX_BINDINGS], local_size: reflection.local_size.unwrap_or([1, 1, 1]), local_size_spec_ids: metal2vulkan::reflect::KERNEL_LOCAL_SIZE_SPEC_IDS };
        for b in &reflection.bindings {
            if std::env::var_os("RN_AIR_DEBUG").is_some() { eprintln!("binding {:?} idx {} desc {:?} access {:?} shape {:?}", b.kind, b.metal_index, b.descriptor, b.access, b.texture_shape); }
            match b.kind {
                ResourceKind::Buffer => {
                    let d = b.descriptor.ok_or("a buffer without a descriptor")?;
                    if d.set != 0 || d.count != 1 {
                        return Err(format!("buffer {} is in set {} with count {}: not supported", b.metal_index, d.set, d.count));
                    }
                    let i = out.binding_count as usize;
                    if i >= RN_AIR_MAX_BINDINGS {
                        return Err("too many buffers".into());
                    }
                    out.bindings[i] = RnAirBinding { metal_index: b.metal_index, binding: d.binding, writable: u32::from(b.access != Some(ResourceAccess::ReadOnly)), kind: 0, dim: 0 };
                    out.binding_count += 1;
                }
                ResourceKind::Texture | ResourceKind::StorageImage | ResourceKind::Sampler | ResourceKind::StaticSampler => {
                    let d = b.descriptor.ok_or("a texture or sampler without a descriptor")?;
                    if d.set != 0 || d.count != 1 {
                        return Err(format!("resource {} is in set {} with count {}: not supported", b.metal_index, d.set, d.count));
                    }
                    let i = out.binding_count as usize;
                    if i >= RN_AIR_MAX_BINDINGS {
                        return Err("too many resources".into());
                    }
                    let (kind, dim) = match b.kind {
                        ResourceKind::Texture | ResourceKind::StorageImage => {
                            let sh = b.texture_shape.ok_or("a texture without a shape")?;
                            if sh.multisampled {
                                return Err("multisampled textures are not supported yet".into());
                            }
                            let dim = match sh.dimension {
                                metal2vulkan::meta::TextureDimension::D1 => 0,
                                metal2vulkan::meta::TextureDimension::D2 => 1,
                                metal2vulkan::meta::TextureDimension::D3 => 2,
                                metal2vulkan::meta::TextureDimension::Cube => 3,
                                metal2vulkan::meta::TextureDimension::Buffer => 4,
                            } + if sh.arrayed { 8 } else { 0 };
                            (if b.kind == ResourceKind::StorageImage { 2 } else { 1 }, dim)
                        }
                        ResourceKind::StaticSampler => return Err("sampler declared in the shader (constexpr sampler) is not supported yet".into()),
                        _ => (3, 0),
                    };
                    out.bindings[i] = RnAirBinding { metal_index: b.metal_index, binding: d.binding, writable: u32::from(b.access != Some(ResourceAccess::ReadOnly) && b.access != Some(ResourceAccess::Sampled)), kind, dim };
                    out.binding_count += 1;
                }
                ResourceKind::KernelStageInput => {}
                other => return Err(format!("resource kind {other:?} (index {}) is not supported yet", b.metal_index)),
            }
        }
        let _ = entry;
        Ok((spv, out))
    });
    match outcome {
        Ok(Ok((spv, out))) => {
            let words: Vec<u32> = spv.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            let boxed = words.into_boxed_slice();
            let n = boxed.len() * 4;
            if !info.is_null() {
                *info = out;
            }
            *spirv_bytes = n;
            *spirv = Box::into_raw(boxed) as *mut u32;
            0
        }
        Ok(Err(e)) => {
            put_err(err, errlen, &e);
            1
        }
        Err(_) => {
            put_err(err, errlen, "the translator panicked");
            2
        }
    }
}

/// # Safety
/// `spirv` and `bytes` must be what `rn_air_translate` returned.
#[no_mangle]
pub unsafe extern "C" fn rn_air_free(spirv: *mut u32, bytes: usize) {
    if !spirv.is_null() {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(spirv, bytes / 4)));
    }
}

#[allow(dead_code)]
fn _entry_doc(_: &CStr) {}
