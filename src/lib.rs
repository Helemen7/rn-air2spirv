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
use m2v::pipeline::{EntryDescriptor, EntryRef, LoweringInputs, SlotInterface, SlotRef};
use m2v_air::abi::{
    AddressMode, BorderColor, Filter, MipFilter, SamplerState,
};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::{Condvar, Mutex, OnceLock};

mod vkdesc;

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

/// A dynamic [[threadgroup(index)]] byte length the application asked for (rn_air.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct rn_air_tg {
    pub index: u32,
    pub bytes: u32,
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
fn device() -> Option<&'static Device> {
    static DEVICE: OnceLock<Option<Device>> = OnceLock::new();
    DEVICE
        .get_or_init(|| {
            let description = vkdesc::describe()?;
            let mut policy = DevicePolicy::default();
            if std::env::var("RN_AIR_UNSAFE_NO_CONTAINMENT").as_deref() == Ok("1") {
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
        rs,
    ) {
        Ok(((vw, vr), (fw, fr))) => {
            fill_info(vs_info, &vr, &vw);
            fill_info(fs_info, &fr, &fw);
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
    )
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
    vkdesc::set_borrowed(vk_instance, vk_physical_device, vk_get_instance_proc_addr);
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
) -> c_int {
    let _ = (consts, tgs);
    if info.is_null() || spirv.is_null() || spirv_bytes.is_null() {
        set_error(err, errlen, "the plug-in gave no place for the answer");
        return 1;
    }
    if bitcode.is_null() || bytes == 0 {
        set_error(err, errlen, "the function has no bitcode");
        return 1;
    }
    if ntgs != 0 {
        set_error(
            err,
            errlen,
            "dynamic threadgroup lengths are not yet ported to the native translator",
        );
        return 1;
    }
    if !matches!(stage, RN_AIR_KERNEL | RN_AIR_VERTEX | RN_AIR_FRAGMENT) {
        set_error(err, errlen, "unknown stage");
        return 1;
    }
    let _permit = TranslationPermit::acquire();
    match translate(bitcode, bytes, entry, stage, consts, nconsts, rs) {
        Ok((words, reflection)) => {
            fill_info(info, &reflection, &words);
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
}

fn translate(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    stage: c_int,
    consts: *const rn_air_const,
    nconsts: u32,
    rs: *const rn_air_render_state,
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
    let mut inputs = lowering_inputs(profile, &descriptor, stage, rs)?;
    inputs.direct_storage_buffers = true;
    let (compiled, _report) =
        profile.compile_entry(&descriptor, &inputs, &Budget::standard());
    let function = compiled.map_err(|e| format!("{name}: {e}"))?;
    let mut module = profile
        .link_standalone_direct(&function)
        .map_err(|e| format!("{name}: link: {e}"))?;
    // The plug-in binds one descriptor set per stage: vertex and kernel modules keep set 0,
    // fragment modules move their resources to set 1 and framebuffer-fetch inputs to set 3.
    // metal2vulkan numbers its dense bindings from set 0, so the SPIR-V decorations are
    // rewritten here; the layout's binding numbers are unchanged.
    let stage_set = if stage == RN_AIR_FRAGMENT { 1 } else { 0 };
    check_layout_supported(&module.layout, stage)?;
    let decorations = remap_descriptor_sets(&mut module.words, stage_set);
    let reflection = reflect(&function, &module, stage, &decorations);
    Ok((module.words, reflection))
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

    let mut vs_desc = EntryDescriptor::new(vs_code, EntryRef::Name(&vs_name));
    vs_desc.constants = function_constants(vs_code, vs_consts, vs_nconsts)?;
    let mut vs_inputs = LoweringInputs::new();
    vs_inputs.direct_storage_buffers = true;
    let (vs_compiled, _) = profile.compile_entry(&vs_desc, &vs_inputs, &Budget::standard());
    let vs_fn = vs_compiled.map_err(|e| format!("vertex {vs_name}: {e}"))?;

    let mut fs_desc = EntryDescriptor::new(fs_code, EntryRef::Name(&fs_name));
    fs_desc.constants = function_constants(fs_code, fs_consts, fs_nconsts)?;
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
    check_layout_supported(&pair.vertex.layout, RN_AIR_VERTEX)
        .map_err(|e| format!("vertex {vs_name}: {e}"))?;
    check_layout_supported(&pair.fragment.layout, RN_AIR_FRAGMENT)
        .map_err(|e| format!("fragment {fs_name}: {e}"))?;
    let v_dec = remap_descriptor_sets(&mut pair.vertex.words, 0);
    let f_dec = remap_descriptor_sets(&mut pair.fragment.words, 1);
    let v_refl = reflect(&vs_fn, &pair.vertex, RN_AIR_VERTEX, &v_dec);
    let f_refl = reflect(&fs_fn, &pair.fragment, RN_AIR_FRAGMENT, &f_dec);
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

/// Refuse, before any SPIR-V exists, a layout the plug-in's one-descriptor-per-binding model
/// cannot express: the handle heap's second set, descriptor arrays, unbound push constants on
/// graphics stages, and the resource classes rn_air.h has no kind for.
fn check_layout_supported(layout: &m2v::pipeline::PipelineLayout, stage: c_int) -> Result<(), String> {
    use m2v::pipeline::BindingSource as B;
    if stage != RN_AIR_KERNEL && !layout.push_constants.is_empty() {
        return Err(format!(
            "graphics stage needs push constants ({:?}) which the plug-in does not push",
            layout.push_constants
        ));
    }
    for set in &layout.sets {
        if set.set != 0 {
            return Err(format!(
                "descriptor set {} (the handle heap) is not supported by the plug-in",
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
            let unsupported = match binding.source {
                B::Buffer(_) | B::Texture(_) | B::Sampler(_) | B::SeparateTexture { .. }
                | B::SeparateSampler { .. } | B::InputAttachment(_) => false,
                other => {
                    let _ = other;
                    true
                }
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
const DECORATION_LOCATION: u32 = 30;
const DECORATION_DESCRIPTOR_SET: u32 = 34;
const DECORATION_BUILT_IN: u32 = 11;
const DECORATION_INPUT_ATTACHMENT_INDEX: u32 = 43;
const BUILT_IN_VERTEX_INDEX: u32 = 42;
const BUILT_IN_INSTANCE_INDEX: u32 = 43;
const STORAGE_CLASS_INPUT: u32 = 1;
const STORAGE_CLASS_OUTPUT: u32 = 3;

/// One OpDecorate's target and what it decorates, collected for the set remap and the scan.
struct Decorations {
    /// Variable id -> (word index of its DescriptorSet literal, the set it had).
    set_literal_at: BTreeMap<u32, (usize, u32)>,
    /// Variable ids carrying an InputAttachmentIndex decoration.
    input_attachments: std::collections::BTreeSet<u32>,
    /// Variable id -> Location literal.
    locations: BTreeMap<u32, u32>,
    /// Variable id -> BuiltIn literal.
    builtins: BTreeMap<u32, u32>,
    /// Variable id -> storage class of its OpVariable.
    storage: BTreeMap<u32, u32>,
}

/// Walk the module once, collecting the decorations and variable storage classes the answers
/// need, then rewrite every DescriptorSet literal to the stage's set (3 for input attachments).
fn remap_descriptor_sets(words: &mut [u32], stage_set: u32) -> Decorations {
    let mut d = Decorations {
        set_literal_at: BTreeMap::new(),
        input_attachments: Default::default(),
        locations: BTreeMap::new(),
        builtins: BTreeMap::new(),
        storage: BTreeMap::new(),
    };
    let mut i = 5usize; // past the header
    while i < words.len() {
        let wc = (words[i] >> 16) as usize;
        if wc == 0 {
            break;
        }
        let opcode = words[i] & 0xffff;
        match opcode {
            // OpDecorate: target, decoration, literals.
            71 if wc >= 3 => {
                let target = words[i + 1];
                match words[i + 2] {
                    DECORATION_DESCRIPTOR_SET if wc >= 4 => {
                        d.set_literal_at.insert(target, (i + 3, words[i + 3]));
                    }
                    DECORATION_INPUT_ATTACHMENT_INDEX => {
                        d.input_attachments.insert(target);
                    }
                    DECORATION_LOCATION if wc >= 4 => {
                        d.locations.insert(target, words[i + 3]);
                    }
                    DECORATION_BUILT_IN if wc >= 4 => {
                        d.builtins.insert(target, words[i + 3]);
                    }
                    _ => {}
                }
            }
            // OpMemberDecorate has the member index before the decoration; skipped on purpose.
            // OpVariable: result type, result id, storage class.
            59 if wc >= 4 => {
                d.storage.insert(words[i + 2], words[i + 3]);
            }
            _ => {}
        }
        i += wc;
    }
    for (id, (at, original)) in &d.set_literal_at {
        if *original != 0 {
            continue; // a second set (the handle heap) keeps its number
        }
        let new_set = if d.input_attachments.contains(id) {
            3
        } else {
            stage_set
        };
        words[*at] = new_set;
    }
    d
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
) -> Reflection {
    let mut bindings = Vec::new();
    // The layout numbers every statically used descriptor of the function; join each binding to
    // its Metal slot for the kind and access the plug-in reports. Only set 0 exists in a
    // standalone module; a second set is the handle heap, which the plug-in cannot bind.
    for descriptor_set in &module.layout.sets {
        if descriptor_set.set != 0 {
            continue;
        }
        for binding in &descriptor_set.bindings {
            reflect_binding(binding, function.slots(), &mut bindings);
        }
    }
    reflect_threadgroup(function, &mut bindings);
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
    }
}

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
            if buf.kind != m2v::pipeline::BufferKind::Buffer {
                return; // a function table is not a buffer the plug-in binds
            }
            b.metal_index = slot.index;
            b.kind = if binding.ty == m2v::vk::DescriptorType::UNIFORM_BUFFER {
                RN_AIR_UNIFORM_BUFFER
            } else {
                RN_AIR_BUFFER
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
        B::SeparateSampler { sampler, .. } => match sampler.sampler {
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
        // Everything else (combined image samplers, heaps, tile and acceleration resources,
        // synthetic tables) has no rn_air.h kind; check_layout_supported refuses it first.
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
fn fill_info(info: *mut rn_air_kernel_info, reflection: &Reflection, _words: &[u32]) {
    let out = unsafe { &mut *info };
    out.binding_count = 0;
    out.local_size = reflection.local_size;
    out.local_size_spec_ids = [0, 1, 2];
    out.dispatch_push_bytes = reflection.push_bytes;
    out.set = reflection.set;
    out.render_target_count = reflection.render_targets.len().min(8) as u32;
    out.render_target_locations = [0; 8];
    for (i, loc) in reflection.render_targets.iter().take(8).enumerate() {
        out.render_target_locations[i] = *loc;
    }
    out.uses_vertex_index = u32::from(reflection.uses_vertex_index);
    out.uses_instance_index = u32::from(reflection.uses_instance_index);
    out.required_subgroup_size = reflection.required_subgroup_size;
    out.requires_full_subgroups = u32::from(reflection.requires_full_subgroups);
    for b in &reflection.bindings {
        if out.binding_count as usize >= RN_AIR_MAX_BINDINGS {
            break;
        }
        out.bindings[out.binding_count as usize] = *b;
        out.binding_count += 1;
    }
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
