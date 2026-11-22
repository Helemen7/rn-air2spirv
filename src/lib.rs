//! The C interface of the AIR to SPIR-V translator for the RedNavi Metal plug-in.
//!
//! The plug-in (RedNaviMTL/rn_air.h) hands over one Metal function at a time: the AIR bitcode of
//! that function, the stage it belongs to and the constants it is specialised with. The answer is a
//! SPIR-V module with the entry point "main", and a plain description of what the module binds.
//!
//! The translation itself is the work of metal2vulkan (LGPL-3.0-or-later), a crate of its own that
//! this library drives. Nothing of the translator is copied here: the two live in separate trees and
//! this library is the seam between them.
//!
//! The module of a kernel carries the grid in its push constants: 48 bytes at offset 0 holding the
//! thread grid, the base of the threads, the base of the threadgroups and the threadgroup grid. The
//! resources of a vertex function are in descriptor set 0, those of a fragment function in set 1,
//! and the colour inputs of a fragment function in set 3; that is the layout the plug-in builds.

use metal2vulkan::meta::{parse_function_constants, TextureDimension};
use metal2vulkan::passes::{Stage, TransformOptions};
use metal2vulkan::reflect::{
    DescriptorLayout, KernelDispatch, ResourceAccess, ResourceKind, SamplerAddressMode,
    SamplerBorderColor, SamplerCoordinates, SamplerFilter, SamplerMipFilter, ShaderReflection,
    DEFAULT_DESCRIPTOR_LAYOUT,
};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

const RN_AIR_MAX_BINDINGS: usize = 64;

// The stages of RedNaviMTL/rn_air.h.
const RN_AIR_KERNEL: c_int = 0;
const RN_AIR_VERTEX: c_int = 1;
const RN_AIR_FRAGMENT: c_int = 2;

// The kinds of a resource of RedNaviMTL/rn_air.h.
const RN_AIR_BUFFER: u32 = 0;
const RN_AIR_TEXTURE: u32 = 1;
const RN_AIR_STORAGE_IMAGE: u32 = 2;
const RN_AIR_SAMPLER: u32 = 3;
const RN_AIR_STATIC_SAMPLER: u32 = 4;
const RN_AIR_NULL_TEXTURE: u32 = 5;
const RN_AIR_COLOR_INPUT: u32 = 6;
const RN_AIR_THREADGROUP_BUFFER: u32 = 7;

// The grid of a kernel is in 48 bytes of push constants (the translator's own size).
const KERNEL_DISPATCH_PUSH_CONSTANT_SIZE: u32 = 48;

// The threadgroup size of a kernel is in the specialisation constants 0, 1 and 2.
const KERNEL_LOCAL_SIZE_SPEC_IDS: [u32; 3] = [0, 1, 2];

/// One resource of the module: what it is, where it is bound and how it is read.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct rn_air_binding {
    pub metal_index: u32,
    pub binding: u32,
    pub writable: u32,
    pub kind: u32,
    pub dim: u32,
    pub min_filter: u32,
    pub mag_filter: u32,
    pub mip_filter: u32,
    pub address: [u32; 3],
    pub pixel_coords: u32,
    pub border: u32,
    pub lod_min: f32,
    pub lod_max: f32,
}

/// What the module binds, in the terms of the plug-in.
#[repr(C)]
pub struct rn_air_kernel_info {
    pub binding_count: u32,
    pub bindings: [rn_air_binding; RN_AIR_MAX_BINDINGS],
    pub local_size: [u32; 3],
    pub local_size_spec_ids: [u32; 3],
    pub dispatch_push_bytes: u32,
    pub set: u32,
    pub render_target_count: u32,
    pub render_target_locations: [u32; 8],
    pub uses_vertex_index: u32,
    pub uses_instance_index: u32,
}

/// A value of a function constant, given by its index or by its name.
#[repr(C)]
pub struct rn_air_const {
    pub index: i32,
    pub name: *const c_char,
    pub size: u32,
    pub data: *const c_void,
}

/// A dynamic [[threadgroup(index)]] byte length the application asked for (rn_air.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct rn_air_tg {
    pub index: u32,
    pub bytes: u32,
}

// The native translator keeps compilation state on the calling thread and
// every call has its own scratch directory. Bound the number of simultaneous
// cold compilations so WindowServer retains CPU time for compositing.
static ACTIVE_TRANSLATIONS: Mutex<usize> = Mutex::new(0);
static TRANSLATION_SLOT: Condvar = Condvar::new();

struct TranslationPermit;
impl TranslationPermit {
    fn acquire() -> Self {
        let parallel = std::env::var_os("RN_AIR_CACHE_ONLY").is_some()
            && std::env::var_os("RN_AIR_SERIAL_TRANSLATE").is_none();
        let limit = if parallel { 4 } else { 1 };
        let mut active = ACTIVE_TRANSLATIONS.lock().unwrap();
        while *active >= limit {
            active = TRANSLATION_SLOT.wait(active).unwrap();
        }
        *active += 1;
        Self
    }
}
impl Drop for TranslationPermit {
    fn drop(&mut self) {
        *ACTIVE_TRANSLATIONS.lock().unwrap() -= 1;
        TRANSLATION_SLOT.notify_one();
    }
}

/// Translate one Metal function into SPIR-V.
///
/// stage: 0 kernel, 1 vertex, 2 fragment. bitcode: the AIR bitcode of the function.
/// entry: the name of the function, for the error message. info: what the module binds.
/// spirv: the module, to be released with rn_air_free. err: the reason of a failure.
///
/// The tools of the translator (llvm-dis, spirv-val) are the ones the environment names, or the
/// ones next to this library: the plug-in points the environment at them before it loads us.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_stage(
    stage: c_int,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    rn_air_translate_stage_fc(
        stage, bitcode, bytes, entry, std::ptr::null(), 0, info, spirv, spirv_bytes, err, errlen,
    )
}

/// The same, for a function specialised with constants.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_stage_fc(
    stage: c_int,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const rn_air_const,
    nconsts: u32,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    translate_answer(
        stage, bitcode, bytes, entry, consts, nconsts, std::ptr::null(), 0, info, spirv,
        spirv_bytes, err, errlen,
    )
}

/// The same, for a function whose [[threadgroup(index)]] buffers the application sized with
/// setThreadgroupMemoryLength:atIndex: (rn_air.h).
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_stage_tg(
    stage: c_int,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const rn_air_const,
    nconsts: u32,
    tgs: *const rn_air_tg,
    ntgs: u32,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    translate_answer(
        stage, bitcode, bytes, entry, consts, nconsts, tgs, ntgs, info, spirv, spirv_bytes, err,
        errlen,
    )
}

unsafe fn translate_answer(
    stage: c_int,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const rn_air_const,
    nconsts: u32,
    tgs: *const rn_air_tg,
    ntgs: u32,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if info.is_null() || spirv.is_null() || spirv_bytes.is_null() {
        set_error(err, errlen, "the plug-in gave no place for the answer");
        return 1;
    }
    if ntgs != 0 && tgs.is_null() {
        set_error(err, errlen, "threadgroup lengths were given without their array");
        return 1;
    }
    let _permit = TranslationPermit::acquire();
    match translate(stage, bitcode, bytes, entry, consts, nconsts, tgs, ntgs) {
        Ok((spv, reflection, set, tg_lengths)) => {
            fill_info(info, &reflection, set, &tg_lengths);
            let mut words: Vec<u32> = Vec::with_capacity(spv.len() / 4);
            for chunk in spv.chunks(4) {
                let mut word = [0u8; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                words.push(u32::from_le_bytes(word));
            }
            let mut boxed = words.into_boxed_slice();
            let pointer = boxed.as_mut_ptr();
            let length = boxed.len();
            std::mem::forget(boxed);
            *spirv = pointer;
            *spirv_bytes = length * 4;
            0
        }
        Err(reason) => {
            set_error(err, errlen, &reason);
            1
        }
    }
}

/// Release a module of rn_air_translate_stage.
#[no_mangle]
pub unsafe extern "C" fn rn_air_free(spirv: *mut u32, bytes: usize) {
    if spirv.is_null() {
        return;
    }
    let words = bytes / 4;
    drop(Box::from_raw(std::slice::from_raw_parts_mut(spirv, words)));
}

#[no_mangle]
pub extern "C" fn rn_air_cache_only_supported() -> c_int {
    1
}

unsafe fn translate(
    stage: c_int,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const rn_air_const,
    nconsts: u32,
    tgs: *const rn_air_tg,
    ntgs: u32,
) -> Result<(Vec<u8>, ShaderReflection, u32, Vec<(u32, u32)>), String> {
    let stage = match stage {
        RN_AIR_KERNEL => Stage::Kernel,
        RN_AIR_VERTEX => Stage::Vertex,
        RN_AIR_FRAGMENT => Stage::Fragment,
        other => return Err(format!("unknown stage {other}")),
    };
    if bitcode.is_null() || bytes == 0 {
        return Err("the function has no bitcode".to_string());
    }
    let name = if entry.is_null() {
        String::new()
    } else {
        CStr::from_ptr(entry).to_string_lossy().into_owned()
    };
    let code = std::slice::from_raw_parts(bitcode as *const u8, bytes);
    let scratch = scratch_dir()?;
    // The resources of a fragment function are in set 1, those of a vertex function or a kernel in
    // set 0; the colour inputs keep the set 3 of the translator.
    let set: u32 = if stage == Stage::Fragment { 1 } else { 0 };
    let tg_lengths: Vec<(u32, u32)> = if ntgs == 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(tgs, ntgs as usize)
            .iter()
            .map(|tg| (tg.index, tg.bytes))
            .collect()
    };

    // The translation of one function, from a file that holds either its bitcode or its text.
    let translate_from = |source: &str| -> Result<(Vec<u8>, ShaderReflection), String> {
        let mut options = make_options(stage, set);
        for &(index, length) in &tg_lengths {
            options = options
                .with_threadgroup_memory_length(index, length)
                .map_err(|why| format!("{name}: {why}"))?;
        }
        if nconsts == 0 {
            metal2vulkan::translate_reflected_with_options(source, stage, &scratch, options)
        } else {
            let (sanitized, _layout) =
                metal2vulkan::tools::air_to_sanitized_ll_with_datalayout(source, &scratch)?;
            let declared = parse_function_constants(&sanitized);
            let mut values: Vec<(u32, Vec<u8>)> = Vec::with_capacity(nconsts as usize);
            for index in 0..nconsts as usize {
                let constant = &*consts.add(index);
                let number = if constant.index >= 0 {
                    constant.index as u32
                } else {
                    let wanted = if constant.name.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(constant.name).to_string_lossy().into_owned()
                    };
                    match declared
                        .iter()
                        .find(|c| c.name == wanted || demangled(&c.name) == Some(wanted.as_str()))
                    {
                        Some(found) => found.index,
                        None => {
                            let mut names: Vec<&str> =
                                declared.iter().map(|c| c.name.as_str()).collect();
                            names.sort_unstable();
                            return Err(format!(
                                "{name}: no function constant named {wanted} (the module declares {})",
                                names.join(", ")
                            ));
                        }
                    }
                };
                if constant.data.is_null() {
                    return Err(format!("{name}: a function constant has no value"));
                }
                let value =
                    std::slice::from_raw_parts(constant.data as *const u8, constant.size as usize)
                        .to_vec();
                values.push((number, value));
            }
            metal2vulkan::translate_sanitized_native_specialized_reflected_with_options(
                &sanitized, stage, &scratch, options, &values,
            )
        }
    };

    let from_cache = || {
        let cached = cached_text(code);
        if !cached.is_file() {
            return Err(format!("{name}: missing cached AIR text ({})", cached.display()));
        }
        translate_from(&cached.to_string_lossy())
    };
    let result = if std::env::var_os("RN_AIR_CACHE_ONLY").is_some() {
        // Sandboxed callers use the prepared text directly. The native
        // translator can specialize it without an external disassembler.
        from_cache()
    } else {
        let module = scratch.join("function.air");
        match std::fs::write(&module, code) {
            Ok(()) => translate_from(&module.to_string_lossy()).or_else(|first| {
                from_cache().map_err(|second| format!("{first}; as cached text: {second}"))
            }),
            Err(error) => Err(format!("write the module of {name}: {error}")),
        }
    };
    let _ = std::fs::remove_dir_all(&scratch);
    let (spv, reflection) = result?;
    Ok((spv, reflection, set, tg_lengths))
}


// The options of a translation: the resources of a fragment function are in set 1, those of a vertex function or a kernel in set 0, and the grid of a kernel is written by
// the caller at every dispatch, in push constants.
fn make_options(stage: Stage, set: u32) -> TransformOptions {
    let mut options = TransformOptions::default();
    options.descriptor_layout = DescriptorLayout {
        set,
        ..DEFAULT_DESCRIPTOR_LAYOUT
    };
    if stage == Stage::Kernel {
        options.kernel_dispatch = Some(KernelDispatch::ThreadsDynamic { offset: 0 });
    }
    options
}

// The name a function constant carries in the AIR module is a C++ symbol ("_Z10fc_generic"), while Metal names the constant without the mangling
// ("fc_generic"). A name is therefore matched against the symbol and against the name the symbol carries.
fn demangled(base: &str) -> Option<&str> {
    let rest = base.strip_prefix("_Z")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let length: usize = digits.parse().ok()?;
    rest.get(digits.len()..)?.get(..length)
}

// The file of the text of a function in the cache of texts: the name is the hash of its bitcode (the same hash as in RedNaviMTL/rn_air.c).
fn cached_text(code: &[u8]) -> PathBuf {
    let mut hash: u64 = 14695981039346656037;
    for byte in code {
        hash = (hash ^ (*byte as u64)).wrapping_mul(1099511628211);
    }
    let directory = std::env::var_os("RN_AIR_LL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Users/Shared/rednavi-air-cache/ll"));
    directory.join(format!("{hash:016x}.ll"))
}

unsafe fn fill_info(
    info: *mut rn_air_kernel_info,
    reflection: &ShaderReflection,
    set: u32,
    tg_lengths: &[(u32, u32)],
) {
    let out = &mut *info;
    out.binding_count = 0;
    out.local_size = [0; 3];
    out.local_size_spec_ids = KERNEL_LOCAL_SIZE_SPEC_IDS;
    out.dispatch_push_bytes = 0;
    out.set = set;
    out.render_target_count = 0;
    out.render_target_locations = [0; 8];
    out.uses_vertex_index = 0;
    out.uses_instance_index = 0;

    if let Some(local) = reflection.local_size {
        out.local_size = local;
    }
    if let Some(dispatch) = reflection.kernel_dispatch {
        if dispatch.push_constant_range().is_some() {
            out.dispatch_push_bytes = KERNEL_DISPATCH_PUSH_CONSTANT_SIZE;
        }
    }
    for target in reflection.render_targets.iter() {
        if out.render_target_count as usize >= out.render_target_locations.len() {
            break;
        }
        out.render_target_locations[out.render_target_count as usize] = target.location;
        out.render_target_count += 1;
    }
    if let Some(builtins) = reflection.vertex_builtins {
        out.uses_vertex_index = builtins.uses_vertex_index as u32;
        out.uses_instance_index = builtins.uses_instance_index as u32;
    }
    for resource in reflection.bindings.iter() {
        if out.binding_count as usize >= RN_AIR_MAX_BINDINGS {
            break;
        }
        let kind = match resource.kind {
            ResourceKind::Buffer => RN_AIR_BUFFER,
            ResourceKind::Texture | ResourceKind::TextureArray => RN_AIR_TEXTURE,
            ResourceKind::StorageImage => RN_AIR_STORAGE_IMAGE,
            ResourceKind::Sampler | ResourceKind::SynthesizedReadSampler => RN_AIR_SAMPLER,
            ResourceKind::StaticSampler => RN_AIR_STATIC_SAMPLER,
            ResourceKind::ColorInput => RN_AIR_COLOR_INPUT,
            ResourceKind::ThreadgroupBuffer => RN_AIR_THREADGROUP_BUFFER,
            ResourceKind::SynthesizedNullTexture => RN_AIR_NULL_TEXTURE,
            _ => continue,
        };
        // A threadgroup buffer has no descriptor: it is workgroup memory, not a resource of a set.
        let binding = match resource.descriptor {
            Some(descriptor) => descriptor.binding,
            None if kind == RN_AIR_THREADGROUP_BUFFER => 0,
            None => continue,
        };
        let writable = match resource.access {
            Some(ResourceAccess::WriteOnly) | Some(ResourceAccess::ReadWrite) => 1,
            _ => 0,
        };
        let mut slot = rn_air_binding::default();
        slot.metal_index = resource.metal_index;
        slot.binding = binding;
        slot.writable = writable;
        slot.kind = kind;
        if let Some(shape) = resource.texture_shape {
            slot.dim = match shape.dimension {
                TextureDimension::D1 => 0,
                TextureDimension::D2 => 1,
                TextureDimension::D3 => 2,
                TextureDimension::Cube => 3,
                TextureDimension::Buffer => 4,
            };
            if shape.arrayed {
                slot.dim |= 8;
            }
        }
        if kind == RN_AIR_THREADGROUP_BUFFER {
            // dim is the byte length the module was built for; 0 when the default sizing was used.
            slot.dim = tg_lengths
                .iter()
                .find(|(index, _)| *index == resource.metal_index)
                .map(|(_, bytes)| *bytes)
                .unwrap_or(0);
        }
        if let Some(sampler) = resource.static_sampler {
            slot.min_filter = match sampler.min_filter {
                SamplerFilter::Nearest => 0,
                SamplerFilter::Linear => 1,
                SamplerFilter::Bicubic => 2,
            };
            slot.mag_filter = match sampler.mag_filter {
                SamplerFilter::Nearest => 0,
                SamplerFilter::Linear => 1,
                SamplerFilter::Bicubic => 2,
            };
            slot.mip_filter = match sampler.mip_filter {
                SamplerMipFilter::None => 0,
                SamplerMipFilter::Nearest => 1,
                SamplerMipFilter::Linear => 2,
            };
            slot.address = [
                address_mode(sampler.address_mode_s),
                address_mode(sampler.address_mode_t),
                address_mode(sampler.address_mode_r),
            ];
            slot.pixel_coords = match sampler.coordinates {
                SamplerCoordinates::Normalized => 0,
                SamplerCoordinates::Pixel => 1,
            };
            slot.border = match sampler.border_color {
                SamplerBorderColor::TransparentBlack => 0,
                SamplerBorderColor::OpaqueBlack => 1,
                SamplerBorderColor::OpaqueWhite => 2,
            };
            slot.lod_min = sampler.lod_min_clamp;
            slot.lod_max = sampler.lod_max_clamp;
        }
        out.bindings[out.binding_count as usize] = slot;
        out.binding_count += 1;
    }
}

fn address_mode(mode: SamplerAddressMode) -> u32 {
    match mode {
        SamplerAddressMode::ClampToZero => 0,
        SamplerAddressMode::ClampToEdge => 1,
        SamplerAddressMode::Repeat => 2,
        SamplerAddressMode::MirroredRepeat => 3,
        SamplerAddressMode::ClampToBorder => 4,
    }
}

fn scratch_dir() -> Result<PathBuf, String> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "rn-air2spirv-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("create the scratch directory: {error}"))?;
    Ok(directory)
}

unsafe fn set_error(err: *mut c_char, errlen: usize, message: &str) {
    if err.is_null() || errlen == 0 {
        return;
    }
    let bytes = message.as_bytes();
    let length = bytes.len().min(errlen - 1);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), err as *mut u8, length);
    *err.add(length) = 0;
}
