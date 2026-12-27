//! Targeted regression tests for upstream metal2vulkan backports:
//! - metal2vulkan-air HEAD (mul24/mad24/mad, agx2.shfl, mismatched component counts)
//! - Signed remainder without OpSRem/OpSMod
//! - 64-bit mulhi without 64-bit OpUMulExtended/OpSMulExtended
//! - Constant-amount rotate without OpUMod/OpISub
//! - Vertex [[point_size]] <= 0 / NaN clamping to 1.0
//! - Direct vertex [[render_target_array_index]] / [[viewport_array_index]]
//! - Divergent fragment pull-model interpolation hoisting (RADV-safe)
//! - Fragment quad operations via OpGroupNonUniformQuad* + whole-quad fast path
//! - Simdgroup matrix multiply-accumulate paired loop without DontUnroll
//! - Device-address PhysicalStorageBuffer whole-word leaf coalescing

use m2v_air::budget::{Budget, Meter};
use m2v_air::intrinsics::{classify, AgxOp, AirIntrinsic, DeclClass, LlvmIntrinsic, MathFn};
use m2v_air::ir::{Sym, Type, TypeTable};
use rn_air2spirv::{rn_air_free, rn_air_kernel_info, rn_air_translate_stage};
use std::ffi::{CStr, CString};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const OP_ISUB: u16 = 130;
const OP_UMOD: u16 = 137;
const OP_SREM: u16 = 138;
const OP_SMOD: u16 = 139;
const OP_UMUL_EXTENDED: u16 = 151;
const OP_SMUL_EXTENDED: u16 = 152;
const OP_LOAD: u16 = 61;
const OP_LOOP_MERGE: u16 = 246;
const OP_GROUP_SHUFFLE: u16 = 345;
const OP_GROUP_QUAD_BROADCAST: u16 = 365;
const OP_GROUP_QUAD_SWAP: u16 = 366;
const OP_GROUP_QUAD_ALL_KHR: u16 = 5110;
const OP_GROUP_QUAD_ANY_KHR: u16 = 5111;
const OP_TYPE_VECTOR: u16 = 23;
const OP_TYPE_FLOAT: u16 = 22;
const OP_TYPE_INT: u16 = 21;
const OP_TYPE_STRUCT: u16 = 30;
const OP_TYPE_POINTER: u16 = 32;
const OP_CONSTANT: u16 = 43;
const STORAGE_CLASS_PSB: u32 = 5349;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn compile_msl_to_air(src: &str, extra_flags: &[&str]) -> Vec<u8> {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir();
    let metal_path = dir.join(format!("rn_up_test_{pid}_{id}.metal"));
    let air_path = dir.join(format!("rn_up_test_{pid}_{id}.air"));
    std::fs::write(&metal_path, src).expect("write temp .metal");
    let mut cmd = Command::new("xcrun");
    cmd.args(["-sdk", "macosx", "metal", "-c"]);
    cmd.args(extra_flags);
    cmd.arg(&metal_path).arg("-o").arg(&air_path);
    let out = cmd.output().expect("run xcrun metal");
    let _ = std::fs::remove_file(&metal_path);
    if !out.status.success() {
        let _ = std::fs::remove_file(&air_path);
        panic!(
            "xcrun metal failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let bytes = std::fs::read(&air_path).expect("read .air");
    let _ = std::fs::remove_file(&air_path);
    bytes
}

fn translate(stage: i32, bitcode: &[u8], entry: &str) -> (rn_air_kernel_info, Vec<u32>) {
    let cname = CString::new(entry).unwrap();
    let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
    let mut spv: *mut u32 = std::ptr::null_mut();
    let mut nbytes = 0usize;
    let mut err = [0i8; 512];
    let rc = unsafe {
        rn_air_translate_stage(
            stage,
            bitcode.as_ptr() as *const _,
            bitcode.len(),
            cname.as_ptr(),
            &mut info,
            &mut spv,
            &mut nbytes,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    if rc != 0 {
        let msg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
        panic!("translate {entry} failed (rc={rc}): {msg}");
    }
    assert!(!spv.is_null() && nbytes >= 20 && nbytes % 4 == 0);
    let words = unsafe { std::slice::from_raw_parts(spv, nbytes / 4) }.to_vec();
    unsafe { rn_air_free(spv, nbytes) };
    (info, words)
}

fn iter_insts(words: &[u32]) -> Vec<(u16, &[u32])> {
    let mut out = Vec::new();
    let mut i = 5usize;
    while i < words.len() {
        let wc = (words[i] >> 16) as usize;
        assert!(wc > 0 && i + wc <= words.len(), "malformed SPIR-V word stream");
        let op = (words[i] & 0xffff) as u16;
        out.push((op, &words[i + 1..i + wc]));
        i += wc;
    }
    out
}

fn count_op(words: &[u32], target: u16) -> usize {
    iter_insts(words)
        .into_iter()
        .filter(|&(op, _)| op == target)
        .count()
}

#[test]
fn air_classifies_new_upstream_intrinsics() {
    let m = &mut Meter::new(&Budget::default());
    let mut t = TypeTable::new();
    let i32_ = t.intern(Type::Int(32), m).unwrap();
    let i16_ = t.intern(Type::Int(16), m).unwrap();
    let f32_ = t.intern(Type::Float, m).unwrap();

    let fn2_i32 = t
        .intern(
            Type::Function {
                ret: i32_,
                params: [i32_, i32_].into(),
                vararg: false,
            },
            m,
        )
        .unwrap();
    let fn3_i32 = t
        .intern(
            Type::Function {
                ret: i32_,
                params: [i32_, i32_, i32_].into(),
                vararg: false,
            },
            m,
        )
        .unwrap();
    let fn3_f32 = t
        .intern(
            Type::Function {
                ret: f32_,
                params: [f32_, f32_, f32_].into(),
                vararg: false,
            },
            m,
        )
        .unwrap();
    let fn2_shfl = t
        .intern(
            Type::Function {
                ret: i32_,
                params: [i16_, i16_].into(),
                vararg: false,
            },
            m,
        )
        .unwrap();

    assert!(matches!(
        classify(b"air.mul24.s.i32", Sym::new(0), fn2_i32, &t).unwrap(),
        DeclClass::Air(AirIntrinsic::Math(math)) if matches!(math.f, MathFn::Mul24(_))
    ));
    assert!(matches!(
        classify(b"air.mad24.u.i32", Sym::new(0), fn3_i32, &t).unwrap(),
        DeclClass::Air(AirIntrinsic::Math(math)) if matches!(math.f, MathFn::Mad24(_))
    ));
    assert!(matches!(
        classify(b"air.mad.f32", Sym::new(0), fn3_f32, &t).unwrap(),
        DeclClass::Air(AirIntrinsic::Math(math)) if matches!(math.f, MathFn::Mad)
    ));
    assert!(matches!(
        classify(b"llvm.agx2.shfl", Sym::new(0), fn2_shfl, &t).unwrap(),
        DeclClass::Llvm(LlvmIntrinsic::Agx(AgxOp::Shfl))
    ));
    assert_eq!(m2v::cache::SEMANTICS_VERSION, 2541);
    assert_eq!(m2v::cache::ARTIFACT_FORMAT_VERSION, 651);
}

#[test]
#[ignore = "requires full Xcode xcrun metal"]
fn signed_remainder_never_emits_srem_or_smod() {
    let air = compile_msl_to_air(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        kernel void srem_k(device const int* a [[buffer(0)]],
                           device const int* b [[buffer(1)]],
                           device int* out [[buffer(2)]],
                           uint tid [[thread_position_in_grid]]) {
            out[tid] = a[tid] % b[tid];
        }
        "#,
        &[],
    );
    let (_, words) = translate(0, &air, "srem_k");
    assert_eq!(count_op(&words, OP_SREM), 0, "OpSRem must not be emitted");
    assert_eq!(count_op(&words, OP_SMOD), 0, "OpSMod must not be emitted");
}

#[test]
#[ignore = "requires full Xcode xcrun metal"]
fn constant_rotate_skips_runtime_umod_and_isub() {
    let air = compile_msl_to_air(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        kernel void rot_k(device const uint* a [[buffer(0)]],
                          device uint* out [[buffer(1)]],
                          uint tid [[thread_position_in_grid]]) {
            out[tid] = rotate(a[tid], 13u);
        }
        "#,
        &[],
    );
    let (info, words) = translate(0, &air, "rot_k");
    assert_eq!(count_op(&words, OP_UMOD), 0, "constant rotate must not emit OpUMod");
    assert_eq!(count_op(&words, OP_ISUB), 0, "constant rotate must not emit OpISub");
    assert!(
        !info.bindings[..info.binding_count as usize].iter().any(|b| b.kind == 26),
        "DispatchRegion at offset 0 must remain implicit for ordinary compute kernels"
    );
}

#[test]
#[ignore = "requires full Xcode xcrun metal"]
fn mul24_mad24_and_mulhi64_translate_cleanly() {
    let air = compile_msl_to_air(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        kernel void math_k(device const int* a [[buffer(0)]],
                           device const int* b [[buffer(1)]],
                           device const int* c [[buffer(2)]],
                           device const ulong* u0 [[buffer(3)]],
                           device const ulong* u1 [[buffer(4)]],
                           device int* out_i [[buffer(5)]],
                           device ulong* out_u [[buffer(6)]],
                           uint tid [[thread_position_in_grid]]) {
            int p = mul24(a[tid], b[tid]);
            out_i[tid] = mad24(p, b[tid], c[tid]);
            out_u[tid] = mulhi(u0[tid], u1[tid]);
        }
        "#,
        &[],
    );
    let (_, words) = translate(0, &air, "math_k");
    let insts = iter_insts(&words);
    // 64-bit mulhi uses four 32-bit OpUMulExtended multiplies, never 64-bit OpUMulExtended/OpSMulExtended.
    let i64_ids: Vec<u32> = insts
        .iter()
        .filter_map(|&(op, ops)| (op == OP_TYPE_INT && ops.get(1) == Some(&64)).then(|| ops[0]))
        .collect();
    let struct_of_64: Vec<u32> = insts
        .iter()
        .filter_map(|&(op, ops)| {
            (op == OP_TYPE_STRUCT && ops.iter().skip(1).any(|m| i64_ids.contains(m)))
                .then(|| ops[0])
        })
        .collect();
    let mul_ext_64 = insts
        .iter()
        .filter(|&&(op, ops)| {
            (op == OP_UMUL_EXTENDED || op == OP_SMUL_EXTENDED)
                && ops.first().is_some_and(|ty| struct_of_64.contains(ty))
        })
        .count();
    assert_eq!(mul_ext_64, 0, "64-bit mulhi must not emit 64-bit Op*MulExtended");
    assert_eq!(
        count_op(&words, OP_UMUL_EXTENDED),
        4,
        "64-bit mulhi should lower to four 32-bit OpUMulExtended multiplies"
    );
}

#[test]
#[ignore = "requires full Xcode xcrun metal"]
fn point_size_and_direct_layer_viewport_translate() {
    let air = compile_msl_to_air(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct VOut {
            float4 pos [[position]];
            float ps [[point_size]];
            uint layer [[render_target_array_index]];
            uint vp [[viewport_array_index]];
        };
        vertex VOut vs_main(uint vid [[vertex_id]],
                            constant float* sizes [[buffer(0)]],
                            constant uint* idx [[buffer(1)]]) {
            VOut o;
            o.pos = float4(0.0, 0.0, 0.0, 1.0);
            o.ps = sizes[vid];
            o.layer = idx[vid];
            o.vp = idx[vid] + 1u;
            return o;
        }
        "#,
        &[],
    );
    let (_, words) = translate(1, &air, "vs_main");
    let insts = iter_insts(&words);
    // Verify 1.0f32 constant exists for point_size <= 0 / NaN clamping.
    let f32_ids: Vec<u32> = insts
        .iter()
        .filter_map(|&(op, ops)| (op == OP_TYPE_FLOAT && ops.get(1) == Some(&32)).then(|| ops[0]))
        .collect();
    let has_one_f32 = insts.iter().any(|&(op, ops)| {
        op == OP_CONSTANT
            && f32_ids.contains(&ops[0])
            && ops.get(2) == Some(&1.0f32.to_bits())
    });
    assert!(has_one_f32, "point_size clamping should emit 1.0f32 constant");
}

#[test]
#[ignore = "requires full Xcode xcrun metal"]
fn divergent_pull_model_interpolation_hoists_cleanly() {
    let air = compile_msl_to_air(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct FIn {
            float4 pos [[position]];
            interpolant<float4, interpolation::perspective> uv;
        };
        fragment float4 fs_interp(FIn in [[stage_in]],
                                  device const uint* flag [[buffer(0)]]) {
            if (flag[0] != 0u && in.pos.x > 4.0) {
                return in.uv.interpolate_at_offset(float2(0.25, 0.75));
            }
            return in.uv.interpolate_at_center();
        }
        "#,
        &["-std=metal3.1"],
    );
    let (_, words) = translate(2, &air, "fs_interp");
    assert!(words.len() > 20);
}

#[test]
#[ignore = "requires full Xcode xcrun metal"]
fn fragment_quad_ops_use_quad_instructions_and_whole_quad_fast_path() {
    let air = compile_msl_to_air(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct FIn {
            float4 pos [[position]];
            float4 col;
        };
        fragment float4 fs_quad_uniform(FIn in [[stage_in]]) {
            float s = quad_sum(in.col.x);
            float b = quad_broadcast(in.col.y, 1);
            float sw = quad_shuffle_xor(in.col.w, 1);
            bool all_ok = quad_all(in.col.z > 0.0);
            uint m = uint(quad_vote::vote_t(quad_active_threads_mask()));
            return float4(s, b + sw, all_ok ? 1.0 : 0.0, float(m));
        }
        fragment float4 fs_quad_divergent(FIn in [[stage_in]]) {
            float s = 0.0;
            if (in.pos.x > 2.0) {
                s = quad_sum(in.col.x);
            }
            return float4(s, 0.0, 0.0, 1.0);
        }
        "#,
        &["-std=metal3.1"],
    );
    let (_, u_words) = translate(2, &air, "fs_quad_uniform");
    assert!(
        count_op(&u_words, OP_GROUP_QUAD_BROADCAST) >= 4,
        "uniform fragment quad ops should use OpGroupNonUniformQuadBroadcast"
    );
    assert!(
        count_op(&u_words, OP_GROUP_QUAD_SWAP) >= 1,
        "uniform fragment quad_shuffle_xor(1) should use OpGroupNonUniformQuadSwap"
    );
    assert!(
        count_op(&u_words, OP_GROUP_QUAD_ALL_KHR) >= 1,
        "fragment quad_all should use OpGroupNonUniformQuadAllKHR"
    );
    assert_eq!(
        count_op(&u_words, OP_GROUP_QUAD_ANY_KHR),
        0,
        "whole-quad uniform fragment block should emit zero QuadAnyKHR participation votes"
    );

    let (_, d_words) = translate(2, &air, "fs_quad_divergent");
    assert!(
        count_op(&d_words, OP_GROUP_QUAD_ANY_KHR) >= 4,
        "divergent fragment quad_sum should check lane participation with QuadAnyKHR"
    );
    assert!(
        count_op(&d_words, OP_GROUP_QUAD_BROADCAST) >= 4,
        "divergent fragment quad_sum should use OpGroupNonUniformQuadBroadcast"
    );
}

#[test]
#[ignore = "requires full Xcode xcrun metal"]
fn simdgroup_matrix_mad_uses_paired_loop_without_dont_unroll() {
    let air = compile_msl_to_air(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        kernel void mma_k(device const float* a [[buffer(0)]],
                          device const float* b [[buffer(1)]],
                          device float* c [[buffer(2)]]) {
            simdgroup_float8x8 ma, mb, mc;
            simdgroup_load(ma, a, 8);
            simdgroup_load(mb, b, 8);
            simdgroup_load(mc, c, 8);
            simdgroup_multiply_accumulate(mc, ma, mb, mc);
            simdgroup_store(mc, c, 8);
        }
        "#,
        &["-std=metal3.1"],
    );
    let (_, words) = translate(0, &air, "mma_k");
    let shuffles = count_op(&words, OP_GROUP_SHUFFLE);
    assert!(
        shuffles > 0 && shuffles <= 6,
        "paired_steps loop should keep subgroup shuffles compact (got {shuffles})"
    );
    let insts = iter_insts(&words);
    let loops: Vec<u32> = insts
        .iter()
        .filter_map(|&(op, ops)| (op == OP_LOOP_MERGE).then(|| ops[2]))
        .collect();
    assert!(!loops.is_empty(), "paired_steps should emit a structured loop");
    assert!(
        loops.iter().all(|&ctrl| (ctrl & 0x2) == 0),
        "paired_steps loop must not set DontUnroll (RADV 12% perf regression): {loops:?}"
    );
}

#[test]
#[ignore = "requires full Xcode xcrun metal"]
fn psb_wide_pointer_coalesces_vec4_load() {
    let air = compile_msl_to_air(
        r#"
        #include <metal_stdlib>
        using namespace metal;
        struct Args {
            device float4* src;
            device float4* dst;
        };
        kernel void psb_vec4_k(constant Args& args [[buffer(0)]],
                               uint tid [[thread_position_in_grid]]) {
            args.dst[tid] = args.src[tid] + float4(1.0);
        }
        "#,
        &["-std=metal3.1"],
    );
    let (info, words) = translate(0, &air, "psb_vec4_k");
    let reflected = &info.bindings[..info.binding_count as usize];
    assert!(
        reflected
            .iter()
            .any(|b| b.kind == 26 && b.metal_index == 1 && b.binding == 0 && b.dim == 8),
        "expected RN_PUSH_ROOT_TABLE_ADDR at offset 0 (size 8)"
    );
    assert!(
        reflected
            .iter()
            .any(|b| b.kind == 26 && b.metal_index == 24 && b.binding == 16 && b.dim == 32),
        "expected RN_PUSH_DISPATCH_REGION at offset 16 (size 32) when RootTableAddress precedes it"
    );
    assert_eq!(info.dispatch_push_bytes, 48);
    let insts = iter_insts(&words);
    // Find vec4<f32> or uvec4 type IDs and PSB pointer types pointing to them.
    let mut vec4_types = Vec::new();
    let mut f32_or_u32 = Vec::new();
    for &(op, ops) in &insts {
        if (op == OP_TYPE_FLOAT && ops.get(1) == Some(&32))
            || (op == OP_TYPE_INT && ops.get(1) == Some(&32))
        {
            f32_or_u32.push(ops[0]);
        }
    }
    for &(op, ops) in &insts {
        if op == OP_TYPE_VECTOR && f32_or_u32.contains(&ops[1]) && ops.get(2) == Some(&4) {
            vec4_types.push(ops[0]);
        }
    }
    let has_psb_vec4_ptr = insts.iter().any(|&(op, ops)| {
        op == OP_TYPE_POINTER
            && ops.get(1) == Some(&STORAGE_CLASS_PSB)
            && vec4_types.contains(&ops[2])
    });
    let has_vec4_load = insts
        .iter()
        .any(|&(op, ops)| op == OP_LOAD && vec4_types.contains(&ops[0]));
    assert!(
        has_psb_vec4_ptr && has_vec4_load,
        "PSB float4 wide-pointer load should coalesce into a single 16-byte vec4 PhysicalStorageBuffer load"
    );
}
