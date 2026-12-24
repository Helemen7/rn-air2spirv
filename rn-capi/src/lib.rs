//! C interface between the RedNavi Metal plug-in and metal2vulkan (the interface is `RedNaviMTL/rn_air.h` in the RedNavi repository).
//! One function of a metallib goes in as LLVM bitcode, a validated SPIR-V module for a compute pipeline comes out, with the list of its buffer bindings.
//! Kernels are translated with `KernelDispatch::ThreadsDynamic { offset: 0 }`: the threadgroup size is the specialization constants 0, 1, 2 and the grid comes in 48 bytes of push
//! constants, so one module serves any threadgroup size and any grid (the caller splits the grid into regions, as `KernelDispatch::plan` does). The default `Workgroups` mode
//! bakes a fixed local size into the module, which is wrong for a Metal app that picks its own threadsPerThreadgroup.

use metal2vulkan::passes::{Stage, TransformOptions};
use metal2vulkan::reflect::{KernelDispatch, ResourceAccess, ResourceKind};
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicU64, Ordering};

mod argbuf;
mod bufarray;
mod llvmc;
mod reduce;
mod stitch;

pub const RN_AIR_MAX_BINDINGS: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RnAirBinding {
    pub metal_index: u32,
    pub binding: u32,
    pub writable: u32,
    /// 0 buffer, 1 sampled texture, 2 storage image, 3 sampler set by the app, 4 sampler written in the shader (or one the translator adds to read a texture), 5 a texture the translator adds for a variant where the real one is absent (bind any texture of that dimension), 6 a colour input (framebuffer fetch), 7 a threadgroup buffer ([[threadgroup(n)]]: metal_index is n, there is no descriptor; `dim` is the byte length the module was built for, 0 when the translator chose one).
    pub kind: u32,
    /// For textures: 0 = 1D, 1 = 2D, 2 = 3D, 3 = cube, 4 = buffer; arrayed textures add 8. 0 for the rest.
    pub dim: u32,
    /// For kind 4 (a sampler written in the shader): filters 0 nearest, 1 linear (bicubic is reported as linear); mip filter 0 none, 1 nearest, 2 linear; address modes 0 clamp to zero,
    /// 1 clamp to edge, 2 repeat, 3 mirrored repeat, 4 clamp to border; pixel_coords 1 when the coordinates are unnormalized; border 0 transparent black, 1 opaque black, 2 opaque white.
    pub min_filter: u32,
    pub mag_filter: u32,
    pub mip_filter: u32,
    pub address: [u32; 3],
    pub pixel_coords: u32,
    pub border: u32,
    pub lod_min: f32,
    pub lod_max: f32,
    /// An array of textures (`array<texture2d<float>, N>` at `[[texture(n)]]`): one entry per element, `metal_index` n + `array_element`, all with the same `binding`, which holds
    /// `array_count` descriptors. 0 for the rest.
    pub array_element: u32,
    pub array_count: u32,
}

#[repr(C)]
pub struct RnAirKernelInfo {
    pub binding_count: u32,
    pub bindings: [RnAirBinding; RN_AIR_MAX_BINDINGS],
    pub local_size: [u32; 3],
    pub local_size_spec_ids: [u32; 3],
    /// Bytes of push constants (at offset 0) every dispatch must write: the thread grid, thread base, threadgroup base and threadgroup grid, 4 x u32[3] (0: none).
    pub dispatch_push_bytes: u32,
    /// Vertex and fragment stages: the descriptor set of the module (vertex 0, fragment 1: the two stages of a pipeline share one namespace of binding numbers).
    pub set: u32,
    /// Fragment stage: the colour attachments it writes (locations), at most 8.
    pub render_target_count: u32,
    pub render_target_locations: [u32; 8],
    /// Vertex stage: the shader reads the vertex and instance index builtins.
    pub uses_vertex_index: u32,
    pub uses_instance_index: u32,
}

/// The byte length of one threadgroup buffer (`setThreadgroupMemoryLength:atIndex:`), for `rn_air_translate_stage_tg`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RnAirThreadgroupLength {
    pub index: u32,
    pub bytes: u32,
}

pub const STAGE_KERNEL: u32 = 0;
pub const STAGE_VERTEX: u32 = 1;
pub const STAGE_FRAGMENT: u32 = 2;
pub const FRAGMENT_SET: u32 = 1;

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

/// The translator infers a storage image's format from the texel type (a float4 write becomes R32f), but the Metal texture it is bound to has the format the app chose. The
/// shader is relaxed to "unknown format" with StorageImageWriteWithoutFormat, which RADV supports; a module that uses image atomics keeps its formats (they must be R32).
fn relax_storage_formats(spv: &mut Vec<u8>) {
    let mut w: Vec<u32> = spv.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let (mut i, mut atomics, mut changed, mut last_cap) = (5usize, false, false, None);
    // The capabilities the module declares, and whether it reads (OpImageRead, 98) or writes (OpImageWrite, 99) an image: a relaxed image needs the matching "without format" one.
    let (mut declared, mut reads) = (Vec::<u32>::new(), false);
    while i < w.len() {
        let (op, n) = (w[i] & 0xffff, (w[i] >> 16) as usize);
        if n == 0 || i + n > w.len() {
            return;
        }
        match op {
            60 => atomics = true,
            17 => {
                last_cap = Some(i + n);
                declared.push(w[i + 1]);
            }
            98 => reads = true,
            _ => {}
        }
        i += n;
    }
    if atomics {
        return;
    }
    i = 5;
    while i < w.len() {
        let (op, n) = (w[i] & 0xffff, (w[i] >> 16) as usize);
        if op == 25 && n >= 9 && w[i + 7] == 2 && w[i + 8] != 0 {
            w[i + 8] = 0;
            changed = true;
        }
        i += n;
    }
    if changed {
        if let Some(at) = last_cap {
            // StorageImageWriteWithoutFormat (56), and StorageImageReadWithoutFormat (55) when the module reads an image: the validator refuses a read of a formatless image without it.
            let mut add = Vec::new();
            for cap in [56u32, 55] {
                if (cap == 56 || reads) && !declared.contains(&cap) {
                    add.extend([(2u32 << 16) | 17, cap]);
                }
            }
            w.splice(at..at, add);
        }
        *spv = w.iter().flat_map(|x| x.to_le_bytes()).collect();
    }
}

/// Device atomics that PCIe cannot carry, rewritten as compare-and-swap loops. The plug-in keeps Metal buffers in host memory, and an atomic on host memory leaves the GPU as a PCIe
/// AtomicOp, which knows only FetchAdd, Swap and CAS: min, max, and, or, xor (and sub, to be safe) on a buffer did nothing (measured 2026-11-23 on the RX 7800 XT with the kext
/// enabling AtomicOps; add, exchange and compare-exchange worked). Each call of `air.atomic.global.<op>.<s|u>.i32` becomes a call of an internal function with the same
/// parameters: a plain load of the old value, the new value computed, nothing done when it equals the old one (min, max, and, or: the memory already holds the result), else
/// `air.atomic.global.cmpxchg.weak.i32` until the value it found is the one the new value was computed from. The function is inlined. Threadgroup atomics are left alone.
/// RN_AIR_NO_CAS_ATOMICS=1 turns it off.
fn lower_pcie_atomics(text: String) -> Result<String, String> {
    const OPS: [(&str, &str); 12] = [
        ("max.s", "%c = icmp sgt i32 %old, %v\n  %new = select i1 %c, i32 %old, i32 %v"),
        ("max.u", "%c = icmp ugt i32 %old, %v\n  %new = select i1 %c, i32 %old, i32 %v"),
        ("min.s", "%c = icmp slt i32 %old, %v\n  %new = select i1 %c, i32 %old, i32 %v"),
        ("min.u", "%c = icmp ult i32 %old, %v\n  %new = select i1 %c, i32 %old, i32 %v"),
        ("and.s", "%new = and i32 %old, %v"),
        ("and.u", "%new = and i32 %old, %v"),
        ("or.s", "%new = or i32 %old, %v"),
        ("or.u", "%new = or i32 %old, %v"),
        ("xor.s", "%new = xor i32 %old, %v"),
        ("xor.u", "%new = xor i32 %old, %v"),
        ("sub.s", "%new = sub i32 %old, %v"),
        ("sub.u", "%new = sub i32 %old, %v"),
    ];
    if !text.contains("@air.atomic.global.") || std::env::var_os("RN_AIR_NO_CAS_ATOMICS").map_or(false, |v| v == "1") {
        return Ok(text);
    }
    let used: Vec<&(&str, &str)> = OPS.iter().filter(|(op, _)| text.contains(&format!("@air.atomic.global.{op}.i32("))).collect();
    if used.is_empty() {
        return Ok(text);
    }
    let Some(l) = llvmc::llvm() else { return Ok(text) };
    let mut out = String::with_capacity(text.len() + 2048);
    let mut have_cmpxchg = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("declare ") && used.iter().any(|(op, _)| t.contains(&format!("@air.atomic.global.{op}.i32("))) {
            continue;                                   // replaced by the definitions below
        }
        if t.starts_with("declare ") && t.contains("@air.atomic.global.cmpxchg.weak.i32(") {
            have_cmpxchg = true;
        }
        let mut l2 = line.to_string();
        for (op, _) in &used {
            l2 = l2.replace(&format!("@air.atomic.global.{op}.i32("), &format!("@rn.cas.{op}.i32("));
        }
        out.push_str(&l2);
        out.push('\n');
    }
    if !have_cmpxchg {
        out.push_str("\ndeclare i32 @air.atomic.global.cmpxchg.weak.i32(ptr addrspace(1) nocapture, ptr nocapture, i32, i32, i32, i32, i1)\n");
    }
    for (op, body) in &used {
        out.push_str(&format!(
            "\ndefine internal i32 @rn.cas.{op}.i32(ptr addrspace(1) %p, i32 %v, i32 %order, i32 %scope, i1 %vol) alwaysinline {{\n\
entry:\n  %e = alloca i32, align 4\n  %init = load volatile i32, ptr addrspace(1) %p, align 4\n  br label %loop\n\
loop:\n  %old = phi i32 [ %init, %entry ], [ %seen, %cas ]\n  {body}\n  %same = icmp eq i32 %new, %old\n  br i1 %same, label %done, label %cas\n\
cas:\n  store i32 %old, ptr %e, align 4\n  %r = call i32 @air.atomic.global.cmpxchg.weak.i32(ptr addrspace(1) %p, ptr %e, i32 %new, i32 0, i32 0, i32 2, i1 true)\n\
  %seen = load i32, ptr %e, align 4\n  %ok = icmp eq i32 %seen, %old\n  br i1 %ok, label %done, label %loop\n\
done:\n  ret i32 %old\n}}\n"
        ));
    }
    let mut ctx = llvmc::Ctx::new(l);
    let m = ctx.parse_text(&out, "pcie-atomics")?;
    ctx.run_passes(m, "cgscc(inline),globaldce")?;
    Ok(ctx.print(m))
}

/// True when the bytes are LLVM bitcode (raw, or in the 0x0B17C0DE wrapper of a metallib); anything else is taken as LLVM text (a stitched kernel the plug-in had built by `rn_air_stitch`).
fn is_bitcode(b: &[u8]) -> bool {
    b.len() >= 4 && (b[..4] == [b'B', b'C', 0xC0, 0xDE] || b[..4] == [0xDE, 0xC0, 0x17, 0x0B])
}

fn translate(bitcode: &[u8], entry: &str, stage: u32, samples: u32, tgs: &[RnAirThreadgroupLength], by_index: &[(u32, Vec<u8>)], by_name: &[(String, Vec<u8>)]) -> Result<(Vec<u8>, metal2vulkan::reflect::ShaderReflection), String> {
    let dir = std::env::temp_dir().join(format!("rn_air2spirv-{}-{}", std::process::id(), SCRATCH.fetch_add(1, Ordering::Relaxed)));
    // The translator's default is one big runtime array of images and a table of indices (the NVK runtime's model); the documented ABI of one descriptor per Metal texture is what
    // a Vulkan pipeline layout can state, so the default is turned off here (once, before any thread runs a translation). When SPIRV-Tools loads in this process, modules are
    // validated here (stage_impl) and the translator's own run of spirv-val is turned off: a sandboxed caller cannot start it, and the plug-in does not ship it.
    static ABI: std::sync::Once = std::sync::Once::new();
    ABI.call_once(|| {
        std::env::set_var("NVMTL_NO_BINDLESS_ALL", "1");
        if llvmc::spirv_tools().is_some() {
            std::env::set_var("METAL2VULKAN_NO_VALIDATE", "1");
        }
    });
    let options = match stage {
        STAGE_KERNEL => {
            let mut o = TransformOptions::default().with_kernel_dispatch(KernelDispatch::ThreadsDynamic { offset: 0 })?;
            for t in tgs {
                o = o.with_threadgroup_memory_length(t.index, t.bytes)?;
            }
            o
        }
        // the vertex and fragment modules of a pipeline are translated apart and both default to set 0: the fragment gets set 1 (sets 2 and 3 are the translator's own)
        // air.get_num_samples needs the pipeline's raster sample count: the plug-in passes it in the stage word (rn_air_raster_samples_supported); without it, one sample
        STAGE_FRAGMENT => {
            let mut o = TransformOptions::default().with_descriptor_layout(metal2vulkan::reflect::DescriptorLayout { set: FRAGMENT_SET, ..metal2vulkan::reflect::DEFAULT_DESCRIPTOR_LAYOUT }).map_err(|e| format!("{e:?}"))?;
            o.raster_sample_count = Some(if matches!(samples, 1 | 2 | 4 | 8 | 16 | 32 | 64) { samples } else { 1 });
            o
        }
        _ => TransformOptions::default(),
    };
    let st = match stage {
        STAGE_VERTEX => Stage::Vertex,
        STAGE_FRAGMENT => Stage::Fragment,
        _ => Stage::Kernel,
    };
    // LLVM text, by the first way that works: the text itself (a stitched kernel); RN_AIR_CACHE_ONLY=1, a prepared file $RN_AIR_LL_DIR/<entry>.ll made beforehand with llvm-dis;
    // LLVM in this process (llvmc.rs). Only when none applies is the bitcode written to a scratch file for the translator's own run of llvm-dis.
    let text: Option<String> = if !is_bitcode(bitcode) {
        Some(String::from_utf8(bitcode.to_vec()).map_err(|_| "the function is neither LLVM bitcode nor LLVM text")?)
    } else if std::env::var_os("RN_AIR_CACHE_ONLY").map_or(false, |v| v == "1") {
        let ll_dir = std::env::var_os("RN_AIR_LL_DIR").ok_or("RN_AIR_CACHE_ONLY is set but RN_AIR_LL_DIR is not")?;
        if entry.is_empty() || entry.contains('/') || entry.starts_with('.') {
            return Err(format!("entry name {entry:?} cannot name a prepared text file"));
        }
        let p = std::path::Path::new(&ll_dir).join(format!("{entry}.ll"));
        Some(std::fs::read_to_string(&p).map_err(|e| format!("no prepared text {} (RN_AIR_CACHE_ONLY=1): {e}", p.display()))?)
    } else {
        match llvmc::bitcode_to_text(bitcode) {
            Some(r) => Some(r?),
            None => None,
        }
    };
    if let Some(text) = text {
        let text = lower_pcie_atomics(text)?;
        // the directory is not made: with validation in this process the translator writes nothing there
        return metal2vulkan::translate_text_reflected_specialized(&text, st, &dir, options, by_index, by_name, Some(&reduce::reduce));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("scratch directory: {e}"))?;
    let path = dir.join("in.air");
    let result = std::fs::write(&path, bitcode)
        .map_err(|e| format!("scratch file: {e}"))
        .and_then(|_| metal2vulkan::translate_reflected_specialized(path.to_str().ok_or("scratch path")?, st, &dir, options, by_index, by_name));
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Present in builds that take a fragment function's raster sample count in bits 8 and up of the stage argument (for air.get_num_samples); the caller looks this symbol up first.
#[no_mangle]
pub extern "C" fn rn_air_raster_samples_supported() -> i32 {
    1
}

/// Present in builds that read prepared LLVM text (`RN_AIR_CACHE_ONLY=1`, `RN_AIR_LL_DIR`); the caller looks this symbol up before it turns that mode on.
#[no_mangle]
pub extern "C" fn rn_air_cache_only_supported() -> i32 {
    1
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
    rn_air_translate_stage(STAGE_KERNEL, bitcode, bytes, entry, info, spirv, spirv_bytes, err, errlen)
}

/// The same for a stage: 0 kernel, 1 vertex, 2 fragment.
///
/// # Safety
/// The pointers must be valid as described in rn_air.h.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_stage(
    stage: u32,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    info: *mut RnAirKernelInfo,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    stage_impl(stage, bitcode, bytes, entry, &(Vec::new(), Vec::new()), &[], info, spirv, spirv_bytes, err, errlen)
}

/// A function constant value: `index` is the constant's index, or negative when it is given by `name`; `size` bytes at `data` are the value in Metal's layout for its data type.
#[repr(C)]
pub struct RnAirConst {
    pub index: i32,
    pub name: *const c_char,
    pub size: u32,
    pub data: *const u8,
}

/// `rn_air_translate_stage` for a function that is specialized with function constants (`newFunctionWithName:constantValues:error:`).
///
/// # Safety
/// The pointers must be valid as described in rn_air.h; `consts` points to `nconsts` entries.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_stage_fc(
    stage: u32,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const RnAirConst,
    nconsts: u32,
    info: *mut RnAirKernelInfo,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let mut fcs: (Vec<(u32, Vec<u8>)>, Vec<(String, Vec<u8>)>) = (Vec::new(), Vec::new());
    for i in 0..nconsts as usize {
        let c = &*consts.add(i);
        let data = if c.data.is_null() || c.size == 0 { Vec::new() } else { std::slice::from_raw_parts(c.data, c.size as usize).to_vec() };
        if c.index >= 0 {
            fcs.0.push((c.index as u32, data));
        } else if !c.name.is_null() {
            fcs.1.push((CStr::from_ptr(c.name).to_string_lossy().into_owned(), data));
        }
    }
    stage_impl(stage, bitcode, bytes, entry, &fcs, &[], info, spirv, spirv_bytes, err, errlen)
}

/// `rn_air_translate_stage_fc` for a kernel with threadgroup buffers whose byte lengths the app has set: `tgs` points to `ntgs` entries. A threadgroup buffer that is not listed gets
/// the length the translator chooses (reported with `dim` 0), and the listed ones are built into the module (reported with `dim` = their length), so a different length is a
/// different module.
///
/// # Safety
/// The pointers must be valid as described in rn_air.h; `consts` points to `nconsts` entries and `tgs` to `ntgs`.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_stage_tg(
    stage: u32,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const RnAirConst,
    nconsts: u32,
    tgs: *const RnAirThreadgroupLength,
    ntgs: u32,
    info: *mut RnAirKernelInfo,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let mut fcs: (Vec<(u32, Vec<u8>)>, Vec<(String, Vec<u8>)>) = (Vec::new(), Vec::new());
    for i in 0..nconsts as usize {
        let c = &*consts.add(i);
        let data = if c.data.is_null() || c.size == 0 { Vec::new() } else { std::slice::from_raw_parts(c.data, c.size as usize).to_vec() };
        if c.index >= 0 {
            fcs.0.push((c.index as u32, data));
        } else if !c.name.is_null() {
            fcs.1.push((CStr::from_ptr(c.name).to_string_lossy().into_owned(), data));
        }
    }
    let tgs = if tgs.is_null() || ntgs == 0 { &[][..] } else { std::slice::from_raw_parts(tgs, ntgs as usize) };
    stage_impl(stage, bitcode, bytes, entry, &fcs, tgs, info, spirv, spirv_bytes, err, errlen)
}

#[allow(clippy::too_many_arguments)]
unsafe fn stage_impl(
    stage: u32,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    fcs: &(Vec<(u32, Vec<u8>)>, Vec<(String, Vec<u8>)>),
    tgs: &[RnAirThreadgroupLength],
    info: *mut RnAirKernelInfo,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    // bits 8 and up of the stage word: the raster sample count of the pipeline a fragment function is translated for (0: not given)
    let samples = stage >> 8;
    let stage = stage & 0xff;
    let outcome = std::panic::catch_unwind(|| -> Result<(Vec<u8>, RnAirKernelInfo), String> {
        if bitcode.is_null() || bytes == 0 {
            return Err("empty bitcode".into());
        }
        let data = std::slice::from_raw_parts(bitcode as *const u8, bytes);
        let entry_name = if entry.is_null() { String::new() } else { CStr::from_ptr(entry).to_string_lossy().into_owned() };
        // buffer arrays (MPSNDArray kernels): the function constants are built in there, so the translator gets none
        let lowered = if stage == STAGE_KERNEL { bufarray::lower(data, &entry_name, fcs)? } else { None };
        let run = || match &lowered {
            Some(text) => translate(text.as_bytes(), &entry_name, stage, samples, tgs, &[], &[]),
            None => translate(data, &entry_name, stage, samples, tgs, &fcs.0, &fcs.1),
        };
        // A sampler an argument buffer holds is read through the sampler heap (set 2, binding 1), which the translator keeps for the retry of a module that failed without it
        let (mut spv, reflection) = match run() {
            Ok(r) => r,
            Err(e) if e.contains("sampler operand") => metal2vulkan::with_argument_buffer_samplers(run).map_err(|e2| format!("{e}; with the sampler heap: {e2}"))?,
            Err(e) => return Err(e),
        };
        relax_storage_formats(&mut spv);
        if let Some(t) = llvmc::spirv_tools() {
            t.validate(&spv)?;
        }
        if let Some(p) = std::env::var_os("RN_AIR_DEBUG_SPV") { let _ = std::fs::write(p, &spv); }
        if spv.len() % 4 != 0 {
            return Err("SPIR-V of a size that is not a whole number of words".into());
        }
        let mut out = RnAirKernelInfo { binding_count: 0, bindings: [RnAirBinding::default(); RN_AIR_MAX_BINDINGS], local_size: reflection.local_size.unwrap_or([1, 1, 1]), local_size_spec_ids: metal2vulkan::reflect::KERNEL_LOCAL_SIZE_SPEC_IDS, dispatch_push_bytes: metal2vulkan::reflect::KERNEL_DISPATCH_PUSH_CONSTANT_SIZE, set: 0, render_target_count: 0, render_target_locations: [0; 8], uses_vertex_index: 0, uses_instance_index: 0 };
        out.set = if stage == STAGE_FRAGMENT { FRAGMENT_SET } else { 0 };
        if stage == STAGE_KERNEL {
            // kept as it was
        } else {
            out.dispatch_push_bytes = 0;
        }
        if let Some(vb) = &reflection.vertex_builtins {
            out.uses_vertex_index = u32::from(vb.uses_vertex_index);
            out.uses_instance_index = u32::from(vb.uses_instance_index);
        }
        for rt in &reflection.render_targets {
            if out.render_target_count as usize >= 8 {
                return Err("more than 8 render targets".into());
            }
            out.render_target_locations[out.render_target_count as usize] = rt.location;
            out.render_target_count += 1;
        }
        for b in &reflection.bindings {
            if std::env::var_os("RN_AIR_DEBUG").is_some() { eprintln!("binding {:?} idx {} desc {:?} access {:?} shape {:?}", b.kind, b.metal_index, b.descriptor, b.access, b.texture_shape); }
            match b.kind {
                ResourceKind::Buffer => {
                    let d = b.descriptor.ok_or("a buffer without a descriptor")?;
                    if d.set != out.set || d.count != 1 {
                        return Err(format!("buffer {} is in set {} with count {}: not supported", b.metal_index, d.set, d.count));
                    }
                    let i = out.binding_count as usize;
                    if i >= RN_AIR_MAX_BINDINGS {
                        return Err("too many buffers".into());
                    }
                    out.bindings[i] = RnAirBinding { metal_index: b.metal_index, binding: d.binding, writable: u32::from(b.access != Some(ResourceAccess::ReadOnly)), kind: 0, ..Default::default() };
                    out.binding_count += 1;
                }
                ResourceKind::Texture | ResourceKind::StorageImage | ResourceKind::Sampler | ResourceKind::StaticSampler | ResourceKind::SynthesizedNullTexture | ResourceKind::SynthesizedReadSampler => {
                    let d = b.descriptor.ok_or("a texture or sampler without a descriptor")?;
                    // array<sampler, N>: the module declares one sampler per element at consecutive bindings, so each element is a sampler of its own here. ANGLE passes the samplers
                    // of a WebGL shader's sampler array this way.
                    if b.kind == ResourceKind::Sampler && d.set == out.set && d.count > 1 {
                        for k in 0..d.count {
                            let i = out.binding_count as usize;
                            if i >= RN_AIR_MAX_BINDINGS {
                                return Err("too many resources".into());
                            }
                            out.bindings[i] = RnAirBinding { metal_index: b.metal_index + k, binding: d.binding + k, kind: 3, ..Default::default() };
                            out.binding_count += 1;
                        }
                        continue;
                    }
                    if d.set != out.set || d.count != 1 {
                        return Err(format!("resource {} is in set {} with count {}: not supported", b.metal_index, d.set, d.count));
                    }
                    let i = out.binding_count as usize;
                    if i >= RN_AIR_MAX_BINDINGS {
                        return Err("too many resources".into());
                    }
                    let (kind, dim) = match b.kind {
                        ResourceKind::Texture | ResourceKind::StorageImage | ResourceKind::SynthesizedNullTexture => {
                            let sh = b.texture_shape.ok_or("a texture without a shape")?;
                            if sh.multisampled && (sh.dimension != metal2vulkan::meta::TextureDimension::D2 || b.kind == ResourceKind::StorageImage) {
                                return Err("only sampled 2D multisampled textures (texture2d_ms, depth2d_ms and their arrays) are supported".into());
                            }
                            let dim = match sh.dimension {
                                metal2vulkan::meta::TextureDimension::D1 => 0,
                                metal2vulkan::meta::TextureDimension::D2 => 1,
                                metal2vulkan::meta::TextureDimension::D3 => 2,
                                metal2vulkan::meta::TextureDimension::Cube => 3,
                                metal2vulkan::meta::TextureDimension::Buffer => 4,
                            } + if sh.arrayed { 8 } else { 0 } + if sh.multisampled { 16 } else { 0 };   // 16: RN_AIR_DIM_MS of rn_air.h, the plug-in binds a multisample image
                            (match b.kind { ResourceKind::StorageImage => 2, ResourceKind::SynthesizedNullTexture => 5, _ => 1 }, dim)
                        }
                        ResourceKind::StaticSampler | ResourceKind::SynthesizedReadSampler => (4, 0),
                        _ => (3, 0),
                    };
                    let mut rb = RnAirBinding { metal_index: b.metal_index, binding: d.binding, writable: u32::from(kind == 2 && b.access != Some(ResourceAccess::ReadOnly) && b.access != Some(ResourceAccess::Sampled)), kind, dim, ..Default::default() };
                    if let (4, Some(st)) = (kind, b.static_sampler) {
                        use metal2vulkan::reflect::{SamplerAddressMode as A, SamplerBorderColor as B, SamplerCoordinates as C, SamplerFilter as F, SamplerMipFilter as M};
                        let f = |x: F| u32::from(x != F::Nearest);
                        let a = |x: A| match x { A::ClampToZero => 0, A::ClampToEdge => 1, A::Repeat => 2, A::MirroredRepeat => 3, A::ClampToBorder => 4 };
                        rb.min_filter = f(st.min_filter);
                        rb.mag_filter = f(st.mag_filter);
                        rb.mip_filter = match st.mip_filter { M::None => 0, M::Nearest => 1, M::Linear => 2 };
                        rb.address = [a(st.address_mode_s), a(st.address_mode_t), a(st.address_mode_r)];
                        rb.pixel_coords = u32::from(st.coordinates == C::Pixel);
                        rb.border = match st.border_color { B::TransparentBlack => 0, B::OpaqueBlack => 1, B::OpaqueWhite => 2 };
                        rb.lod_min = st.lod_min_clamp;
                        rb.lod_max = st.lod_max_clamp;
                    }
                    out.bindings[i] = rb;
                    out.binding_count += 1;
                }
                ResourceKind::ColorInput => {   // [[color(n)]]: framebuffer fetch, an input attachment (set 3, binding 192 + n); the plug-in binds the pass's render target
                    let d = b.descriptor.ok_or("a colour input without a descriptor")?;
                    let i = out.binding_count as usize;
                    if i >= RN_AIR_MAX_BINDINGS {
                        return Err("too many resources".into());
                    }
                    out.bindings[i] = RnAirBinding { metal_index: b.metal_index, binding: d.binding, writable: 0, kind: 6, ..Default::default() };
                    out.binding_count += 1;
                }
                ResourceKind::ThreadgroupBuffer => {
                    let i = out.binding_count as usize;
                    if i >= RN_AIR_MAX_BINDINGS {
                        return Err("too many resources".into());
                    }
                    let built_for = tgs.iter().find(|t| t.index == b.metal_index).map_or(0, |t| t.bytes);
                    out.bindings[i] = RnAirBinding { metal_index: b.metal_index, binding: 0, writable: 1, kind: 7, dim: built_for, ..Default::default() };
                    out.binding_count += 1;
                }
                ResourceKind::KernelStageInput => {}
                // a buffer an argument buffer points to: the kernel loads its 64-bit GPU address out of the argument buffer (a device-address module) and the app made that address with
                // MTLBuffer.gpuAddress, so there is nothing to bind for it
                // a field of an argument buffer: the handle is read from the buffer and indexes the bindless set 2, which is no binding of set 0
                ResourceKind::EmbeddedArgBufferBuffer | ResourceKind::EmbeddedArgBufferTexture | ResourceKind::EmbeddedArgBufferSampler => {}
                // the table of GPU addresses of the kernel's buffers (a kernel that works with device addresses reads the address of a buffer it was given from it, entry n for the buffer at
                // index n): a storage buffer of the module's own binding, reported as a buffer whose dim is RN_AIR_DIM_ADDRESS_TABLE; the plug-in fills it at each dispatch
                ResourceKind::BufferAddressTable => {
                    let d = b.descriptor.ok_or("an address table without a descriptor")?;
                    let i = out.binding_count as usize;
                    if i >= RN_AIR_MAX_BINDINGS {
                        return Err("too many buffers".into());
                    }
                    out.bindings[i] = RnAirBinding { metal_index: 0xFFFF, binding: d.binding, writable: 0, kind: 0, dim: 0x100, ..Default::default() };
                    out.binding_count += 1;
                }
                // array<texture2d<float>, N>: one descriptor binding with N descriptors; the plug-in binds the texture at metal_index + k as element k
                ResourceKind::TextureArray => {
                    let d = b.descriptor.ok_or("a texture array without a descriptor")?;
                    let sh = b.texture_shape.ok_or("a texture array without a shape")?;
                    if d.set != out.set || d.count == 0 || sh.multisampled || sh.arrayed {
                        return Err(format!("texture array {} (set {}, count {}, multisampled {}, arrayed {}): not supported", b.metal_index, d.set, d.count, sh.multisampled, sh.arrayed));
                    }
                    let dim = match sh.dimension {
                        metal2vulkan::meta::TextureDimension::D1 => 0,
                        metal2vulkan::meta::TextureDimension::D2 => 1,
                        metal2vulkan::meta::TextureDimension::D3 => 2,
                        metal2vulkan::meta::TextureDimension::Cube => 3,
                        metal2vulkan::meta::TextureDimension::Buffer => 4,
                    };
                    let storage = b.access == Some(ResourceAccess::Storage);
                    for k in 0..d.count {
                        let i = out.binding_count as usize;
                        if i >= RN_AIR_MAX_BINDINGS {
                            return Err("too many resources".into());
                        }
                        out.bindings[i] = RnAirBinding { metal_index: b.metal_index + k, binding: d.binding, writable: u32::from(storage), kind: if storage { 2 } else { 1 }, dim, array_element: k, array_count: d.count, ..Default::default() };
                        out.binding_count += 1;
                    }
                }
                other => return Err(format!("resource kind {other:?} (index {}) is not supported yet", b.metal_index)),
            }
        }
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

#[cfg(test)]
mod tests {
    use super::relax_storage_formats;

    fn module(ops: &[&[u32]]) -> Vec<u8> {
        let mut w = vec![0x0723_0203, 0x0001_0500, 0, 100, 0];
        for op in ops {
            w.push(((op.len() as u32) << 16) | op[0]);
            w.extend_from_slice(&op[1..]);
        }
        w.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    fn caps(spv: &[u8]) -> Vec<u32> {
        let w: Vec<u32> = spv.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let (mut i, mut out) = (5, Vec::new());
        while i < w.len() {
            let n = (w[i] >> 16) as usize;
            if w[i] & 0xffff == 17 {
                out.push(w[i + 1]);
            }
            i += n;
        }
        out
    }

    // OpTypeImage %1 %float 2D 0 0 0 sampled=2 Rgba32f, then an OpImageRead (98) or OpImageWrite (99).
    fn image_module(access_op: u32) -> Vec<u8> {
        module(&[&[17, 1], &[25, 1, 2, 1, 0, 0, 0, 2, 1], &[access_op, 3, 4, 5]])
    }

    #[test]
    fn a_read_of_a_relaxed_image_declares_the_read_capability() {
        let mut spv = image_module(98);
        relax_storage_formats(&mut spv);
        let c = caps(&spv);
        assert!(c.contains(&55), "StorageImageReadWithoutFormat missing: {c:?}");
        assert!(c.contains(&56));
    }

    #[test]
    fn a_write_alone_does_not_declare_the_read_capability() {
        let mut spv = image_module(99);
        relax_storage_formats(&mut spv);
        let c = caps(&spv);
        assert!(!c.contains(&55) && c.contains(&56), "{c:?}");
    }

    #[test]
    fn a_capability_already_declared_is_not_declared_twice() {
        let mut spv = module(&[&[17, 1], &[17, 55], &[17, 56], &[25, 1, 2, 1, 0, 0, 0, 2, 1], &[98, 3, 4, 5]]);
        relax_storage_formats(&mut spv);
        let c = caps(&spv);
        assert_eq!(c.iter().filter(|&&x| x == 55).count(), 1);
        assert_eq!(c.iter().filter(|&&x| x == 56).count(), 1);
    }
}
