//! The C interface of the AIR to SPIR-V translator for the RedNavi Metal plug-in.
//!
//! The plug-in (RedNaviMTL/rn_air.h) hands over one Metal function at a time: the AIR bitcode of
//! that function, the stage it belongs to and the constants it is specialised with. The answer is
//! a SPIR-V module with the entry point "main", and a plain description of what the module binds.
//!
//! The translation is metal2vulkan 0.2.0 (dual-licensed GPL-2.0-or-later OR
//! LGPL-3.0-or-later, vendored under `m2v/`): its AIR front end reads the bitcode natively, in
//! this process, so no external tool is ever run and a sandboxed caller translates the same as
//! an unsandboxed one. This file is the whole seam between the plug-in's C ABI and that crate;
//! every structure below is written against `rn_air.h` directly.
//!
//! Still refused, with an error rather than a wrong module: the vertex-fetch inputs a vertex
//! function's `[[attribute]]` reads may demand (`NeedsInput(StageInputDescriptor)`), the
//! `[[color(n)]]` framebuffer fetch where the device lowers it as a storage-image tile
//! attachment, and every descriptor class the plug-in's one-descriptor-per-binding model
//! cannot express.

use m2v::Budget;
use m2v::device::{
    ContainmentPolicy, Device, DevicePolicy, DeviceProfile, GuestIsolation,
};
use m2v::library::{DynamicLibrary, Library};
use m2v::pipeline::{EntryDescriptor, EntryRef, LinkedSource, LoweringInputs, SlotInterface, SlotRef};
use m2v_air::abi::{
    AddressMode, BorderColor, CompareFunction, Filter, MipFilter, Reduction, SamplerState,
};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::{Condvar, Mutex, OnceLock};

mod abi_layout;
mod bindless;
mod inline_layout;
mod pipelines;
mod vkdesc;

pub use abi_layout::{rn_air_abi_layout, rn_air_abi_layout_v1};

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
const RN_AIR_COLOR_INPUT: u32 = 6;
const RN_AIR_THREADGROUP_BUFFER: u32 = 7;
const RN_AIR_UNIFORM_BUFFER: u32 = 10;

const RN_AIR_LINK_SPECIALIZED: u32 = 1 << 0;
const RN_AIR_LINK_PRIVATE: u32 = 1 << 1;
const RN_AIR_LINK_BINARY: u32 = 1 << 2;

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
    /// Pinned subgroup width the compiled stage requires (0 = none, 32 = Wave32, 64 = Wave64).
    pub required_subgroup_size: u32,
    /// Non-zero when a compute stage requires VK_PIPELINE_SHADER_STAGE_CREATE_REQUIRE_FULL_SUBGROUPS_BIT.
    pub requires_full_subgroups: u32,
}

/// A value of a function constant, given by its index or by its name.
#[repr(C)]
pub struct rn_air_const {
    pub index: i32,
    pub name: *const c_char,
    pub size: u32,
    pub data: *const c_void,
}

/// One visible AIR definition and its pipeline link name (rn_air.h).
#[repr(C)]
pub struct rn_air_linked_function {
    pub bitcode: *const c_void,
    pub bytes: usize,
    pub name: *const c_char,
    pub link_name: *const c_char,
    pub consts: *const rn_air_const,
    pub nconsts: u32,
    pub specialized: u32,
}

/// A serialized dynamic metallib or universal Metal library.
#[repr(C)]
pub struct rn_air_dynamic_library {
    pub data: *const c_void,
    pub size: usize,
}

/// A dynamic [[threadgroup(index)]] byte length the application asked for (rn_air.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct rn_air_tg {
    pub index: u32,
    pub bytes: u32,
}

/// One array of storage images the module binds as a mip chain (rn_air.h).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct rn_air_storage_mips {
    pub binding: u32,
    pub count: u32,
    pub push_offset: u32,
}

/// What a compute module needs beyond its SPIR-V (rn_air.h): its constant blob and its mip-chain arrays.
#[repr(C)]
pub struct rn_air_compute_resources {
    pub data: *mut c_void,
    pub size: usize,
    pub binding: u32,
    pub mip_count: u32,
    pub mips: [rn_air_storage_mips; RN_AIR_MAX_BINDINGS],
}

/// One color attachment of the render pipeline a fragment function compiles for (rn_air.h):
/// Metal's own enum values, `MTLPixelFormatInvalid` for an attachment the descriptor leaves
/// unset.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct rn_air_attachment {
    pub pixel_format: u32,
    pub blending_enabled: u32,
    pub write_mask: u32,
    pub src_rgb: u32,
    pub dst_rgb: u32,
    pub src_a: u32,
    pub dst_a: u32,
    pub op_rgb: u32,
    pub op_a: u32,
}

/// The render pipeline state a vertex or fragment function compiles under (rn_air.h): the
/// color attachments by index, whether a depth or stencil attachment is bound, alpha to
/// coverage, the raster sample count and the fragment call depth.
#[repr(C)]
pub struct rn_air_render_state {
    pub attachments: *const rn_air_attachment,
    pub nattachments: u32,
    pub depth_or_stencil: u32,
    pub alpha_to_coverage: u32,
    pub raster_sample_count: u32,
    pub rasterization_enabled: u32,
    pub max_call_stack_depth: u32,
    pub texture_write_rounding: u32,
}

// The native translator keeps compilation state on the calling thread; bound the number of
// simultaneous cold compilations so WindowServer retains CPU time for compositing.
static ACTIVE_TRANSLATIONS: Mutex<usize> = Mutex::new(0);

struct TranslationPermit;
impl TranslationPermit {
    fn acquire() -> Self {
        let limit = 4usize;
        let mut active = ACTIVE_TRANSLATIONS.lock().unwrap();
        while *active >= limit {
            active = TRANSLATION_SLOT.wait(active).unwrap();
        }
        *active += 1;
        Self
    }
}
static TRANSLATION_SLOT: Condvar = Condvar::new();

/// The translation device, built once from the RADV ICD's own answers (vkdesc.rs): a device
/// description that is the GPU's, not a guess. `None` where no ICD is reachable — every
/// translation then fails with that reason rather than a wrong module.
fn process_requires_containment() -> bool {
    if std::env::var("RN_AIR_FORCE_CONTAINMENT").as_deref() == Ok("1")
        || std::env::var("RN_AIR_UNSAFE_NO_CONTAINMENT").as_deref() == Ok("0")
    {
        return true;
    }
    if std::env::var("RN_AIR_UNSAFE_NO_CONTAINMENT").as_deref() == Ok("1") {
        return false;
    }
    // Keep shader bounds containment enabled for untrusted browser/web renderer processes
    // while letting trusted native macOS apps and games emit uncontained RDNA 3 code.
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return true,
    };
    let name = exe
        .file_name()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    name.contains("WebContent")
        || name.contains("Helper (Renderer)")
        || name.contains("Helper (GPU)")
        || name.contains("Chromium")
        || name.contains("Electron")
}

fn device() -> Option<&'static Device> {
    static DEVICE: OnceLock<Option<Device>> = OnceLock::new();
    DEVICE
        .get_or_init(|| {
            let description = vkdesc::describe()?;
            let mut policy = DevicePolicy::default();
            if !process_requires_containment() {
                policy.containment = ContainmentPolicy::UnsafeOff;
                policy.isolation = GuestIsolation::Off;
            }
            Device::new(description, policy).ok()
        })
        .as_ref()
}

fn profile() -> Option<&'static DeviceProfile> {
    Some(device()?.profile())
}
impl Drop for TranslationPermit {
    fn drop(&mut self) {
        *ACTIVE_TRANSLATIONS.lock().unwrap() -= 1;
        TRANSLATION_SLOT.notify_one();
    }
}

/// Translate one Metal function into SPIR-V.
///
/// stage: 0 kernel, 1 vertex, 2 fragment (checked against the AIR metadata's own stage).
/// bitcode: the AIR bitcode of the function. entry: the name of the function.
/// info: what the module binds. spirv: the module, to be released with rn_air_free.
/// err: the reason of a failure.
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
    translate_answer(
        stage,
        bitcode,
        bytes,
        entry,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        info,
        spirv,
        spirv_bytes,
        err,
        errlen,
        std::ptr::null_mut(),
        &[],
        &[],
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
        stage,
        bitcode,
        bytes,
        entry,
        consts,
        nconsts,
        std::ptr::null(),
        0,
        std::ptr::null(),
        info,
        spirv,
        spirv_bytes,
        err,
        errlen,
        std::ptr::null_mut(),
        &[],
        &[],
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
        stage,
        bitcode,
        bytes,
        entry,
        consts,
        nconsts,
        tgs,
        ntgs,
        std::ptr::null(),
        info,
        spirv,
        spirv_bytes,
        err,
        errlen,
        std::ptr::null_mut(),
        &[],
        &[],
    )
}

/// The same, for a vertex or fragment function of a render pipeline: `rs` states the
/// pipeline's color attachments, depth/stencil presence, alpha to coverage, sample count and
/// call depth, which the fragment's lowering (color writes, framebuffer fetch, multisampled
/// forms) is decided by. A NULL `rs` is rn_air_translate_stage_tg.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_stage_rp(
    stage: c_int,
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const rn_air_const,
    nconsts: u32,
    tgs: *const rn_air_tg,
    ntgs: u32,
    rs: *const rn_air_render_state,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    translate_answer(
        stage,
        bitcode,
        bytes,
        entry,
        consts,
        nconsts,
        tgs,
        ntgs,
        rs,
        info,
        spirv,
        spirv_bytes,
        err,
        errlen,
        std::ptr::null_mut(),
        &[],
        &[],
    )
}

/// Translate a vertex and fragment function of one render pipeline together so their cross-stage
/// varyings match by exact `VaryingKey` (no hash collisions, no ordinal drift), fragment inputs
/// absent from the vertex stage lower to zero, and each stage keeps its own descriptor set
/// (vertex in set 0, fragment in set 1, input attachments in set 3).
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_render_pair(
    vs_bitcode: *const c_void,
    vs_bytes: usize,
    vs_entry: *const c_char,
    vs_consts: *const rn_air_const,
    vs_nconsts: u32,
    fs_bitcode: *const c_void,
    fs_bytes: usize,
    fs_entry: *const c_char,
    fs_consts: *const rn_air_const,
    fs_nconsts: u32,
    rs: *const rn_air_render_state,
    vs_info: *mut rn_air_kernel_info,
    vs_spirv: *mut *mut u32,
    vs_spirv_bytes: *mut usize,
    fs_info: *mut rn_air_kernel_info,
    fs_spirv: *mut *mut u32,
    fs_spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    render_pair_answer(
        vs_bitcode, vs_bytes, vs_entry, vs_consts, vs_nconsts,
        fs_bitcode, fs_bytes, fs_entry, fs_consts, fs_nconsts,
        rs, &[], &[], &[], &[], vs_info, vs_spirv, vs_spirv_bytes, fs_info, fs_spirv, fs_spirv_bytes,
        err, errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_render_dynamic_v1(
    vs_bitcode: *const c_void,
    vs_bytes: usize,
    vs_entry: *const c_char,
    vs_consts: *const rn_air_const,
    vs_nconsts: u32,
    fs_bitcode: *const c_void,
    fs_bytes: usize,
    fs_entry: *const c_char,
    fs_consts: *const rn_air_const,
    fs_nconsts: u32,
    rs: *const rn_air_render_state,
    vs_libraries: *const rn_air_dynamic_library,
    vs_nlibraries: u32,
    fs_libraries: *const rn_air_dynamic_library,
    fs_nlibraries: u32,
    vs_info: *mut rn_air_kernel_info,
    vs_spirv: *mut *mut u32,
    vs_spirv_bytes: *mut usize,
    fs_info: *mut rn_air_kernel_info,
    fs_spirv: *mut *mut u32,
    fs_spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    rn_air_translate_render_linked_v1(
        vs_bitcode, vs_bytes, vs_entry, vs_consts, vs_nconsts,
        fs_bitcode, fs_bytes, fs_entry, fs_consts, fs_nconsts,
        rs, std::ptr::null(), 0, std::ptr::null(), 0,
        vs_libraries, vs_nlibraries, fs_libraries, fs_nlibraries,
        vs_info, vs_spirv, vs_spirv_bytes, fs_info, fs_spirv, fs_spirv_bytes,
        err, errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_render_linked_v1(
    vs_bitcode: *const c_void,
    vs_bytes: usize,
    vs_entry: *const c_char,
    vs_consts: *const rn_air_const,
    vs_nconsts: u32,
    fs_bitcode: *const c_void,
    fs_bytes: usize,
    fs_entry: *const c_char,
    fs_consts: *const rn_air_const,
    fs_nconsts: u32,
    rs: *const rn_air_render_state,
    vs_links: *const rn_air_linked_function,
    vs_nlinks: u32,
    fs_links: *const rn_air_linked_function,
    fs_nlinks: u32,
    vs_libraries: *const rn_air_dynamic_library,
    vs_nlibraries: u32,
    fs_libraries: *const rn_air_dynamic_library,
    fs_nlibraries: u32,
    vs_info: *mut rn_air_kernel_info,
    vs_spirv: *mut *mut u32,
    vs_spirv_bytes: *mut usize,
    fs_info: *mut rn_air_kernel_info,
    fs_spirv: *mut *mut u32,
    fs_spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if (vs_nlinks != 0 && vs_links.is_null()) || (fs_nlinks != 0 && fs_links.is_null()) {
        set_error(err, errlen, "invalid linked function list");
        return 1;
    }
    let v_links = if vs_nlinks == 0 { &[] } else { std::slice::from_raw_parts(vs_links, vs_nlinks as usize) };
    let f_links = if fs_nlinks == 0 { &[] } else { std::slice::from_raw_parts(fs_links, fs_nlinks as usize) };
    let parsed = parse_dynamic_libraries(vs_libraries, vs_nlibraries).and_then(|vertex| {
        parse_dynamic_libraries(fs_libraries, fs_nlibraries).map(|fragment| (vertex, fragment))
    });
    let (vertex, fragment) = match parsed {
        Ok(stages) => stages,
        Err(reason) => { set_error(err, errlen, &reason); return 1; }
    };
    if fs_bitcode.is_null() && fs_bytes == 0 && fragment.is_empty() && f_links.is_empty() {
        return translate_answer(
            RN_AIR_VERTEX, vs_bitcode, vs_bytes, vs_entry, vs_consts, vs_nconsts,
            std::ptr::null(), 0, std::ptr::null(), vs_info, vs_spirv, vs_spirv_bytes,
            err, errlen, std::ptr::null_mut(), v_links, &vertex,
        );
    }
    render_pair_answer(
        vs_bitcode, vs_bytes, vs_entry, vs_consts, vs_nconsts,
        fs_bitcode, fs_bytes, fs_entry, fs_consts, fs_nconsts,
        rs, v_links, f_links, &vertex, &fragment,
        vs_info, vs_spirv, vs_spirv_bytes, fs_info, fs_spirv, fs_spirv_bytes,
        err, errlen,
    )
}

/// Computes the visible/intersection function table handle words assigned by metal2vulkan for
/// each entry of `links` (0 for private/non-callable entries, 2+k for callable entries).
#[no_mangle]
pub unsafe extern "C" fn rn_air_function_table_handles_v1(
    links: *const rn_air_linked_function,
    nlinks: u32,
    out_words: *mut u32,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if nlinks == 0 {
        return 0;
    }
    if links.is_null() || out_words.is_null() {
        set_error(err, errlen, "invalid function table handle query");
        return 1;
    }
    let slice = std::slice::from_raw_parts(links, nlinks as usize);
    let defs = match slice.iter().map(linked_definition).collect::<Result<Vec<_>, _>>() {
        Ok(d) => d,
        Err(reason) => { set_error(err, errlen, &reason); return 1; }
    };
    let sources = make_linked_sources(&defs);
    let handles = LinkedSource::table_handles(&sources);
    let out = std::slice::from_raw_parts_mut(out_words, nlinks as usize);
    for (dst, handle) in out.iter_mut().zip(handles) {
        *dst = handle.map_or(0, |h| h.word());
    }
    0
}

unsafe fn render_pair_answer(
    vs_bitcode: *const c_void,
    vs_bytes: usize,
    vs_entry: *const c_char,
    vs_consts: *const rn_air_const,
    vs_nconsts: u32,
    fs_bitcode: *const c_void,
    fs_bytes: usize,
    fs_entry: *const c_char,
    fs_consts: *const rn_air_const,
    fs_nconsts: u32,
    rs: *const rn_air_render_state,
    vs_links: &[rn_air_linked_function],
    fs_links: &[rn_air_linked_function],
    vs_libraries: &[DynamicLibrary],
    fs_libraries: &[DynamicLibrary],
    vs_info: *mut rn_air_kernel_info,
    vs_spirv: *mut *mut u32,
    vs_spirv_bytes: *mut usize,
    fs_info: *mut rn_air_kernel_info,
    fs_spirv: *mut *mut u32,
    fs_spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if vs_bitcode.is_null()
        || vs_bytes == 0
        || fs_bitcode.is_null()
        || fs_bytes == 0
        || vs_info.is_null()
        || vs_spirv.is_null()
        || vs_spirv_bytes.is_null()
        || fs_info.is_null()
        || fs_spirv.is_null()
        || fs_spirv_bytes.is_null()
    {
        set_error(err, errlen, "invalid argument");
        return 1;
    }
    *vs_spirv = std::ptr::null_mut();
    *vs_spirv_bytes = 0;
    *fs_spirv = std::ptr::null_mut();
    *fs_spirv_bytes = 0;

    let _permit = TranslationPermit::acquire();
    match translate_render_pair(
        vs_bitcode, vs_bytes, vs_entry, vs_consts, vs_nconsts,
        fs_bitcode, fs_bytes, fs_entry, fs_consts, fs_nconsts,
        rs, vs_links, fs_links, vs_libraries, fs_libraries,
    ) {
        Ok(((vw, vr), (fw, fr))) => {
            fill_info(vs_info, &vr);
            fill_info(fs_info, &fr);
            let vb = vw.into_boxed_slice();
            let vlen = vb.len() * 4;
            let fb = fw.into_boxed_slice();
            let flen = fb.len() * 4;
            *vs_spirv = Box::into_raw(vb) as *mut u32;
            *vs_spirv_bytes = vlen;
            *fs_spirv = Box::into_raw(fb) as *mut u32;
            *fs_spirv_bytes = flen;
            0
        }
        Err(reason) => {
            set_error(err, errlen, &reason);
            1
        }
    }
}

/// The stage-agnostic entry the prewarm tooling calls.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    translate_answer(
        RN_AIR_KERNEL,
        bitcode,
        bytes,
        entry,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        info,
        spirv,
        spirv_bytes,
        err,
        errlen,
        std::ptr::null_mut(),
        &[],
        &[],
    )
}

/// rn_air_translate_stage_tg for a compute function whose module reads its pipeline constant blob or
/// binds storage image mip chains: the resources come back in `blob` (rn_air.h), and the module's
/// descriptors for them are not Metal arguments.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_compute_resources(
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
    blob: *mut rn_air_compute_resources,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    translate_answer(
        RN_AIR_KERNEL,
        bitcode,
        bytes,
        entry,
        consts,
        nconsts,
        tgs,
        ntgs,
        std::ptr::null(),
        info,
        spirv,
        spirv_bytes,
        err,
        errlen,
        blob,
        &[],
        &[],
    )
}

/// Compile a compute entry with visible functions supplied by its pipeline descriptor.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_compute_linked_v1(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const rn_air_const,
    nconsts: u32,
    tgs: *const rn_air_tg,
    ntgs: u32,
    links: *const rn_air_linked_function,
    nlinks: u32,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    blob: *mut rn_air_compute_resources,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if nlinks != 0 && (links.is_null()
        || nlinks as usize > isize::MAX as usize / std::mem::size_of::<rn_air_linked_function>())
    {
        set_error(err, errlen, "invalid linked function list");
        return 1;
    }
    let links = if nlinks == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(links, nlinks as usize)
    };
    translate_answer(
        RN_AIR_KERNEL, bitcode, bytes, entry, consts, nconsts, tgs, ntgs, std::ptr::null(),
        info, spirv, spirv_bytes, err, errlen, blob, links, &[],
    )
}

unsafe fn dynamic_library_bytes(library: &rn_air_dynamic_library) -> Result<&[u8], String> {
    if library.data.is_null() || library.size == 0 || library.size > 64 * 1024 * 1024 {
        return Err("invalid dynamic library byte range".into());
    }
    Ok(std::slice::from_raw_parts(library.data.cast(), library.size))
}

unsafe fn parse_dynamic_libraries(
    libraries: *const rn_air_dynamic_library,
    count: u32,
) -> Result<Vec<DynamicLibrary>, String> {
    if count == 0 { return Ok(Vec::new()); }
    if libraries.is_null() || count > 64 { return Err("invalid dynamic library list".into()); }
    let libraries = std::slice::from_raw_parts(libraries, count as usize);
    let mut total = 0;
    libraries.iter().map(|library| {
        let bytes = dynamic_library_bytes(library)?;
        total += bytes.len();
        if total > 64 * 1024 * 1024 { return Err("dynamic libraries exceed the total size limit".into()); }
        let library = Library::parse(bytes).map_err(|e| e.to_string())?;
        DynamicLibrary::loaded(library).map_err(|e| e.to_string())
    }).collect()
}

/// Verify a Metal dynamic library and write its install name.
#[no_mangle]
pub unsafe extern "C" fn rn_air_dynamic_library_info_v1(
    data: *const c_void,
    size: usize,
    name: *mut c_char,
    namelen: usize,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    let input = rn_air_dynamic_library { data, size };
    let result = dynamic_library_bytes(&input).and_then(|bytes| {
        let library = Library::parse(bytes).map_err(|e| e.to_string())?;
        let library = DynamicLibrary::new(library, &Budget::standard()).map_err(|e| e.to_string())?;
        let install_name = library.install_name();
        if name.is_null() || install_name.is_empty() || install_name.len() >= namelen || install_name.contains('\0') {
            return Err("invalid dynamic library install name".into());
        }
        set_error(name, namelen, install_name);
        Ok(())
    });
    match result {
        Ok(()) => 0,
        Err(reason) => { set_error(err, errlen, &reason); 1 }
    }
}

/// Compile one compute entry with visible definitions and native dynamic libraries.
#[no_mangle]
pub unsafe extern "C" fn rn_air_translate_compute_dynamic_v1(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    consts: *const rn_air_const,
    nconsts: u32,
    tgs: *const rn_air_tg,
    ntgs: u32,
    links: *const rn_air_linked_function,
    nlinks: u32,
    libraries: *const rn_air_dynamic_library,
    nlibraries: u32,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    blob: *mut rn_air_compute_resources,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if !blob.is_null() { std::ptr::write_bytes(blob, 0, 1); }
    if !spirv.is_null() { *spirv = std::ptr::null_mut(); }
    if !spirv_bytes.is_null() { *spirv_bytes = 0; }
    if (nlinks != 0 && links.is_null()) || nlinks > 4096 || libraries.is_null() || nlibraries == 0 || nlibraries > 64 {
        set_error(err, errlen, "invalid dynamic compute link list");
        return 1;
    }
    let links = if nlinks == 0 { &[] } else { std::slice::from_raw_parts(links, nlinks as usize) };
    match parse_dynamic_libraries(libraries, nlibraries) {
        Ok(libraries) => translate_answer(
            RN_AIR_KERNEL, bitcode, bytes, entry, consts, nconsts, tgs, ntgs, std::ptr::null(),
            info, spirv, spirv_bytes, err, errlen, blob, links, &libraries,
        ),
        Err(reason) => { set_error(err, errlen, &reason); 1 }
    }
}

/// The stage of a function, for prewarm bookkeeping: 0 kernel, 1 vertex, 2 fragment, -1
/// unknown. The AIR metadata's own stage lists answer it; a decode that fails answers -1.
#[no_mangle]
pub unsafe extern "C" fn rn_air_stage_for_prewarm(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
) -> c_int {
    if bitcode.is_null() || bytes == 0 || entry.is_null() {
        return -1;
    }
    let code = unsafe { std::slice::from_raw_parts(bitcode as *const u8, bytes) };
    let Ok((_wrapper, stream)) = m2v_air::container::bitcode_stream(code) else {
        return -1;
    };
    let name = unsafe { CStr::from_ptr(entry) }.to_string_lossy();
    let mut meter = m2v_air::budget::Meter::new(&Budget::standard());
    let Ok(decoded) = m2v_air::decode(stream, &mut meter) else {
        return -1;
    };
    decoded
        .abi
        .entries
        .iter()
        .find(|ep| ep.name.to_string() == name.as_ref())
        .map(|ep| match ep.stage {
            m2v_air::abi::Stage::Kernel { .. } => RN_AIR_KERNEL,
            m2v_air::abi::Stage::Vertex { .. } => RN_AIR_VERTEX,
            m2v_air::abi::Stage::Fragment { .. } => RN_AIR_FRAGMENT,
            _ => -1,
        })
        .unwrap_or(-1)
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

/// The ABI this shell answers. Version 3 extends the native metal2vulkan 0.2.0 shell with
/// Vulkan 1.3 lowering, uniform-buffer descriptors (`RN_AIR_UNIFORM_BUFFER = 10`), and
/// subgroup-size requirements (`required_subgroup_size`, `requires_full_subgroups`).
#[no_mangle]
pub extern "C" fn rn_air_abi_version() -> c_int {
    3
}

/// Hand in the plug-in's already-open Vulkan instance, physical device, and
/// `vk_icdGetInstanceProcAddr` before the first translation so the translator queries device
/// capabilities without opening a second RADV probe instance (which would overwrite RADV's
/// `last_dev` and break `rn_bridge_scanout`).
#[no_mangle]
pub unsafe extern "C" fn rn_air_set_vk_device(
    vk_instance: *mut c_void,
    vk_physical_device: *mut c_void,
    vk_get_instance_proc_addr: *mut c_void,
) {
    let _ = vkdesc::set_borrowed(vk_instance, vk_physical_device, vk_get_instance_proc_addr, 0);
}

/// Versioned form of `rn_air_set_vk_device`: also says which optional device features the plug-in
/// enabled (`flags & 1`: rasterization-order colour attachment access). Returns the flags that are
/// registered, 0 on null handles, unknown bits, or a conflict with the first registration (which
/// stays frozen for the process).
#[no_mangle]
pub unsafe extern "C" fn rn_air_set_vk_device_features_v1(
    vk_instance: *mut c_void,
    vk_physical_device: *mut c_void,
    vk_get_instance_proc_addr: *mut c_void,
    flags: u32,
) -> u32 {
    vkdesc::set_borrowed(vk_instance, vk_physical_device, vk_get_instance_proc_addr, flags)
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
    rs: *const rn_air_render_state,
    info: *mut rn_air_kernel_info,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
    blob: *mut rn_air_compute_resources,
    links: &[rn_air_linked_function],
    libraries: &[DynamicLibrary],
) -> c_int {
    if !blob.is_null() {
        std::ptr::write_bytes(blob, 0, 1);
    }
    if info.is_null() || spirv.is_null() || spirv_bytes.is_null() {
        set_error(err, errlen, "the plug-in gave no place for the answer");
        return 1;
    }
    *spirv = std::ptr::null_mut();
    *spirv_bytes = 0;
    if bitcode.is_null() || bytes == 0 {
        set_error(err, errlen, "the function has no bitcode");
        return 1;
    }
    if ntgs != 0 && (tgs.is_null() || stage != RN_AIR_KERNEL) {
        set_error(err, errlen, "threadgroup lengths come with a list of them, for a kernel");
        return 1;
    }
    let tg_slice: &[rn_air_tg] = if ntgs == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(tgs, ntgs as usize) }
    };
    if !matches!(stage, RN_AIR_KERNEL | RN_AIR_VERTEX | RN_AIR_FRAGMENT) {
        set_error(err, errlen, "unknown stage");
        return 1;
    }
    let _permit = TranslationPermit::acquire();
    match translate(bitcode, bytes, entry, stage, consts, nconsts, rs, tg_slice, blob, links, libraries) {
        Ok((words, reflection)) => {
            fill_info(info, &reflection);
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

/// What fill_info needs of a finished compile, gathered while it is cheap to reach.
struct Reflection {
    bindings: Vec<rn_air_binding>,
    /// The descriptor set the module's bindings live in (0 for the whole module today).
    set: u32,
    /// OpExecutionMode LocalSize of a kernel entry, when declared.
    local_size: [u32; 3],
    /// Bytes of push-constant ranges the module declares.
    push_bytes: u32,
    /// The fragment's color outputs: how many and at which locations.
    render_targets: Vec<u32>,
    uses_vertex_index: bool,
    uses_instance_index: bool,
    required_subgroup_size: u32,
    requires_full_subgroups: bool,
    /// A kernel's facts behind Metal's per-pipeline compute queries (rn_air.h's
    /// RN_AIR_KERNEL_FACTS): the static threadgroup memory in bytes, rounded up to 16 as Metal
    /// reports it, and the most threads per threadgroup the function was written for (0: none).
    kernel_facts: Option<[u32; 2]>,
}

impl Reflection {
    fn check_binding_count(&self, name: &str) -> Result<(), String> {
        let count = self.bindings.len();
        if count > RN_AIR_MAX_BINDINGS {
            return Err(format!(
                "{name}: {count} bindings, more than the {RN_AIR_MAX_BINDINGS} the plug-in takes"
            ));
        }
        Ok(())
    }
}

fn translate(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    stage: c_int,
    consts: *const rn_air_const,
    nconsts: u32,
    rs: *const rn_air_render_state,
    tgs: &[rn_air_tg],
    blob: *mut rn_air_compute_resources,
    links: &[rn_air_linked_function],
    libraries: &[DynamicLibrary],
) -> Result<(Vec<u32>, Reflection), String> {
    let name = if entry.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(entry) }.to_string_lossy().into_owned()
    };
    let Some(profile) = profile() else {
        return Err(
            "no Vulkan device description: the RADV ICD was not found (set RN_AIR_VK_ICD)"
                .to_string(),
        );
    };
    let code = unsafe { std::slice::from_raw_parts(bitcode as *const u8, bytes) };
    let mut descriptor = EntryDescriptor::new(code, EntryRef::Name(&name));
    descriptor.constants = function_constants(code, consts, nconsts)?;
    descriptor.dynamic_libraries = libraries;
    let linked = links.iter().map(linked_definition).collect::<Result<Vec<_>, _>>()?;
    descriptor.linked = make_linked_sources(&linked);
    let mut inputs = lowering_inputs(profile, &descriptor, stage, rs)?;
    inputs.direct_storage_buffers = true;
    let (compiled, _report) =
        profile.compile_entry(&descriptor, &inputs, &Budget::standard());
    let function = compiled.map_err(|e| format!("{name}: {e}"))?;
    let mut module = profile
        .link_standalone_direct(&function)
        .map_err(|e| format!("{name}: link: {e}"))?;
    let tg_bindings = if stage == RN_AIR_KERNEL {
        specialize_tg(&mut module, tgs, profile.limits().max_compute_shared_memory_size)
            .map_err(|e| format!("{name}: {e}"))?
    } else {
        Vec::new()
    };
    // The plug-in binds one descriptor set per stage (0 compute/vertex, 1 fragment), Set 2 for
    // the device-global bindless descriptor heap (m2v's Set 1), and Set 3 for fragment input
    // attachments.
    let stage_set = if stage == RN_AIR_FRAGMENT { 1 } else { 0 };
    let want_sidecar = stage == RN_AIR_KERNEL && !blob.is_null();
    check_layout_supported(&module.layout, stage, want_sidecar)?;
    let (decorations, uses_heap) =
        bindless::remap_sets_and_heap(&mut module.words, stage_set, &module.layout)
            .map_err(|e| format!("{name}: {e}"))?;
    let mut reflection = reflect(&function, &module, stage, &decorations, uses_heap, want_sidecar);
    for binding in tg_bindings {
        let known = reflection
            .bindings
            .iter()
            .any(|b| b.kind == RN_AIR_THREADGROUP_BUFFER && b.metal_index == binding.metal_index);
        if !known {
            reflection.bindings.push(binding);
        }
    }
    reflection.check_binding_count(&name)?;
    if want_sidecar {
        let number = constant_blob_binding(&module.layout).map_err(|e| format!("{name}: {e}"))?;
        let data = function.constant_blob().filter(|d| !d.is_empty());
        let mips = storage_mip_arrays(&module.layout, &function, reflection.push_bytes)
            .map_err(|e| format!("{name}: {e}"))?;
        let copy = match (data, number) {
            (None, None) => None,
            (Some(data), Some(number)) => {
                if data.len() > 64usize << 20 {
                    return Err(format!("{name}: the constant blob is {} bytes, over 64 MiB", data.len()));
                }
                if reflection.bindings.len() >= RN_AIR_MAX_BINDINGS {
                    return Err(format!("{name}: no room in the bindings for the constant blob"));
                }
                Some((data, number))
            }
            (Some(_), None) => {
                return Err(format!("{name}: reads a constant blob the module does not bind"));
            }
            (None, Some(_)) => {
                return Err(format!("{name}: binds a constant blob the function does not read"));
            }
        };
        let mut resources: rn_air_compute_resources = unsafe { std::mem::zeroed() };
        resources.mip_count = mips.len() as u32;
        for (slot, mip) in resources.mips.iter_mut().zip(&mips) {
            *slot = rn_air_storage_mips {
                binding: mip.binding,
                count: mip.count,
                push_offset: mip.push_offset,
            };
        }
        if let Some((data, number)) = copy {
            let bytes = unsafe { libc::malloc(data.len()) } as *mut u8;
            if bytes.is_null() {
                return Err(format!("{name}: out of memory for the constant blob"));
            }
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), bytes, data.len()) };
            resources.data = bytes as *mut c_void;
            resources.size = data.len();
            resources.binding = number;
        }
        unsafe { std::ptr::write(blob, resources) };
    }
    Ok((module.words, reflection))
}

struct LinkedDefinition<'a> {
    name: &'a str,
    alias: Option<&'a str>,
    code: &'a [u8],
    constants: m2v::library::FunctionConstantValues,
    specialized: bool,
    is_private: bool,
    is_binary: bool,
}

fn make_linked_sources<'a>(linked: &'a [LinkedDefinition<'a>]) -> Vec<LinkedSource<'a>> {
    let mut out = Vec::with_capacity(linked.len());
    for definition in linked {
        let mut source = LinkedSource::new(definition.name, definition.code, &definition.constants)
            .with_specialized(definition.specialized);
        if let Some(alias) = definition.alias {
            source = source.with_specialized_name(alias);
        }
        if definition.is_private {
            source = source.with_private();
        } else if definition.is_binary {
            source = source.with_binary();
        }
        out.push(source);
    }
    out
}

fn linked_definition(link: &rn_air_linked_function) -> Result<LinkedDefinition<'_>, String> {
    if link.name.is_null() || link.bitcode.is_null() || link.bytes == 0 || link.bytes > isize::MAX as usize {
        return Err("linked function is missing its name or AIR bitcode".into());
    }
    let name = unsafe { CStr::from_ptr(link.name) }
        .to_str().map_err(|_| "linked function name is not UTF-8")?;
    let alias = if link.link_name.is_null() {
        None
    } else {
        let alias = unsafe { CStr::from_ptr(link.link_name) }
            .to_str().map_err(|_| "linked function alias is not UTF-8")?;
        Some(alias).filter(|alias| *alias != name)
    };
    if name.is_empty() || alias == Some("") {
        return Err("linked function name or alias is empty".into());
    }
    let code = unsafe { std::slice::from_raw_parts(link.bitcode.cast::<u8>(), link.bytes) };
    let constants = function_constants(code, link.consts, link.nconsts)?;
    Ok(LinkedDefinition {
        name, alias, code, constants,
        specialized: (link.specialized & RN_AIR_LINK_SPECIALIZED) != 0 || link.nconsts != 0,
        is_private: (link.specialized & RN_AIR_LINK_PRIVATE) != 0,
        is_binary: (link.specialized & RN_AIR_LINK_BINARY) != 0,
    })
}

/// A storage image array the module binds as a mip chain: its descriptor binding, its element count, the push-constant
/// offset of the level count the module reads for it, and the Metal slot whose level count that is.
struct MipArray {
    binding: u32,
    count: u32,
    push_offset: u32,
    slot: m2v::pipeline::SlotRef,
}

/// The storage image arrays of a compute module and the push constants they read: each array needs its level count
/// (`PushField::TextureLevels` of its slot) in the 32..=124 window, and the module's only push fields are its
/// `DispatchRegion` at offset 0 and those level counts. A module without arrays has none to check.
fn storage_mip_arrays(
    layout: &m2v::pipeline::PipelineLayout,
    function: &m2v::library::CompiledFunction,
    push_bytes: u32,
) -> Result<Vec<MipArray>, String> {
    use m2v::pipeline::{BindingSource as B, PushField, PushLoc};
    let mut arrays = Vec::new();
    for set in &layout.sets {
        if set.set != 0 {
            continue;
        }
        for binding in &set.bindings {
            let B::Texture(slot) = binding.source else {
                continue;
            };
            if binding.ty != m2v::vk::DescriptorType::STORAGE_IMAGE || binding.count < 2 {
                continue;
            }
            if arrays.len() >= RN_AIR_MAX_BINDINGS || binding.count > RN_AIR_MAX_BINDINGS as u32 {
                return Err(format!(
                    "binding {} is an array of {} storage images, more than the plug-in can bind",
                    binding.binding, binding.count
                ));
            }
            let levels: Vec<_> = function
                .push_placement()
                .fields
                .iter()
                .filter(|f| f.field == PushField::TextureLevels(slot))
                .collect();
            let [field] = levels.as_slice() else {
                return Err(format!(
                    "binding {} is an array of {} storage images with no level count in the push constants",
                    binding.binding, binding.count
                ));
            };
            let PushLoc::Push { offset } = field.loc else {
                return Err(format!(
                    "the level count of binding {} is in the argument table, which the plug-in does not fill",
                    binding.binding
                ));
            };
            if field.size != 4 || offset < 32 || offset % 4 != 0 || offset > 124 || offset + 4 > push_bytes {
                return Err(format!(
                    "the level count of binding {} at push offset {offset} does not fit the push block of {push_bytes} bytes",
                    binding.binding
                ));
            }
            arrays.push(MipArray {
                binding: binding.binding,
                count: binding.count,
                push_offset: offset,
                slot,
            });
        }
    }
    if arrays.is_empty() {
        return Ok(arrays);
    }
    let fields = &function.push_placement().fields;
    let grid = fields.iter().any(|f| {
        f.field == PushField::DispatchRegion
            && matches!(f.loc, PushLoc::Push { offset } if offset % 4 == 0 && offset + 32 <= push_bytes)
            && f.size == 32
    });
    if !grid {
        return Err("a mip-chain module reads no DispatchRegion in the push block".to_string());
    }
    for field in fields {
        match &field.field {
            PushField::DispatchRegion
                if matches!(field.loc, PushLoc::Push { offset } if offset % 4 == 0 && offset + 32 <= push_bytes)
                    && field.size == 32 => {}
            PushField::TextureLevels(slot) if arrays.iter().any(|a| a.slot == *slot) => {}
            PushField::RootTableAddress
            | PushField::ExecutionStatusAddress
            | PushField::SlotBindOffset(_)
            | PushField::SlotGuestBase(_)
            | PushField::StageInRegion
            | PushField::InstanceCount(_)
            | PushField::StageInStride(_) => {}
            other => return Err(format!("the push constant {other:?} is not handled for a mip-chain module")),
        }
    }
    Ok(arrays)
}

/// The threadgroup lengths of a kernel: the requests (rn_air_tg) for its declared `TgLength` slots, each rounded up to 16 bytes (Metal's
/// alignment) and zero where no length was requested. `declared` is (slot index, SpecId). A request for an undeclared slot, a second
/// request for one, or a slot past 32 is refused, and so is a total over `limit`, the device's threadgroup memory.
fn tg_lengths(declared: &[(u32, u32)], tgs: &[rn_air_tg], limit: u32) -> Result<Vec<(u32, u32, u32)>, String> {
    if tgs.len() > 32 {
        return Err(format!("{} threadgroup lengths, more than the 32 slots", tgs.len()));
    }
    let mut requested = BTreeMap::new();
    for t in tgs {
        if t.index >= 32 {
            return Err(format!("threadgroup slot {} is past the 32 slots", t.index));
        }
        if !declared.iter().any(|(index, _)| *index == t.index) {
            return Err(format!("the kernel declares no threadgroup slot {}", t.index));
        }
        if requested.insert(t.index, t.bytes).is_some() {
            return Err(format!("threadgroup slot {} is requested twice", t.index));
        }
    }
    let mut out = Vec::with_capacity(declared.len());
    let mut total = 0u64;
    for &(index, spec) in declared {
        let bytes = requested.get(&index).copied().unwrap_or(0);
        let rounded = bytes
            .checked_add(15)
            .ok_or_else(|| format!("threadgroup slot {index} length {bytes} overflows"))?
            & !15u32;
        total += u64::from(rounded);
        if total > u64::from(limit) {
            return Err(format!("threadgroup memory of {total} bytes exceeds the device limit of {limit}"));
        }
        out.push((index, spec, rounded));
    }
    Ok(out)
}

/// Bakes the threadgroup lengths of a kernel's `TgLength` specializations (`module.spec_ids`) into its SPIR-V, and returns the
/// threadgroup arguments they make (kind 7, no descriptor). Other specialization keys are left to the pipeline.
fn specialize_tg(
    module: &mut m2v::pipeline::StandaloneModule,
    tgs: &[rn_air_tg],
    limit: u32,
) -> Result<Vec<rn_air_binding>, String> {
    use m2v::pipeline::SpecKey;
    let declared: Vec<(u32, u32)> = module
        .spec_ids
        .iter()
        .filter_map(|(key, &id)| match key {
            SpecKey::TgLength(index) => Some((*index, id)),
            _ => None,
        })
        .collect();
    if declared.is_empty() && tgs.is_empty() {
        return Ok(Vec::new());
    }
    let lengths = tg_lengths(&declared, tgs, limit)?;
    let mut bindings = Vec::with_capacity(lengths.len());
    for (index, spec, rounded) in lengths {
        bake_spec_constant(&mut module.words, spec, rounded)?;
        bindings.push(rn_air_binding {
            metal_index: index,
            binding: 0,
            writable: 1,
            kind: RN_AIR_THREADGROUP_BUFFER,
            dim: rounded,
            ..Default::default()
        });
    }
    Ok(bindings)
}

const SPIRV_OP_TYPE_INT: u32 = 21;
const SPIRV_OP_CONSTANT: u32 = 43;
const SPIRV_OP_SPEC_CONSTANT: u32 = 50;
const SPIRV_OP_DECORATE: u32 = 71;
const SPIRV_DECORATION_SPEC_ID: u32 = 1;

/// The (word offset, word count) of each instruction of a SPIR-V module, the header excepted.
fn spirv_instructions(words: &[u32]) -> Result<Vec<(usize, usize)>, String> {
    if words.len() < 5 {
        return Err("SPIR-V module shorter than its header".to_string());
    }
    let mut out = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let wc = (words[at] >> 16) as usize;
        if wc == 0 || at + wc > words.len() {
            return Err(format!("malformed SPIR-V instruction at word {at}"));
        }
        out.push((at, wc));
        at += wc;
    }
    Ok(out)
}

/// Replaces the 32-bit unsigned specialization constant with SpecId `spec_id` by an OpConstant of `value`. The constant and its
/// SpecId decoration must each be unique; only that decoration goes, and the result id, the other decorations, the local size
/// specializations and every other instruction stay as they are.
fn bake_spec_constant(words: &mut Vec<u32>, spec_id: u32, value: u32) -> Result<(), String> {
    let insts = spirv_instructions(words)?;
    let mut unsigned32 = std::collections::BTreeSet::new();
    let mut specs = Vec::new();
    let mut decs = Vec::new();
    for &(at, wc) in &insts {
        match words[at] & 0xffff {
            SPIRV_OP_TYPE_INT if wc == 4 && words[at + 2] == 32 && words[at + 3] == 0 => {
                unsigned32.insert(words[at + 1]);
            }
            SPIRV_OP_SPEC_CONSTANT if wc == 4 => specs.push((at, words[at + 1], words[at + 2])),
            SPIRV_OP_DECORATE
                if wc == 4 && words[at + 2] == SPIRV_DECORATION_SPEC_ID && words[at + 3] == spec_id =>
            {
                decs.push((at, words[at + 1]))
            }
            _ => {}
        }
    }
    if decs.len() != 1 {
        return Err(format!("specialization id {spec_id} is decorated {} times", decs.len()));
    }
    let (dec_at, target) = decs[0];
    let defs: Vec<_> = specs.iter().copied().filter(|&(_, _, id)| id == target).collect();
    if defs.len() != 1 {
        return Err(format!("specialization id {spec_id} is defined {} times", defs.len()));
    }
    let (def_at, ty, _) = defs[0];
    if !unsigned32.contains(&ty) {
        return Err(format!("specialization id {spec_id} is not a 32-bit unsigned integer"));
    }
    let mut rebuilt = words[..5].to_vec();
    for &(at, wc) in &insts {
        if at == dec_at {
            continue;
        }
        if at == def_at {
            rebuilt.extend_from_slice(&[SPIRV_OP_CONSTANT | (4 << 16), ty, target, value]);
            continue;
        }
        rebuilt.extend_from_slice(&words[at..at + wc]);
    }
    *words = rebuilt;
    Ok(())
}

/// The binding of the module's constant blob, the one descriptor of its kernel's ConstantBlob
/// source. More than one is refused.
fn constant_blob_binding(layout: &m2v::pipeline::PipelineLayout) -> Result<Option<u32>, String> {
    use m2v::pipeline::{BindingSource as B, Stage, SyntheticBinding};
    let mut found = None;
    for set in &layout.sets {
        for binding in &set.bindings {
            if let B::Synthetic {
                stage: Stage::Kernel,
                binding: SyntheticBinding::ConstantBlob,
            } = binding.source
            {
                if found.replace(binding.binding).is_some() {
                    return Err("the module binds more than one constant blob".to_string());
                }
            }
        }
    }
    Ok(found)
}

#[allow(clippy::too_many_arguments)]
fn translate_render_pair(
    vs_bitcode: *const c_void,
    vs_bytes: usize,
    vs_entry: *const c_char,
    vs_consts: *const rn_air_const,
    vs_nconsts: u32,
    fs_bitcode: *const c_void,
    fs_bytes: usize,
    fs_entry: *const c_char,
    fs_consts: *const rn_air_const,
    fs_nconsts: u32,
    rs: *const rn_air_render_state,
    vs_links: &[rn_air_linked_function],
    fs_links: &[rn_air_linked_function],
    vs_libraries: &[DynamicLibrary],
    fs_libraries: &[DynamicLibrary],
) -> Result<((Vec<u32>, Reflection), (Vec<u32>, Reflection)), String> {
    let vs_name = if vs_entry.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(vs_entry) }.to_string_lossy().into_owned()
    };
    let fs_name = if fs_entry.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(fs_entry) }.to_string_lossy().into_owned()
    };
    let Some(profile) = profile() else {
        return Err(
            "no Vulkan device description: the RADV ICD was not found (set RN_AIR_VK_ICD)"
                .to_string(),
        );
    };
    let vs_code = unsafe { std::slice::from_raw_parts(vs_bitcode as *const u8, vs_bytes) };
    let fs_code = unsafe { std::slice::from_raw_parts(fs_bitcode as *const u8, fs_bytes) };
    let vs_linked_defs = vs_links.iter().map(linked_definition).collect::<Result<Vec<_>, _>>()?;
    let fs_linked_defs = fs_links.iter().map(linked_definition).collect::<Result<Vec<_>, _>>()?;

    let mut vs_desc = EntryDescriptor::new(vs_code, EntryRef::Name(&vs_name));
    vs_desc.constants = function_constants(vs_code, vs_consts, vs_nconsts)?;
    vs_desc.linked = make_linked_sources(&vs_linked_defs);
    vs_desc.dynamic_libraries = vs_libraries;
    let mut vs_inputs = LoweringInputs::new();
    vs_inputs.direct_storage_buffers = true;
    let (vs_compiled, _) = profile.compile_entry(&vs_desc, &vs_inputs, &Budget::standard());
    let vs_fn = vs_compiled.map_err(|e| format!("vertex {vs_name}: {e}"))?;

    let mut fs_desc = EntryDescriptor::new(fs_code, EntryRef::Name(&fs_name));
    fs_desc.constants = function_constants(fs_code, fs_consts, fs_nconsts)?;
    fs_desc.linked = make_linked_sources(&fs_linked_defs);
    fs_desc.dynamic_libraries = fs_libraries;
    let (fs_compiled, _) = if rs.is_null() {
        profile.compile_fragment_for_vertex(&fs_desc, &vs_fn, None, true, &Budget::standard())
    } else {
        let (attachments, rounding, depth_or_stencil, sample_count, rasterization_enabled, alpha_to_coverage, call_depth) =
            parse_render_state(rs)?;
        let pass = m2v::pipeline::FragmentPass::standalone(
            &attachments,
            depth_or_stencil,
            sample_count,
            rasterization_enabled,
            alpha_to_coverage,
            1,
            call_depth,
            rounding,
        );
        profile.compile_fragment_for_vertex(
            &fs_desc,
            &vs_fn,
            Some(&pass),
            true,
            &Budget::standard(),
        )
    };
    let fs_fn = fs_compiled.map_err(|e| format!("fragment {fs_name}: {e}"))?;

    let mut pair = profile
        .link_render_pair(&vs_fn, &fs_fn)
        .map_err(|e| format!("{vs_name}+{fs_name}: link: {e}"))?;
    check_layout_supported(&pair.vertex.layout, RN_AIR_VERTEX, false)
        .map_err(|e| format!("vertex {vs_name}: {e}"))?;
    check_layout_supported(&pair.fragment.layout, RN_AIR_FRAGMENT, false)
        .map_err(|e| format!("fragment {fs_name}: {e}"))?;
    let (v_dec, v_heap) = bindless::remap_sets_and_heap(&mut pair.vertex.words, 0, &pair.vertex.layout)
        .map_err(|e| format!("vertex {vs_name}: {e}"))?;
    let (f_dec, f_heap) = bindless::remap_sets_and_heap(&mut pair.fragment.words, 1, &pair.fragment.layout)
        .map_err(|e| format!("fragment {fs_name}: {e}"))?;
    let v_refl = reflect(&vs_fn, &pair.vertex, RN_AIR_VERTEX, &v_dec, v_heap, false);
    let f_refl = reflect(&fs_fn, &pair.fragment, RN_AIR_FRAGMENT, &f_dec, f_heap, false);
    v_refl.check_binding_count(&vs_name)?;
    f_refl.check_binding_count(&fs_name)?;
    Ok(((pair.vertex.words, v_refl), (pair.fragment.words, f_refl)))
}

fn parse_render_state(
    rs: *const rn_air_render_state,
) -> Result<
    (
        [Option<m2v::pipeline::ColorAttachmentDescriptor>; 8],
        m2v::metal::TextureWriteRoundingMode,
        bool,
        u32,
        bool,
        bool,
        u32,
    ),
    String,
> {
    let rs = unsafe { &*rs };
    if rs.nattachments > 8 || (!rs.attachments.is_null() && rs.nattachments == 0) {
        return Err("the render state names a bad attachment list".to_string());
    }
    let mut attachments: [Option<m2v::pipeline::ColorAttachmentDescriptor>; 8] =
        [None, None, None, None, None, None, None, None];
    if !rs.attachments.is_null() {
        for i in 0..rs.nattachments as usize {
            let a = unsafe { &*rs.attachments.add(i) };
            let pf = m2v::metal::PixelFormat::try_from(a.pixel_format)
                .map_err(|e| format!("color attachment {i}: pixel format: {e}"))?;
            if pf == m2v::metal::PixelFormat::Invalid {
                continue;
            }
            attachments[i] = Some(m2v::pipeline::ColorAttachmentDescriptor::of_metal(
                pf,
                a.blending_enabled != 0,
                enum_of::<m2v::metal::BlendFactor>(a.src_rgb, "source RGB blend factor", i)?,
                enum_of::<m2v::metal::BlendFactor>(a.dst_rgb, "destination RGB blend factor", i)?,
                enum_of::<m2v::metal::BlendOperation>(a.op_rgb, "RGB blend operation", i)?,
                enum_of::<m2v::metal::BlendFactor>(a.src_a, "source alpha blend factor", i)?,
                enum_of::<m2v::metal::BlendFactor>(a.dst_a, "destination alpha blend factor", i)?,
                enum_of::<m2v::metal::BlendOperation>(a.op_a, "alpha blend operation", i)?,
                color_write_mask(a.write_mask)?,
            ));
        }
    }
    let rounding =
        m2v::metal::TextureWriteRoundingMode::from_raw(u64::from(rs.texture_write_rounding))
            .map_err(|e| format!("texture write rounding mode: {e}"))?;
    Ok((
        attachments,
        rounding,
        rs.depth_or_stencil != 0,
        rs.raster_sample_count,
        rs.rasterization_enabled != 0,
        rs.alpha_to_coverage != 0,
        rs.max_call_stack_depth,
    ))
}

/// The lowering inputs of one translation. A kernel or a vertex function, and any function
/// translated without render state, compiles under the defaults (fixed-function vertex fetch,
/// no pipeline state). A fragment function of a render pipeline compiles under the state the
/// plug-in's descriptor states: its color attachments decide the color writes and the
/// framebuffer-fetch form, its sample count the multisampled forms.
fn lowering_inputs(
    profile: &m2v::device::DeviceProfile,
    descriptor: &EntryDescriptor<'_>,
    stage: c_int,
    rs: *const rn_air_render_state,
) -> Result<LoweringInputs, String> {
    if rs.is_null() || stage != RN_AIR_FRAGMENT {
        return Ok(LoweringInputs::new());
    }
    let (
        attachments,
        rounding,
        depth_or_stencil,
        sample_count,
        rasterization_enabled,
        alpha_to_coverage,
        call_depth,
    ) = parse_render_state(rs)?;
    let pass = m2v::pipeline::FragmentPass::standalone(
        &attachments,
        depth_or_stencil,
        sample_count,
        rasterization_enabled,
        alpha_to_coverage,
        1,
        call_depth,
        rounding,
    );
    profile
        .fragment_entry_inputs(descriptor, &pass, &Budget::standard())
        .map_err(|e| format!("render state: {e}"))
}

fn enum_of<T>(raw: u32, what: &str, attachment: usize) -> Result<T, String>
where
    T: TryFrom<u32>,
    T::Error: std::fmt::Display,
{
    T::try_from(raw).map_err(|e| format!("color attachment {attachment}: {what}: {e}"))
}

fn color_write_mask(raw: u32) -> Result<m2v::metal::ColorWriteMask, String> {
    m2v::metal::ColorWriteMask::try_from(raw)
        .map_err(|e| format!("color write mask: {e}"))
}

#[derive(Clone)]
struct CachedFcDecl {
    index: u32,
    name: String,
    data_type: Option<m2v::metal::DataType>,
}

static FC_DECL_CACHE: OnceLock<Mutex<std::collections::HashMap<(u64, usize), std::sync::Arc<[CachedFcDecl]>>>> =
    OnceLock::new();

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn cached_fc_decls(code: &[u8]) -> Result<std::sync::Arc<[CachedFcDecl]>, String> {
    let key = (fnv1a_64(code), code.len());
    let cache = FC_DECL_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Some(hit) = cache.lock().unwrap().get(&key).cloned() {
        return Ok(hit);
    }
    let Ok((_wrapper, stream)) = m2v_air::container::bitcode_stream(code) else {
        return Err("the bitcode is not a wrapper or a raw stream".to_string());
    };
    let mut meter = m2v_air::budget::Meter::new(&Budget::standard());
    let decoded = m2v_air::decode(stream, &mut meter)
        .map_err(|e| format!("function constants: the AIR does not decode: {e}"))?;
    let decls: std::sync::Arc<[CachedFcDecl]> = decoded
        .abi
        .function_constants
        .iter()
        .map(|d| CachedFcDecl {
            index: d.index,
            name: d.name.to_string(),
            data_type: d
                .data_type
                .or_else(|| data_type_named(&d.type_name.to_string())),
        })
        .collect::<Vec<_>>()
        .into();
    let mut guard = cache.lock().unwrap();
    if guard.len() >= 256 {
        guard.clear();
    }
    guard.insert(key, decls.clone());
    Ok(decls)
}

/// The `MTLFunctionConstantValues` of one translation: each rn_air_const paired with the
/// constant the AIR declares (by index, or by name when the index is negative), typed by the
/// declaration's own `MTLDataType` or its MSL type name. The bytes go over as Metal lays them
/// out: components packed little-endian, no padding.
fn function_constants(
    code: &[u8],
    consts: *const rn_air_const,
    nconsts: u32,
) -> Result<m2v::library::FunctionConstantValues, String> {
    use m2v::library::{FunctionConstantValue, FunctionConstantValues};
    let mut values = FunctionConstantValues::defaults();
    if nconsts == 0 {
        return Ok(values);
    }
    if consts.is_null() {
        return Err("function constants were counted but not given".to_string());
    }
    let decls = cached_fc_decls(code)?;
    for i in 0..nconsts as usize {
        let c = unsafe { &*consts.add(i) };
        if c.data.is_null() || c.size == 0 {
            return Err(format!("function constant {i} has no bytes"));
        }
        let decl = if c.index >= 0 {
            decls.iter().find(|d| d.index == c.index as u32)
        } else if !c.name.is_null() {
            let name = unsafe { CStr::from_ptr(c.name) }.to_string_lossy();
            decls.iter().find(|d| d.name == name.as_ref())
        } else {
            None
        };
        let Some(decl) = decl else {
            // Metal's MTLFunctionConstantValues ignores constants the function does not declare:
            // callers routinely share one constant table across a vertex/fragment pair.
            continue;
        };
        let ty = decl.data_type.ok_or_else(|| {
            format!(
                "function constant {} has a type this translator cannot name",
                decl.index
            )
        })?;
        let bytes = unsafe { std::slice::from_raw_parts(c.data as *const u8, c.size as usize) };
        values = values.with_index(
            decl.index,
            FunctionConstantValue::new(ty, bytes.to_vec().into_boxed_slice()),
        );
    }
    Ok(values)
}

/// The `MTLDataType` an MSL type name spells, for the scalar and vector forms a function
/// constant takes. `None` for the forms this ABI cannot carry (matrices, structs, arrays,
/// textures, pointers).
fn data_type_named(name: &str) -> Option<m2v::metal::DataType> {
    use m2v::metal::DataType as D;
    Some(match name {
        "bool" => D::Bool,
        "bool2" => D::Bool2,
        "bool3" => D::Bool3,
        "bool4" => D::Bool4,
        "char" => D::Char,
        "char2" => D::Char2,
        "char3" => D::Char3,
        "char4" => D::Char4,
        "uchar" => D::UChar,
        "uchar2" => D::UChar2,
        "uchar3" => D::UChar3,
        "uchar4" => D::UChar4,
        "short" => D::Short,
        "short2" => D::Short2,
        "short3" => D::Short3,
        "short4" => D::Short4,
        "ushort" => D::UShort,
        "ushort2" => D::UShort2,
        "ushort3" => D::UShort3,
        "ushort4" => D::UShort4,
        "int" => D::Int,
        "int2" => D::Int2,
        "int3" => D::Int3,
        "int4" => D::Int4,
        "uint" => D::UInt,
        "uint2" => D::UInt2,
        "uint3" => D::UInt3,
        "uint4" => D::UInt4,
        "long" => D::Long,
        "long2" => D::Long2,
        "long3" => D::Long3,
        "long4" => D::Long4,
        "ulong" => D::ULong,
        "ulong2" => D::ULong2,
        "ulong3" => D::ULong3,
        "ulong4" => D::ULong4,
        "half" => D::Half,
        "half2" => D::Half2,
        "half3" => D::Half3,
        "half4" => D::Half4,
        "bfloat" => D::BFloat,
        "bfloat2" => D::BFloat2,
        "bfloat3" => D::BFloat3,
        "bfloat4" => D::BFloat4,
        "float" => D::Float,
        "float2" => D::Float2,
        "float3" => D::Float3,
        "float4" => D::Float4,
        _ => return None,
    })
}

/// Check that the linked module's descriptor layout and push constants fit RedNaviMTL's runtime
/// model: per-stage Set 0 (remapped to 0/1/3), canonical Set 2 bindless descriptor heap (m2v Set 1),
/// synthetic runtime tables, and <= 128-byte push constant ranges on any stage.
fn check_layout_supported(
    layout: &m2v::pipeline::PipelineLayout,
    _stage: c_int,
    allow_sidecar: bool,
) -> Result<(), String> {
    use m2v::pipeline::{BindingSource as B, Stage, SyntheticBinding as S};
    for range in &layout.push_constants {
        if range.offset.saturating_add(range.size) > 128 {
            return Err(format!(
                "push constant range {}..{} exceeds 128-byte Vulkan guarantee",
                range.offset,
                range.offset.saturating_add(range.size)
            ));
        }
    }
    for set in &layout.sets {
        if set.set == 1 {
            for binding in &set.bindings {
                let B::Heap(class) = binding.source else {
                    return Err(format!(
                        "set 1 binding {} is not a bindless heap array ({binding:?})",
                        binding.binding
                    ));
                };
                if bindless::canonical_heap_binding(class).is_none() {
                    return Err(format!(
                        "set 1 binding {} uses an unsupported heap class ({class:?})",
                        binding.binding
                    ));
                }
            }
            continue;
        }
        if set.set != 0 {
            return Err(format!(
                "descriptor set {} is not supported by the plug-in",
                set.set
            ));
        }
        for binding in &set.bindings {
            if binding.count == 0 {
                return Err(format!(
                    "binding {} uses an unsized descriptor array; the plug-in requires a fixed descriptor count",
                    binding.binding
                ));
            }
            if binding.count > 1 && binding.ty == m2v::vk::DescriptorType::STORAGE_IMAGE && !allow_sidecar {
                return Err(format!(
                    "binding {} is an array of storage images, which the plug-in binds only as a compute mip chain",
                    binding.binding
                ));
            }
            let unsupported = match binding.source {
                B::Buffer(_)
                | B::Texture(_)
                | B::Sampler(_)
                | B::SeparateTexture { .. }
                | B::SeparateSampler { .. }
                | B::HeapSampler { .. }
                | B::InputAttachment(_)
                | B::AccelerationStructure { .. }
                | B::TileAttachment(_) => false,
                B::Synthetic {
                    binding:
                        S::HandleTable
                        | S::SamplerTable
                        | S::RootTable
                        | S::FunctionTableDirectory
                        | S::ExecutionStatus
                        | S::TessellationFactors
                        | S::PatchIndices
                        | S::ControlPointIndices
                        | S::Imageblock
                        | S::ShadowStencil
                        | S::TileMemory,
                    ..
                } => false,
                B::Synthetic {
                    stage: Stage::Kernel,
                    binding: S::ConstantBlob,
                } if allow_sidecar
                    && binding.count == 1
                    && binding.ty == m2v::vk::DescriptorType::STORAGE_BUFFER =>
                {
                    false
                }
                _ => true,
            };
            if unsupported {
                return Err(format!(
                    "binding {} uses a resource class the plug-in cannot bind ({binding:?})",
                    binding.binding
                ));
            }
        }
    }
    Ok(())
}

// SPIR-V Decoration enumerants the remap and the scan name.
const BUILT_IN_VERTEX_INDEX: u32 = 42;
const BUILT_IN_INSTANCE_INDEX: u32 = 43;
const STORAGE_CLASS_INPUT: u32 = 1;
const STORAGE_CLASS_OUTPUT: u32 = 3;

/// One OpDecorate's target and what it decorates, collected for the set remap and the scan.
pub(crate) struct Decorations {
    /// Variable id -> (word index of its DescriptorSet literal, the set it had).
    pub(crate) set_literal_at: BTreeMap<u32, (usize, u32)>,
    /// Variable ids carrying an InputAttachmentIndex decoration.
    pub(crate) input_attachments: std::collections::BTreeSet<u32>,
    /// Variable id -> Location literal.
    pub(crate) locations: BTreeMap<u32, u32>,
    /// Variable id -> BuiltIn literal.
    pub(crate) builtins: BTreeMap<u32, u32>,
    /// Variable id -> storage class of its OpVariable.
    pub(crate) storage: BTreeMap<u32, u32>,
}

/// The stage answers the plug-in reads from the SPIR-V itself: the fragment's color outputs
/// (locations of Output variables) and the vertex stage's index builtins.
fn scan_stage_io(d: &Decorations, fragment: bool) -> (Vec<u32>, bool, bool) {
    let mut render_targets: Vec<u32> = if fragment {
        d.locations
            .iter()
            .filter(|(id, _)| d.storage.get(*id) == Some(&STORAGE_CLASS_OUTPUT))
            .map(|(_, loc)| *loc)
            .collect()
    } else {
        Vec::new()
    };
    render_targets.sort_unstable();
    render_targets.dedup();
    // The index builtins decorate Input variables of the vertex stage.
    let is_input = |id: &u32| d.storage.get(id) == Some(&STORAGE_CLASS_INPUT);
    let uses_vertex_index = d
        .builtins
        .iter()
        .any(|(id, b)| is_input(id) && *b == BUILT_IN_VERTEX_INDEX);
    let uses_instance_index = d
        .builtins
        .iter()
        .any(|(id, b)| is_input(id) && *b == BUILT_IN_INSTANCE_INDEX);
    (render_targets, uses_vertex_index, uses_instance_index)
}

/// The kernel-info view of a compiled function and its linked module.
fn reflect(
    function: &m2v::library::CompiledFunction,
    module: &m2v::pipeline::StandaloneModule,
    stage: c_int,
    decorations: &Decorations,
    uses_heap: bool,
    want_sidecar: bool,
) -> Reflection {
    let mut bindings = Vec::new();
    // Reflect set 0 (per-stage descriptors + synthetic tables). Set 1 (m2v's handle heap) is
    // remapped to RedNaviMTL's fixed canonical Set 2 layout and signalled with RN_AIR_HEAP_MARKER.
    for descriptor_set in &module.layout.sets {
        if descriptor_set.set != 0 {
            continue;
        }
        for binding in &descriptor_set.bindings {
            reflect_binding(binding, function.slots(), &mut bindings);
        }
    }
    reflect_threadgroup(function, &mut bindings);
    if uses_heap {
        bindings.push(rn_air_binding {
            metal_index: bindless::RN_VK_HEAP_SET,
            binding: bindless::RN_HEAP_BINDING_COUNT,
            kind: bindless::RN_AIR_HEAP_MARKER,
            ..Default::default()
        });
    }
    bindless::reflect_push_fields(
        function,
        stage == RN_AIR_KERNEL,
        stage == RN_AIR_KERNEL && want_sidecar,
        &mut bindings,
    );
    let mut local_size = [0u32; 3];
    scan_local_size(&module.words, &mut local_size);
    let push_bytes = module
        .layout
        .push_constants
        .iter()
        .map(|range| range.offset + range.size)
        .max()
        .unwrap_or(0);
    let (render_targets, uses_vertex_index, uses_instance_index) =
        scan_stage_io(decorations, stage == RN_AIR_FRAGMENT);
    Reflection {
        bindings,
        set: if stage == RN_AIR_FRAGMENT { 1 } else { 0 },
        local_size,
        push_bytes,
        render_targets,
        uses_vertex_index,
        uses_instance_index,
        required_subgroup_size: function.required_subgroup_size().unwrap_or(0),
        requires_full_subgroups: function.requires_full_subgroups(),
        kernel_facts: (stage == RN_AIR_KERNEL).then(|| kernel_facts(function)),
    }
}

/// The static threadgroup bytes as Metal reports them (rounded up to 16, its threadgroup
/// memory's granularity) and the least of the function's thread caps: its
/// `[[max_total_threads_per_threadgroup(n)]]` and the product of a required work-group size.
fn kernel_facts(function: &m2v::library::CompiledFunction) -> [u32; 2] {
    let static_bytes = function.static_threadgroup_bytes().saturating_add(15) & !15;
    let required = function
        .required_work_group_size()
        .map(|[x, y, z]| x.saturating_mul(y).saturating_mul(z));
    let cap = [function.max_total_threads_attribute(), required]
        .into_iter()
        .flatten()
        .filter(|&n| n > 0)
        .min()
        .unwrap_or(0);
    [u32::try_from(static_bytes).unwrap_or(u32::MAX), cap]
}

/// rn_air.h's RN_AIR_KERNEL_FACTS: a kernel's `render_target_count` holds it when its
/// `render_target_locations` carry [`Reflection::kernel_facts`].
const RN_AIR_KERNEL_FACTS: u32 = 0x4b46_4143;

/// One layout binding as the plug-in's rn_air_binding entries. A sampled texture and its
/// sampler arrive as two bindings (the separate form this build always lowers to), matching
/// the plug-in's one-descriptor-per-binding model.
fn reflect_binding(
    binding: &m2v::pipeline::DescriptorBinding,
    slots: &BTreeMap<SlotRef, SlotInterface>,
    out: &mut Vec<rn_air_binding>,
) {
    use m2v::pipeline::BindingSource as B;
    let mut b = rn_air_binding {
        binding: binding.binding,
        ..Default::default()
    };
    match binding.source {
        B::Buffer(slot) => {
            let Some(SlotInterface::Buffer(buf)) = slots.get(&slot) else {
                return;
            };
            b.metal_index = slot.index;
            b.kind = match buf.kind {
                m2v::pipeline::BufferKind::VisibleFunctionTable => bindless::RN_AIR_VISIBLE_FUNC_TABLE,
                m2v::pipeline::BufferKind::IntersectionFunctionTable => {
                    bindless::RN_AIR_INTERSECTION_FUNC_TABLE
                }
                _ if binding.ty == m2v::vk::DescriptorType::UNIFORM_BUFFER => RN_AIR_UNIFORM_BUFFER,
                _ => RN_AIR_BUFFER,
            };
            b.writable = u32::from(buf.access.write);
        }
        B::Texture(slot) => {
            let Some(SlotInterface::Texture(tex)) = slots.get(&slot) else {
                return;
            };
            // A read/write texture is a storage image; anything else sampled goes through the
            // separate form and does not reach here.
            b.metal_index = slot.index;
            b.kind = if tex.access.write {
                RN_AIR_STORAGE_IMAGE
            } else {
                RN_AIR_TEXTURE
            };
            b.dim = texture_dim(tex.texture_type);
            b.writable = u32::from(tex.access.write);
        }
        B::Sampler(slot) => {
            let Some(SlotInterface::Sampler(_)) = slots.get(&slot) else {
                return;
            };
            b.metal_index = slot.index;
            b.kind = RN_AIR_SAMPLER;
        }
        B::SeparateTexture { texture, .. } => {
            let Some(SlotInterface::Texture(tex)) = slots.get(&texture) else {
                return;
            };
            b.metal_index = texture.index;
            b.kind = RN_AIR_TEXTURE;
            b.dim = texture_dim(tex.texture_type);
        }
        B::SeparateSampler { sampler, .. } | B::HeapSampler { sampler, .. } => match sampler.sampler {
            m2v::pipeline::SamplerRef::Slot(index) => {
                b.metal_index = index;
                b.kind = RN_AIR_SAMPLER;
            }
            m2v::pipeline::SamplerRef::Constexpr(words) => {
                b.kind = RN_AIR_STATIC_SAMPLER;
                if let Some(s) = SamplerState::from_words(words) {
                    fill_sampler(&mut b, &s, sampler.unnormalized);
                }
            }
            _ => return, // a sampler reference kind this build does not know
        },
        B::InputAttachment(color) => {
            b.metal_index = color;
            b.kind = RN_AIR_COLOR_INPUT;
        }
        B::AccelerationStructure { slot, level } => {
            b.metal_index = slot.index;
            b.kind = bindless::RN_AIR_ACCELERATION_STRUCTURE;
            b.dim = match level {
                m2v::pipeline::AccelerationStructureLevel::Primitive => 0,
                m2v::pipeline::AccelerationStructureLevel::Instance => 1,
                _ => 0,
            };
        }
        B::TileAttachment(color) => {
            b.metal_index = color;
            b.kind = bindless::RN_AIR_TILE_ATTACHMENT;
            b.writable = 1;
            b.dim = 1; // 2D
        }
        B::Synthetic {
            binding: synth, ..
        } => {
            use m2v::pipeline::SyntheticBinding as S;
            match synth {
                S::HandleTable => b.kind = bindless::RN_AIR_HANDLE_TABLE,
                S::SamplerTable => b.kind = bindless::RN_AIR_SAMPLER_TABLE,
                S::RootTable => b.kind = bindless::RN_AIR_ROOT_TABLE,
                S::FunctionTableDirectory => b.kind = bindless::RN_AIR_FUNC_TABLE_DIR,
                S::ExecutionStatus => {
                    b.kind = bindless::RN_AIR_EXEC_STATUS;
                    b.writable = 1;
                }
                S::TessellationFactors => {
                    b.kind = bindless::RN_AIR_TESS_FACTORS;
                    b.metal_index = 0;
                }
                S::PatchIndices => {
                    b.kind = bindless::RN_AIR_TESS_FACTORS;
                    b.metal_index = 1;
                }
                S::ControlPointIndices => {
                    b.kind = bindless::RN_AIR_TESS_FACTORS;
                    b.metal_index = 2;
                }
                S::Imageblock => {
                    b.kind = bindless::RN_AIR_IMAGEBLOCK;
                    b.metal_index = 0;
                    b.writable = 1;
                }
                S::TileMemory => {
                    b.kind = bindless::RN_AIR_IMAGEBLOCK;
                    b.metal_index = 1;
                    b.writable = 1;
                }
                S::ShadowStencil => {
                    b.kind = bindless::RN_AIR_SHADOW_STENCIL;
                    b.writable = 1;
                }
                // ConstantBlob is reported through rn_air_compute_resources sidecar.
                S::ConstantBlob => return,
                _ => return,
            }
        }
        _ => return,
    }
    out.push(b);
}

/// The `[[threadgroup(n)]]` arguments of a kernel as kind-7 bindings: no descriptor, the
/// Metal index in `metal_index`, the byte length 0 (the new model takes it as a runtime
/// fact, which rn_air_translate_stage_tg reports).
fn reflect_threadgroup(
    function: &m2v::library::CompiledFunction,
    out: &mut Vec<rn_air_binding>,
) {
    for arg in function.threadgroup_arguments() {
        out.push(rn_air_binding {
            metal_index: arg.index,
            kind: RN_AIR_THREADGROUP_BUFFER,
            ..Default::default()
        });
    }
}

/// The sampler half of an rn_air_binding from the AIR's own decoded state.
fn fill_sampler(b: &mut rn_air_binding, s: &SamplerState, unnormalized: bool) {
    b.min_filter = filter_code(s.min_filter);
    b.mag_filter = filter_code(s.mag_filter);
    b.mip_filter = mip_filter_code(s.mip_filter);
    b.address = [
        address_code(s.address_s),
        address_code(s.address_t),
        address_code(s.address_r),
    ];
    // metal2vulkan normalizes pixel coordinates in-shader whenever Vulkan's unnormalized sampler
    // cannot represent the sample; only request VK unnormalizedCoordinates when m2v chose it.
    b.pixel_coords = u32::from(unnormalized);
    b.border = border_code(s.border_color);
    b.lod_min = s.lod_min_clamp.to_f32();
    b.lod_max = s.lod_max_clamp.to_f32();
    // The rest of the state rides in `dim`, which rn_air.h leaves unused for a static sampler
    // (RN_AIR_SAMPLER_EXT): the compare function in MTLCompareFunction's values, the maximum
    // anisotropy and the reduction. Whether the sampler compares at all is in the SPIR-V (a Dref
    // instruction), not here.
    b.dim = RN_AIR_SAMPLER_EXT
        | compare_code(s.compare)
        | (s.max_anisotropy.clamp(1, 16) << 4)
        | (reduction_code(s.reduction) << 9);
}

/// rn_air.h's RN_AIR_SAMPLER_EXT: a static sampler's `dim` carries its extended state.
const RN_AIR_SAMPLER_EXT: u32 = 0x8000_0000;

/// A constexpr sampler's compare function as MTLCompareFunction numbers it (never 0, less 1,
/// equal 2, less-equal 3, greater 4, not-equal 5, greater-equal 6, always 7). No function stated
/// is Metal's default, never.
fn compare_code(c: CompareFunction) -> u32 {
    match c {
        CompareFunction::None | CompareFunction::Never => 0,
        CompareFunction::Less => 1,
        CompareFunction::Equal => 2,
        CompareFunction::LessEqual => 3,
        CompareFunction::Greater => 4,
        CompareFunction::NotEqual => 5,
        CompareFunction::GreaterEqual => 6,
        CompareFunction::Always => 7,
    }
}

fn reduction_code(r: Reduction) -> u32 {
    match r {
        Reduction::WeightedAverage => 0,
        Reduction::Minimum => 1,
        Reduction::Maximum => 2,
    }
}

fn filter_code(f: Filter) -> u32 {
    match f {
        Filter::Nearest => 0,
        // rn_air.h has no bicubic code; the SPIR-V carries what the sampler does, this field
        // only feeds the plug-in's runtime sampler state.
        Filter::Linear | Filter::Bicubic => 1,
    }
}

fn mip_filter_code(f: MipFilter) -> u32 {
    match f {
        MipFilter::None => 0,
        MipFilter::Nearest => 1,
        MipFilter::Linear => 2,
    }
}

fn address_code(a: AddressMode) -> u32 {
    match a {
        AddressMode::ClampToZero => 0,
        AddressMode::ClampToEdge => 1,
        AddressMode::Repeat => 2,
        AddressMode::MirroredRepeat => 3,
        AddressMode::ClampToBorder => 4,
    }
}

fn border_code(b: BorderColor) -> u32 {
    match b {
        BorderColor::TransparentBlack => 0,
        BorderColor::OpaqueBlack => 1,
        BorderColor::OpaqueWhite => 2,
    }
}

/// The dim code of rn_air.h for a Metal texture type: the dimension in the low bits, the
/// arrayed flag in bit 3 (+8), and the multisampled flag in bit 4 (+16).
fn texture_dim(ty: m2v::metal::TextureType) -> u32 {
    use m2v::metal::TextureType as T;
    let (dim, arrayed, ms) = match ty {
        T::Type1D => (0, false, false),
        T::Type1DArray => (0, true, false),
        T::Type2D => (1, false, false),
        T::Type2DMultisample => (1, false, true),
        T::Type2DArray => (1, true, false),
        T::Type2DMultisampleArray => (1, true, true),
        T::Type3D => (2, false, false),
        T::Cube => (3, false, false),
        T::CubeArray => (3, true, false),
        T::TextureBuffer => (4, false, false),
    };
    dim | if arrayed { 8 } else { 0 } | if ms { 16 } else { 0 }
}

/// Read `OpExecutionMode <entry> LocalSize x y z` out of the SPIR-V words: opcode 16, mode 17.
fn scan_local_size(words: &[u32], out: &mut [u32; 3]) {
    let mut i = 5usize; // past the header
    while i < words.len() {
        let wc = (words[i] >> 16) as usize;
        if wc == 0 {
            break;
        }
        if (words[i] & 0xffff) == 16 && wc >= 6 {
            // OpExecutionMode: operands are entry-point id, mode, then mode literals.
            if words[i + 2] == 17 {
                out[0] = words[i + 3];
                out[1] = words[i + 4];
                out[2] = words[i + 5];
            }
        }
        i += wc;
    }
}

/// Fill the plug-in's kernel info from what the compile reported.
fn fill_info(info: *mut rn_air_kernel_info, reflection: &Reflection) {
    let out = unsafe { &mut *info };
    let count = reflection.bindings.len();
    out.bindings[..count].copy_from_slice(&reflection.bindings);
    out.binding_count = count as u32;
    out.local_size = reflection.local_size;
    out.local_size_spec_ids = [0, 1, 2];
    out.dispatch_push_bytes = reflection.push_bytes;
    out.set = reflection.set;
    out.render_target_count = reflection.render_targets.len().min(8) as u32;
    out.render_target_locations = [0; 8];
    for (i, loc) in reflection.render_targets.iter().take(8).enumerate() {
        out.render_target_locations[i] = *loc;
    }
    if let Some(facts) = reflection.kernel_facts {
        // A kernel has no render targets: the fields carry its facts instead.
        out.render_target_count = RN_AIR_KERNEL_FACTS;
        out.render_target_locations[0] = facts[0];
        out.render_target_locations[1] = facts[1];
    }
    out.uses_vertex_index = u32::from(reflection.uses_vertex_index);
    out.uses_instance_index = u32::from(reflection.uses_instance_index);
    out.required_subgroup_size = reflection.required_subgroup_size;
    out.requires_full_subgroups = u32::from(reflection.requires_full_subgroups);
}

unsafe fn set_error(err: *mut c_char, errlen: usize, text: &str) {
    if err.is_null() || errlen == 0 {
        return;
    }
    let bytes = text.as_bytes();
    let n = bytes.len().min(errlen - 1);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), err as *mut u8, n);
    *err.add(n) = 0;
}

#[cfg(test)]
mod tg_tests {
    use super::*;

    // A kernel's words: a 32-bit unsigned type (id 1), a grid local size specialization (SpecId 0, id 2 = 8) and a
    // threadgroup length specialization (SpecId 3, id 3 = 0), each decorated once.
    fn module() -> Vec<u32> {
        vec![
            0x0723_0203, 0x0001_0500, 0, 10, 0,
            (4 << 16) | SPIRV_OP_TYPE_INT, 1, 32, 0,
            (4 << 16) | SPIRV_OP_SPEC_CONSTANT, 1, 2, 8,
            (4 << 16) | SPIRV_OP_SPEC_CONSTANT, 1, 3, 0,
            (4 << 16) | SPIRV_OP_DECORATE, 2, SPIRV_DECORATION_SPEC_ID, 0,
            (4 << 16) | SPIRV_OP_DECORATE, 3, SPIRV_DECORATION_SPEC_ID, 3,
        ]
    }

    #[test]
    fn bake_keeps_the_local_size_and_only_the_length_becomes_a_constant() {
        let mut words = module();
        bake_spec_constant(&mut words, 3, 48).unwrap();
        let mut expected = module()[..5].to_vec();
        expected.extend_from_slice(&[
            (4 << 16) | SPIRV_OP_TYPE_INT, 1, 32, 0,
            (4 << 16) | SPIRV_OP_SPEC_CONSTANT, 1, 2, 8,
            (4 << 16) | SPIRV_OP_CONSTANT, 1, 3, 48,
            (4 << 16) | SPIRV_OP_DECORATE, 2, SPIRV_DECORATION_SPEC_ID, 0,
        ]);
        assert_eq!(words, expected);
    }

    #[test]
    fn bake_refuses_a_missing_duplicate_or_signed_constant() {
        let mut words = module();
        assert!(bake_spec_constant(&mut words, 5, 16).is_err());
        let mut twice = module();
        twice.extend_from_slice(&[(4 << 16) | SPIRV_OP_DECORATE, 3, SPIRV_DECORATION_SPEC_ID, 3]);
        assert!(bake_spec_constant(&mut twice, 3, 16).is_err());
        let mut signed = module();
        signed[7] = 1;
        assert!(bake_spec_constant(&mut signed, 3, 16).is_err());
        assert_eq!(words, module());
    }

    #[test]
    fn tg_lengths_round_check_slots_and_limit() {
        let declared = [(0u32, 3u32), (1, 4)];
        let one = |index, bytes| rn_air_tg { index, bytes };
        assert_eq!(tg_lengths(&declared, &[one(0, 17)], 32768).unwrap(), vec![(0, 3, 32), (1, 4, 0)]);
        assert_eq!(tg_lengths(&declared, &[], 32768).unwrap(), vec![(0, 3, 0), (1, 4, 0)]);
        assert!(tg_lengths(&declared, &[one(2, 16)], 32768).is_err());
        assert!(tg_lengths(&declared, &[one(0, 16), one(0, 16)], 32768).is_err());
        assert!(tg_lengths(&declared, &[one(32, 16)], 32768).is_err());
        assert!(tg_lengths(&declared, &[one(0, 20000), one(1, 20000)], 32768).is_err());
        assert!(tg_lengths(&declared, &[one(0, u32::MAX)], 32768).is_err());
    }
}
