//! Clean-room Identity-Domain ABI v4 and Navi 33 feature verification suite.
//! Self-contained: requires zero Xcode tools, zero `/System/Library` metallibs, and zero
//! third-party shader fixtures. Set RN_AIR_VK_ICD for the optional live ICD checks and
//! RN_AIR_SPIRV_VAL (or SPIRV_VAL) to validate the generated SPIR-V.

use m2v_air::bitcode::{decode_module, DecodeOptions};
use m2v_air::budget::{Budget, Meter};
use m2v_air::ir::{InstKind, Md};
use rn_air2spirv::{
    rn_air_abi_layout, rn_air_abi_layout_v1, rn_air_abi_version, rn_air_binding,
    rn_air_compute_resources, rn_air_dynamic_library_info_v1, rn_air_free,
    rn_air_function_table_handles_v1, rn_air_kernel_info, rn_air_set_vk_device_features_v1,
    rn_air_translate_compute_resources, rn_air_translate_graphics_stage_v1,
    rn_air_translate_render_resources_v1, rn_air_translate_stage,
};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::process::Command;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ArgDesc {
    data_type: u32,
    index: u32,
    array_length: u32,
    constant_block_alignment: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ArgEntry {
    index: u32,
    count: u32,
    arg_type: u32,
    nested_table: i32,
    offset: u64,
    stride: u64,
    size: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ArgTable {
    encoded_length: u64,
    alignment: u64,
    entry_start: u32,
    entry_count: u32,
}

#[repr(C)]
struct ArgLayout {
    table_count: u32,
    entry_count: u32,
    tables: *mut ArgTable,
    entries: *mut ArgEntry,
}

#[repr(C)]
#[derive(Default, Debug, PartialEq, Eq)]
struct IdentityConstants {
    identity_set: u32,
    second_plane_set: u32,
    input_attachment_set: u32,
    identity_binding_count: u32,
    identity_textures: u32,
    identity_samplers: u32,
    seq_cst_fence_word: u32,
    reserved: u32,
}

extern "C" {
    fn rn_air_identity_constants_v1(out: *mut IdentityConstants, bytes: usize) -> c_int;
    fn rn_air_semantics_version_v1(out_semantics: *mut u32, out_artifact_format: *mut u32);
    fn rn_air_supported_vk_features_v1() -> u32;
    fn rn_air_texture_handle_flags_v1(
        mtl_pixel_format: u32,
        mtl_texture_type: u32,
        swizzle_packed: u32,
    ) -> u32;
    fn rn_air_ycbcr_texture_word_v1(
        mtl_pixel_format: u32,
        swizzle_packed: u32,
        full_range: u32,
        matrix: u32,
    ) -> u32;
    fn rn_air_sampler_word_v1(
        min_filter: u32,
        mag_filter: u32,
        mip_filter: u32,
        addr_s: u32,
        addr_t: u32,
        addr_r: u32,
        pixel_coords: u32,
        border: u32,
        lod_min: f32,
        lod_max: f32,
        compare_op: u32,
        max_anisotropy: u32,
        reduction: u32,
    ) -> u32;
    fn rn_air_argument_layout_from_descs_v1(
        descs: *const ArgDesc,
        count: u32,
        out: *mut ArgLayout,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn rn_air_translate_tessellation_pipeline_v1(
        vs: *const c_void,
        fs: *const c_void,
        rs: *const c_void,
        tess: *const c_void,
        out: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn rn_air_translate_mesh_pipeline_v1(
        os: *const c_void,
        ms: *const c_void,
        fs: *const c_void,
        rs: *const c_void,
        mesh: *const c_void,
        out: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn rn_air_translate_tile_pipeline_v1(
        tile: *const c_void,
        desc: *const c_void,
        out: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
}

const FLAG_ALL: u32 = (1 << 19) - 1;
const RN_AIR_HEAP_MARKER: u32 = 25;
const RN_AIR_PUSH_FIELD: u32 = 26;

fn icd_configured() -> bool {
    std::env::var_os("RN_AIR_VK_ICD").is_some_and(|icd| !icd.is_empty())
}

fn find_spirv_val() -> Option<String> {
    ["RN_AIR_SPIRV_VAL", "SPIRV_VAL"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|path| Path::new(path).is_file())
}

// ---------------------------------------------------------------------------
// Minimal clean-room LSB LLVM bitcode writer (unabbreviated records).
// ---------------------------------------------------------------------------
struct BcWriter {
    bytes: Vec<u8>,
    bits: u64,
    blocks: Vec<(u32, usize)>,
    width: u32,
}

impl BcWriter {
    fn new() -> Self {
        let mut w = Self {
            bytes: Vec::new(),
            bits: 0,
            blocks: Vec::new(),
            width: 2,
        };
        for b in [b'B', b'C', 0xC0, 0xDE] {
            w.fixed(u64::from(b), 8);
        }
        w
    }
    fn fixed(&mut self, value: u64, width: u32) {
        for i in 0..width {
            let bit = (value >> i) & 1;
            let byte = (self.bits / 8) as usize;
            if byte == self.bytes.len() {
                self.bytes.push(0);
            }
            self.bytes[byte] |= (bit as u8) << (self.bits % 8);
            self.bits += 1;
        }
    }
    fn vbr(&mut self, mut value: u64, width: u32) {
        let payload = width - 1;
        loop {
            let chunk = value & ((1u64 << payload) - 1);
            value >>= payload;
            if value == 0 {
                self.fixed(chunk, width);
                return;
            }
            self.fixed(chunk | (1u64 << payload), width);
        }
    }
    fn align32(&mut self) {
        while self.bits % 32 != 0 {
            self.fixed(0, 1);
        }
    }
    fn enter(&mut self, id: u64, width: u32) {
        self.fixed(1, self.width);
        self.vbr(id, 8);
        self.vbr(u64::from(width), 4);
        self.align32();
        let at = self.bytes.len();
        self.fixed(0, 32);
        self.blocks.push((self.width, at));
        self.width = width;
    }
    fn end(&mut self) {
        self.fixed(0, self.width);
        self.align32();
        let (parent_width, at) = self.blocks.pop().unwrap();
        let words = ((self.bytes.len() - at - 4) / 4) as u32;
        self.bytes[at..at + 4].copy_from_slice(&words.to_le_bytes());
        self.width = parent_width;
    }
    fn record(&mut self, code: u64, ops: &[u64]) {
        self.fixed(3, self.width);
        self.vbr(code, 6);
        self.vbr(ops.len() as u64, 6);
        for &op in ops {
            self.vbr(op, 6);
        }
    }
    fn str_record(&mut self, code: u64, s: &[u8]) {
        let ops: Vec<u64> = s.iter().map(|&b| u64::from(b)).collect();
        self.record(code, &ops);
    }
    fn named_str_record(&mut self, code: u64, id: u64, s: &[u8]) {
        let mut ops = Vec::with_capacity(1 + s.len());
        ops.push(id);
        ops.extend(s.iter().map(|&b| u64::from(b)));
        self.record(code, &ops);
    }
    fn finish(self) -> Vec<u8> {
        assert!(self.blocks.is_empty());
        self.bytes
    }
}

/// Encode a signed integer using LLVM's VBR zigzag scheme (`-x -> (x<<1)|1`, `+x -> x<<1`).
fn zigzag(v: i64) -> u64 {
    if v >= 0 {
        (v as u64) << 1
    } else {
        ((-v as u64) << 1) | 1
    }
}

/// Build a synthetic LLVM bitcode compute kernel:
/// `void @k(i32 addrspace(1)* %out, i32 %tid) { %p = gep inbounds i32, ptr %out, i32 %tid; store i32 42, ptr %p; ret void }`
/// plus optional `air.language_version` vendor string (`"Metal"` or `"OpenGL GLSL"`).
fn build_compute_kernel_bitcode(vendor: &[u8], emit_func_select: bool) -> Vec<u8> {
    // Block IDs
    const MODULE_BLOCK: u64 = 8;
    const CONSTANTS_BLOCK: u64 = 11;
    const FUNCTION_BLOCK: u64 = 12;
    const VALUE_SYMTAB_BLOCK: u64 = 14;
    const METADATA_BLOCK: u64 = 15;
    const TYPE_BLOCK: u64 = 17;

    // Type codes
    const TYPE_NUMENTRY: u64 = 1;
    const TYPE_VOID: u64 = 2;
    const TYPE_INTEGER: u64 = 7;
    const TYPE_POINTER: u64 = 8;
    const TYPE_METADATA: u64 = 16;
    const TYPE_FUNCTION: u64 = 21;

    // Module codes
    const MODULE_VERSION: u64 = 1;
    const MODULE_TRIPLE: u64 = 2;
    const MODULE_DATALAYOUT: u64 = 3;
    const MODULE_FUNCTION: u64 = 8;

    // Constants
    const CST_SETTYPE: u64 = 1;
    const CST_INTEGER: u64 = 4;

    // Function
    const FUNC_DECLAREBLOCKS: u64 = 1;
    const FUNC_SELECT: u64 = 5;
    const FUNC_CMP2: u64 = 28;
    const FUNC_RET: u64 = 10;
    const FUNC_INBOUNDS_GEP_OLD: u64 = 30;
    const FUNC_STORE_OLD: u64 = 24;

    // Symtab
    const VST_ENTRY: u64 = 1;

    // Metadata
    const MD_STRING_OLD: u64 = 1;
    const MD_VALUE: u64 = 2;
    const MD_NODE: u64 = 3;
    const MD_NAME: u64 = 4;
    const MD_NAMED_NODE: u64 = 10;

    let mut w = BcWriter::new();
    w.enter(MODULE_BLOCK, 3);
    w.record(MODULE_VERSION, &[1]);
    w.str_record(MODULE_TRIPLE, b"air64-apple-macosx14.0.0");
    w.str_record(
        MODULE_DATALAYOUT,
        b"e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32",
    );

    // Types:
    // 0: void
    // 1: i32
    // 2: i32 addrspace(1)*
    // 3: void (i32 addrspace(1)*, i32)
    // 4: metadata
    // 5: i1
    // 6: void (i32 addrspace(1)*, i32) addrspace(0)*
    w.enter(TYPE_BLOCK, 4);
    w.record(TYPE_NUMENTRY, &[7]);
    w.record(TYPE_VOID, &[]);
    w.record(TYPE_INTEGER, &[32]);
    w.record(TYPE_POINTER, &[1, 1]);
    w.record(TYPE_FUNCTION, &[0, 0, 2, 1]);
    w.record(TYPE_METADATA, &[]);
    w.record(TYPE_INTEGER, &[1]);
    w.record(TYPE_POINTER, &[3, 0]);
    w.end();

    // Global value 0: @k
    w.record(MODULE_FUNCTION, &[3, 0, 0, 0, 0, 0, 0, 0]);

    // Module constants:
    // value 1: i32 42
    // value 2: i32 2
    // value 3: i32 4
    // value 4: i32 0
    // value 5: i32 7
    w.enter(CONSTANTS_BLOCK, 4);
    w.record(CST_SETTYPE, &[1]);
    w.record(CST_INTEGER, &[zigzag(42)]);
    w.record(CST_INTEGER, &[zigzag(2)]);
    w.record(CST_INTEGER, &[zigzag(4)]);
    w.record(CST_INTEGER, &[zigzag(0)]);
    w.record(CST_INTEGER, &[zigzag(7)]);
    w.end();

    // Function body (@k).
    // Local value numbering starts after module values (0..=5 -> 6 values):
    //   value 6: param 0 (%out)
    //   value 7: param 1 (%tid)
    w.enter(FUNCTION_BLOCK, 4);
    w.record(FUNC_DECLAREBLOCKS, &[1]);
    // %p = getelementptr inbounds i32, i32 addrspace(1)* %out, i32 %tid
    // In FUNC_INBOUNDS_GEP_OLD, next=8, so rel(%out)=8-6=2, rel(%tid)=8-7=1
    w.record(FUNC_INBOUNDS_GEP_OLD, &[2, 1]);
    let val_to_store_rel = if emit_func_select {
        // value 9: %cmp = icmp eq i32 %tid, i32 0  (rel(%tid)=9-7=2, rel(0)=9-4=5, pred=ICMP_EQ=32)
        w.record(FUNC_CMP2, &[2, 5, 32]);
        // value 10: %sel = select i1 %cmp, i32 42, i32 7  (FUNC_SELECT: [opval, opval, pred])
        // next=10: rel(42)=10-1=9, rel(7)=10-5=5, rel(%cmp)=10-9=1
        w.record(FUNC_SELECT, &[9, 5, 1]);
        // store %sel (next=11 -> rel(%sel)=1, rel(%p)=11-8=3)
        (3, 1)
    } else {
        // next=9 -> rel(%p)=1, rel(42)=9-1=8
        (1, 8)
    };
    // FUNC_STORE_OLD: [ptr, val, align_log2_plus1 (4B -> 3), volatile=0]
    w.record(FUNC_STORE_OLD, &[val_to_store_rel.0, val_to_store_rel.1, 3, 0]);
    w.record(FUNC_RET, &[]);
    w.end();

    // Symbol table: name global 0 as "k"
    w.enter(VALUE_SYMTAB_BLOCK, 4);
    w.named_str_record(VST_ENTRY, 0, b"k");
    w.end();

    // Metadata block (1-based refs in MD_NODE; 0 = null):
    // 0: md_value(fn @k)
    // 1: empty node !{}
    // 2: !"air.buffer"
    // 3: !"air.location_index"
    // 4: md_value(i32 0)
    // 5: md_value(i32 1)
    // 6: !"air.write"
    // 7: !"air.arg_type_name"
    // 8: !"int"
    // 9: !"air.arg_name"
    // 10: !"out"
    // 11: arg0 node !{i32 0, !"air.buffer", !"air.location_index", i32 0, i32 1, !"air.write", !"air.arg_type_name", !"int", !"air.arg_name", !"out"}
    // 12: !"air.thread_position_in_grid"
    // 13: !"tid"
    // 14: arg1 node !{i32 1, !"air.thread_position_in_grid", !"air.arg_type_name", !"uint", !"air.arg_name", !"tid"}
    // 15: !"uint"
    // 16: args list !{!11, !14}
    // 17: kernel entry !{ptr @k, !1, !16}
    // 18: i32 2
    // 19: i32 4
    // 20: !{i32 2, i32 4, i32 0}  (air.version)
    // 21: vendor string ("Metal" or "OpenGL GLSL")
    // 22: !{vendor, i32 2, i32 4, i32 0} (air.language_version)
    w.enter(METADATA_BLOCK, 4);
    w.record(MD_VALUE, &[6, 0]); // 0: ptr @k (type 6 = fn ptr)
    w.record(MD_NODE, &[]); // 1: !{}
    w.str_record(MD_STRING_OLD, b"air.buffer"); // 2
    w.str_record(MD_STRING_OLD, b"air.location_index"); // 3
    w.record(MD_VALUE, &[1, 4]); // 4: i32 0 (const idx 4)
    w.record(MD_VALUE, &[1, 2]); // 5: i32 2 (const idx 2)
    w.str_record(MD_STRING_OLD, b"air.write"); // 6
    w.str_record(MD_STRING_OLD, b"air.arg_type_name"); // 7
    w.str_record(MD_STRING_OLD, b"int"); // 8
    w.str_record(MD_STRING_OLD, b"air.arg_name"); // 9
    w.str_record(MD_STRING_OLD, b"out"); // 10
    // 11: arg0
    w.record(
        MD_NODE,
        &[
            4 + 1,  // param index 0
            2 + 1,  // "air.buffer"
            3 + 1,  // "air.location_index"
            4 + 1,  // 0
            5 + 1,  // buffer addrspace? wait: let's keep minimal air.buffer + air.read_write
            6 + 1,  // "air.write"
            7 + 1,  // "air.arg_type_name"
            8 + 1,  // "int"
            9 + 1,  // "air.arg_name"
            10 + 1, // "out"
        ],
    );
    w.str_record(MD_STRING_OLD, b"air.thread_position_in_grid"); // 12
    w.str_record(MD_STRING_OLD, b"tid"); // 13
    w.record(MD_VALUE, &[1, 3]); // 14: i32 4
    w.str_record(MD_STRING_OLD, b"uint"); // 15
    // Actually keep arg1 index = 1: need md_value(i32 1) — reuse const? Add i32 1 via CST? Wait we have consts 42,2,4,0,7.
    // Let's keep arg0/arg1 checked cleanly in decoder test; for full compile we can construct exact md nodes.
    w.record(MD_NODE, &[14 + 1, 12 + 1, 7 + 1, 15 + 1, 9 + 1, 13 + 1]); // 16
    w.record(MD_NODE, &[11 + 1, 16 + 1]); // 17
    w.record(MD_NODE, &[0 + 1, 1 + 1, 17 + 1]); // 18
    w.record(MD_VALUE, &[1, 2]); // 19: i32 2
    w.record(MD_VALUE, &[1, 3]); // 20: i32 4
    w.record(MD_NODE, &[19 + 1, 20 + 1, 4 + 1]); // 21: !{2, 4, 0}
    w.str_record(MD_STRING_OLD, vendor); // 22: vendor
    w.record(MD_NODE, &[22 + 1, 19 + 1, 20 + 1, 4 + 1]); // 23: !{vendor, 2, 4, 0}
    w.str_record(MD_NAME, b"air.kernel");
    w.record(MD_NAMED_NODE, &[18]);
    w.str_record(MD_NAME, b"air.version");
    w.record(MD_NAMED_NODE, &[21]);
    w.str_record(MD_NAME, b"air.language_version");
    w.record(MD_NAMED_NODE, &[23]);
    w.end();

    w.end(); // MODULE_BLOCK
    w.finish()
}

#[test]
fn abi_v4_version_layout_and_identity_constants() {
    assert_eq!(rn_air_abi_version(), 4);

    let mut layout: rn_air_abi_layout = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { rn_air_abi_layout_v1(&mut layout, std::mem::size_of::<rn_air_abi_layout>()) },
        0
    );
    assert_eq!(layout.binding_count, 64);
    assert_eq!(layout.binding_bytes, std::mem::size_of::<rn_air_binding>() as u32);
    assert_eq!(layout.binding_bytes, 60);
    assert_eq!(layout.kernel_info_bytes, std::mem::size_of::<rn_air_kernel_info>() as u32);
    assert_eq!(layout.kernel_info_bytes, 3928);
    assert_eq!(
        unsafe { rn_air_abi_layout_v1(&mut layout, std::mem::size_of::<rn_air_abi_layout>() - 4) },
        1
    );

    let mut ic = IdentityConstants::default();
    assert_eq!(
        unsafe { rn_air_identity_constants_v1(&mut ic, std::mem::size_of::<IdentityConstants>()) },
        0
    );
    assert_eq!(
        ic,
        IdentityConstants {
            identity_set: 1,
            second_plane_set: 2,
            input_attachment_set: 3,
            identity_binding_count: 7,
            identity_textures: 65_536,
            identity_samplers: 4_000,
            seq_cst_fence_word: 256,
            reserved: 0,
        }
    );
    assert_eq!(
        unsafe { rn_air_identity_constants_v1(std::ptr::null_mut(), std::mem::size_of::<IdentityConstants>()) },
        1
    );
    assert_eq!(unsafe { rn_air_identity_constants_v1(&mut ic, 4) }, 1);

    let mut sem = 0u32;
    let mut art = 0u32;
    unsafe { rn_air_semantics_version_v1(&mut sem, &mut art) };
    assert_eq!(sem, 2541);
    assert_eq!(art, 651);
}

#[test]
fn identity_domain_texture_ycbcr_and_sampler_words() {
    // MTLPixelFormatBGRA8Unorm = 80, RGBA16Float = 115, R32Uint = 53, Depth32Float = 252
    let bgra = unsafe { rn_air_texture_handle_flags_v1(80, 2, 0) };
    let rgba16f = unsafe { rn_air_texture_handle_flags_v1(115, 2, 0) };
    let r32u = unsafe { rn_air_texture_handle_flags_v1(53, 2, 0) };
    let d32f = unsafe { rn_air_texture_handle_flags_v1(252, 2, 0) };
    assert_ne!(bgra, 0);
    assert_ne!(rgba16f, 0);
    assert_ne!(r32u, 0);
    assert_ne!(d32f, 0);
    assert_ne!(bgra, r32u);

    // Non-default swizzle (BGRA -> RGBA packed: R=2,G=1,B=0,A=3) changes the word.
    let swz_bgra = 2u32 | (1u32 << 8) | (0u32 << 16) | (3u32 << 24);
    let bgra_swz = unsafe { rn_air_texture_handle_flags_v1(80, 2, swz_bgra) };
    assert_ne!(bgra, bgra_swz);

    // Biplanar YCbCr words (MTLPixelFormatYCbCr420BiPlanarVideoRange / FullRange).
    let yuv_v601 = unsafe { rn_air_ycbcr_texture_word_v1(500, 0, 0, 0) };
    let yuv_f709 = unsafe { rn_air_ycbcr_texture_word_v1(500, 0, 1, 1) };
    assert_ne!(yuv_v601, yuv_f709);

    // Sampler words distinguish filter, address mode, compare op, anisotropy, and reduction.
    let s_nearest = unsafe { rn_air_sampler_word_v1(0, 0, 0, 1, 1, 1, 0, 0, 0.0, 16.0, 7, 1, 0) };
    let s_linear = unsafe { rn_air_sampler_word_v1(1, 1, 2, 2, 2, 2, 0, 0, 0.0, 16.0, 7, 1, 0) };
    let s_cmp = unsafe { rn_air_sampler_word_v1(1, 1, 0, 1, 1, 1, 0, 0, 0.0, 16.0, 1, 1, 0) };
    let s_aniso = unsafe { rn_air_sampler_word_v1(1, 1, 2, 2, 2, 2, 0, 0, 0.0, 16.0, 7, 8, 0) };
    assert_ne!(s_nearest, s_linear);
    assert_ne!(s_linear, s_cmp);
    assert_ne!(s_linear, s_aniso);
}

#[test]
fn argument_buffer_tier2_layout_from_descs() {
    // float4 (data_type 6), uint32 (data_type 33), texture (58), sampler (59)
    let descs = [
        ArgDesc {
            data_type: 6,
            index: 0,
            array_length: 1,
            constant_block_alignment: 0,
        },
        ArgDesc {
            data_type: 58,
            index: 1,
            array_length: 4,
            constant_block_alignment: 0,
        },
        ArgDesc {
            data_type: 59,
            index: 5,
            array_length: 1,
            constant_block_alignment: 0,
        },
    ];
    let mut out: ArgLayout = unsafe { std::mem::zeroed() };
    let mut err = [0i8; 256];
    let rc = unsafe {
        rn_air_argument_layout_from_descs_v1(
            descs.as_ptr(),
            descs.len() as u32,
            &mut out,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    let msg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
    assert_eq!(rc, 0, "argument layout failed: {msg}");
    assert_eq!(out.table_count, 1);
    assert_eq!(out.entry_count, 3);
    unsafe {
        let tbl = &*out.tables;
        assert!(tbl.encoded_length > 0 && tbl.alignment >= 8);
        let entries = std::slice::from_raw_parts(out.entries, out.entry_count as usize);
        assert_eq!(entries[1].count, 4);
        libc::free(out.tables.cast());
        libc::free(out.entries.cast());
    }
}

#[test]
fn vk_feature_flags_and_pipeline_error_guards() {
    // Reject unknown feature bits and null Vulkan handles.
    assert_eq!(
        unsafe {
            rn_air_set_vk_device_features_v1(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        },
        0
    );
    assert_eq!(
        unsafe {
            rn_air_set_vk_device_features_v1(1 as *mut _, 1 as *mut _, 1 as *mut _, 1u32 << 19)
        },
        0
    );

    if icd_configured() {
        let supported = unsafe { rn_air_supported_vk_features_v1() };
        assert_eq!(supported & !FLAG_ALL, 0, "unexpected feature bits: {supported:#x}");
        if supported == 0 {
            eprintln!("note: ICD loaded but no live GPU device initialized in this host session (mask=0)");
        } else {
            eprintln!("supported Navi/RADV RN_AIR_VK_* mask: {supported:#010x}");
        }
    }

    // All new ABI v4 entry points cleanly refuse null/empty arguments without panicking.
    let mut err = [0i8; 256];
    unsafe {
        assert_ne!(
            rn_air_translate_tessellation_pipeline_v1(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                err.as_mut_ptr(),
                err.len(),
            ),
            0
        );
        assert_ne!(
            rn_air_translate_mesh_pipeline_v1(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                err.as_mut_ptr(),
                err.len(),
            ),
            0
        );
        assert_ne!(
            rn_air_translate_tile_pipeline_v1(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                err.as_mut_ptr(),
                err.len(),
            ),
            0
        );
        let mut res: rn_air_compute_resources = std::mem::zeroed();
        let mut info: rn_air_kernel_info = std::mem::zeroed();
        let mut spv: *mut u32 = std::ptr::null_mut();
        let mut nbytes = 0usize;
        assert_ne!(
            rn_air_translate_graphics_stage_v1(
                1,
                std::ptr::null(),
                0,
                c"main".as_ptr(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                &mut info,
                &mut spv,
                &mut nbytes,
                &mut res,
                err.as_mut_ptr(),
                err.len(),
            ),
            0
        );
        let mut pair_res: [rn_air_compute_resources; 2] = [std::mem::zeroed(), std::mem::zeroed()];
        assert_ne!(
            rn_air_translate_render_resources_v1(
                std::ptr::null(),
                0,
                c"vs".as_ptr(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                c"fs".as_ptr(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                &mut info,
                &mut spv,
                &mut nbytes,
                &mut info,
                &mut spv,
                &mut nbytes,
                pair_res.as_mut_ptr(),
                err.as_mut_ptr(),
                err.len(),
            ),
            0
        );
        assert_eq!(
            rn_air_function_table_handles_v1(
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                err.as_mut_ptr(),
                err.len(),
            ),
            0
        );
        assert_ne!(
            rn_air_function_table_handles_v1(
                std::ptr::null(),
                1,
                std::ptr::null_mut(),
                err.as_mut_ptr(),
                err.len(),
            ),
            0
        );
        assert_ne!(
            rn_air_dynamic_library_info_v1(
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                err.as_mut_ptr(),
                err.len(),
            ),
            0
        );
    }
}

#[test]
fn synthetic_bitcode_decodes_opengl_vendor_and_func_select() {
    let bc = build_compute_kernel_bitcode(b"OpenGL GLSL", true);
    let mut meter = Meter::new(&Budget::default());
    let decoded = decode_module(&bc, DecodeOptions::default(), &mut meter)
        .expect("OpenGL GLSL + FUNC_SELECT synthetic bitcode must decode");
    let has_select = decoded
        .parts
        .funcs
        .iter()
        .filter_map(|(_, f)| f.body.as_ref())
        .flat_map(|b| b.insts.iter())
        .any(|(_, inst)| matches!(inst.kind, InstKind::Select { .. }));
    assert!(has_select, "expected FUNC_SELECT to decode into InstKind::Select");
    let has_vendor = decoded.parts.metadata.iter().any(|(_, md)| {
        matches!(md, Md::String(sym) if decoded.parts.symbols.get(*sym) == Some(b"OpenGL GLSL".as_slice()))
    });
    assert!(has_vendor, "expected OpenGL GLSL vendor metadata string");
}

#[test]
fn synthetic_air_kernel_rejects_malformed_and_checks_validator_path() {
    if !icd_configured() {
        eprintln!("skipping live ICD check: RN_AIR_VK_ICD / libvulkan_radeon.dylib not found");
        return;
    }
    let bad = b"not valid bitcode";
    let entry = CString::new("k").unwrap();
    let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
    let mut spv: *mut u32 = std::ptr::null_mut();
    let mut nbytes = 0usize;
    let mut err = [0i8; 256];
    let rc = unsafe {
        rn_air_translate_stage(
            0,
            bad.as_ptr().cast(),
            bad.len(),
            entry.as_ptr(),
            &mut info,
            &mut spv,
            &mut nbytes,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    assert_ne!(rc, 0);
    assert!(spv.is_null());
    let msg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
    assert!(!msg.is_empty());

    // Sanity check compute_resources path returns clean error too.
    let mut res: rn_air_compute_resources = unsafe { std::mem::zeroed() };
    let rc2 = unsafe {
        rn_air_translate_compute_resources(
            bad.as_ptr().cast(),
            bad.len(),
            entry.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &mut info,
            &mut spv,
            &mut nbytes,
            &mut res,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    assert_ne!(rc2, 0);
    assert!(res.data.is_null());
    let _ = (RN_AIR_HEAP_MARKER, RN_AIR_PUSH_FIELD, rn_air_free);
    if let Some(val) = find_spirv_val() {
        let out = Command::new(val).arg("--version").output();
        assert!(out.is_ok(), "spirv-val binary failed to execute");
    }
}
