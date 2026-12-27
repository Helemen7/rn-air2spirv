//! Full validation suite for the native translator:
//! 1. Translates every function in CoreDisplay, SkyLight, and QuartzCore metallibs and runs
//!    spirv-val (Vulkan 1.3) on every produced module.
//! 2. Tests rn_air_translate_render_pair on real WindowServer vertex+fragment pairs (including
//!    with WindowServer's exact function constants, including undeclared positional constants)
//!    and verifies both spirv-val AND that every fragment input Location is written by the vertex
//!    stage.

use m2v_air::container::{self, FunctionStage, Library};
use rn_air2spirv::{
    rn_air_abi_version, rn_air_attachment, rn_air_const, rn_air_free, rn_air_kernel_info,
    rn_air_render_state, rn_air_translate_render_pair, rn_air_translate_stage,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn spirv_val_path() -> String {
    for name in ["RN_SPIRV_VAL", "SPIRV_VAL"] {
        if let Ok(path) = std::env::var(name) {
            if !path.is_empty() {
                return path;
            }
        }
    }
    let shared = "/Users/Shared/rednavi-air/vk-upstream64/spirv-val";
    if Path::new(shared).is_file() {
        return shared.to_string();
    }
    "spirv-val".to_string()
}

fn spirv_val(words: &[u32]) -> Result<(), String> {
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(words.as_ptr() as *const u8, words.len() * 4) };
    let mut child = Command::new(spirv_val_path())
        .args([
            "--target-env",
            "vulkan1.3",
            "--uniform-buffer-standard-layout",
            "--scalar-block-layout",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn spirv-val: {e}"))?;
    child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn io_locations(words: &[u32]) -> (BTreeSet<u32>, BTreeSet<u32>) {
    let mut locs = BTreeMap::new();
    let mut storage = BTreeMap::new();
    let mut i = 5usize;
    while i < words.len() {
        let wc = (words[i] >> 16) as usize;
        if wc == 0 || i + wc > words.len() {
            break;
        }
        let op = words[i] & 0xffff;
        if op == 71 && wc >= 4 && words[i + 2] == 30 {
            locs.insert(words[i + 1], words[i + 3]);
        } else if op == 59 && wc >= 4 {
            storage.insert(words[i + 2], words[i + 3]);
        }
        i += wc;
    }
    let mut ins = BTreeSet::new();
    let mut outs = BTreeSet::new();
    for (&id, &loc) in &locs {
        match storage.get(&id) {
            Some(&1) => { ins.insert(loc); }
            Some(&3) => { outs.insert(loc); }
            _ => {}
        }
    }
    (ins, outs)
}

#[test]
#[ignore = "requires /System/Library metallibs"]
fn validate_all_system_metallibs() {
    let mut total_ok = 0usize;
    let mut total_val_fail = 0usize;
    for mlib in [
        "/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib",
        "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib",
        "/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib",
    ] {
        let bytes = std::fs::read(mlib).unwrap();
        let Library::Metallib(m) = container::parse(&bytes).unwrap() else { continue };
        let mut ok = 0;
        let mut refused = 0;
        let mut val_fail = 0;
        for f in &m.functions {
            let stage = match f.stage {
                FunctionStage::Kernel => 0,
                FunctionStage::Vertex => 1,
                FunctionStage::Fragment => 2,
                _ => continue,
            };
            let cname = CString::new(f.name).unwrap();
            let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
            let mut spv: *mut u32 = std::ptr::null_mut();
            let mut nbytes = 0usize;
            let mut err = [0i8; 512];
            let rc = unsafe {
                rn_air_translate_stage(
                    stage,
                    f.bitcode.as_ptr() as *const _,
                    f.bitcode.len(),
                    cname.as_ptr(),
                    &mut info,
                    &mut spv,
                    &mut nbytes,
                    err.as_mut_ptr(),
                    err.len(),
                )
            };
            if rc != 0 {
                refused += 1;
                continue;
            }
            let words = unsafe { std::slice::from_raw_parts(spv, nbytes / 4) };
            match spirv_val(words) {
                Ok(()) => ok += 1,
                Err(e) => {
                    val_fail += 1;
                    eprintln!("SPIRV-VAL FAIL {} ({mlib}): {e}", f.name);
                }
            }
            unsafe { rn_air_free(spv, nbytes) };
        }
        eprintln!("{mlib}: {ok} valid, {refused} refused, {val_fail} spirv-val failed");
        total_ok += ok;
        total_val_fail += val_fail;
    }
    assert_eq!(total_val_fail, 0, "spirv-val failures found");
    assert!(total_ok >= 170, "expected >= 170 valid shaders, got {total_ok}");
}

#[test]
#[ignore = "requires /System/Library metallibs"]
fn validate_windowserver_render_pairs() {
    let cd = std::fs::read("/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib").unwrap();
    let sl = std::fs::read("/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib").unwrap();
    let qc = std::fs::read("/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib").unwrap();
    let Library::Metallib(cd_m) = container::parse(&cd).unwrap() else { panic!() };
    let Library::Metallib(sl_m) = container::parse(&sl).unwrap() else { panic!() };
    let Library::Metallib(qc_m) = container::parse(&qc).unwrap() else { panic!() };

    let zero_u8 = 0u8;
    let one_u8 = 1u8;
    let ffff_u32 = 0xffff_ffffu32;

    // 1. UberCompositeVertex with 0..17 all 0 (exact WS specialization that failed before!)
    let uber_consts: Vec<rn_air_const> = (0..18)
        .map(|idx| rn_air_const {
            index: idx,
            name: std::ptr::null(),
            size: 1,
            data: &zero_u8 as *const u8 as *const _,
        })
        .collect();

    // 2. SimpleVertexShadow with 0..57 (exact WS specialization that failed before!)
    let shadow_consts: Vec<rn_air_const> = (0..57)
        .map(|idx| rn_air_const {
            index: idx,
            name: std::ptr::null(),
            size: 1,
            data: if matches!(idx, 2 | 4 | 7 | 48 | 54) { &one_u8 } else { &zero_u8 } as *const u8 as *const _,
        })
        .collect();

    // 3. GPUPass with 0=ffffffff, 1=ffffffff
    let gpupass_consts = [
        rn_air_const { index: 0, name: std::ptr::null(), size: 4, data: &ffff_u32 as *const u32 as *const _ },
        rn_air_const { index: 1, name: std::ptr::null(), size: 4, data: &ffff_u32 as *const u32 as *const _ },
    ];

    // 4. QuartzCore fixed_vert_lpf_spc + fixed_frag_lpf_cpf with mismatched varying subsets!
    let n_generic = CString::new("fc_generic").unwrap();
    let n_tc0 = CString::new("fc_texcoord_count0").unwrap();
    let n_tc1 = CString::new("fc_texcoord_count1").unwrap();
    let n_vlay = CString::new("fc_vertex_layout").unwrap();
    let n_att = CString::new("fc_attachment_count").unwrap();
    let n_blend = CString::new("fc_blend_function").unwrap();
    let n_dest_idx = CString::new("fc_dest_index").unwrap();
    let blend_3b = 0x3bu8;
    let qc_vs_consts = [
        rn_air_const { index: -1, name: n_generic.as_ptr(), size: 1, data: &zero_u8 as *const u8 as *const _ },
        rn_air_const { index: -1, name: n_tc0.as_ptr(), size: 1, data: &one_u8 as *const u8 as *const _ },
        rn_air_const { index: -1, name: n_tc1.as_ptr(), size: 1, data: &zero_u8 as *const u8 as *const _ },
        rn_air_const { index: -1, name: n_vlay.as_ptr(), size: 1, data: &zero_u8 as *const u8 as *const _ },
    ];
    let qc_fs_consts = [
        rn_air_const { index: -1, name: n_att.as_ptr(), size: 1, data: &one_u8 as *const u8 as *const _ },
        rn_air_const { index: -1, name: n_blend.as_ptr(), size: 1, data: &blend_3b as *const u8 as *const _ },
        rn_air_const { index: -1, name: n_tc0.as_ptr(), size: 1, data: &zero_u8 as *const u8 as *const _ },
        rn_air_const { index: -1, name: n_dest_idx.as_ptr(), size: 1, data: &zero_u8 as *const u8 as *const _ },
    ];

    let pairs: &[(&m2v_air::container::Metallib, &str, &[rn_air_const], &str, &[rn_air_const])] = &[
        (&cd_m, "ViewportToNDC", &[], "GPUPass", &gpupass_consts),
        (&cd_m, "ViewportToNDC", &[], "ColorFill", &[]),
        (&sl_m, "SimpleColorVertex", &[], "SimpleColorFragment", &[]),
        (&sl_m, "UberCompositeVertex", &uber_consts, "UberCompositeFragment", &uber_consts),
        (&sl_m, "SimpleVertexShadow", &shadow_consts, "ShadowHorizontalBlurFragment", &shadow_consts),
        (&sl_m, "SimpleVertexShadow", &shadow_consts, "ShadowVerticalBlurRGBAFragment", &shadow_consts),
        (&sl_m, "BlurCompositeVertex", &[], "BlurComposite", &[]),
        (&sl_m, "SimpleTextureLightingVertex", &[], "SimpleTextureFragment", &[]),
        (&sl_m, "SimpleMeshVertex", &[], "RippleFragment", &[]),
        (&qc_m, "fixed_vert_lpf_spc", &qc_vs_consts, "fixed_frag_lpf_cpf", &qc_fs_consts),
    ];

    for &(lib, vs_name, vc, fs_name, fc) in pairs {
        let vf = lib.functions.iter().find(|f| f.name == vs_name).unwrap();
        let ff = lib.functions.iter().find(|f| f.name == fs_name).unwrap();
        let cvs = CString::new(vs_name).unwrap();
        let cfs = CString::new(fs_name).unwrap();
        let mut vi: rn_air_kernel_info = unsafe { std::mem::zeroed() };
        let mut fi: rn_air_kernel_info = unsafe { std::mem::zeroed() };
        let mut vspv: *mut u32 = std::ptr::null_mut();
        let mut fspv: *mut u32 = std::ptr::null_mut();
        let mut vbytes = 0usize;
        let mut fbytes = 0usize;
        let mut err = [0i8; 512];
        let rc = unsafe {
            rn_air_translate_render_pair(
                vf.bitcode.as_ptr() as *const _, vf.bitcode.len(), cvs.as_ptr(),
                vc.as_ptr(), vc.len() as u32,
                ff.bitcode.as_ptr() as *const _, ff.bitcode.len(), cfs.as_ptr(),
                fc.as_ptr(), fc.len() as u32,
                std::ptr::null(),
                &mut vi, &mut vspv, &mut vbytes,
                &mut fi, &mut fspv, &mut fbytes,
                err.as_mut_ptr(), err.len(),
            )
        };
        let emsg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
        assert_eq!(rc, 0, "pair {vs_name} + {fs_name} failed: {emsg}");
        let vwords = unsafe { std::slice::from_raw_parts(vspv, vbytes / 4) };
        let fwords = unsafe { std::slice::from_raw_parts(fspv, fbytes / 4) };
        spirv_val(vwords).unwrap_or_else(|e| panic!("spirv-val VS {vs_name}: {e}"));
        spirv_val(fwords).unwrap_or_else(|e| panic!("spirv-val FS {fs_name}: {e}"));
        let (_, vs_outs) = io_locations(vwords);
        let (fs_ins, _) = io_locations(fwords);
        for loc in &fs_ins {
            assert!(
                vs_outs.contains(loc),
                "pair {vs_name}+{fs_name}: FS input loc {loc} not in VS outputs {vs_outs:?}"
            );
        }
        assert!(
            fi.render_target_count > 0,
            "pair {vs_name}+{fs_name}: fragment has 0 render targets!"
        );
        eprintln!(
            "PAIR OK {vs_name} ({}B, {} binds, out={vs_outs:?}, sg={}) + {fs_name} ({}B, {} binds, in={fs_ins:?}, rt={}, sg={})",
            vbytes, vi.binding_count, vi.required_subgroup_size,
            fbytes, fi.binding_count, fi.render_target_count, fi.required_subgroup_size
        );
        unsafe {
            rn_air_free(vspv, vbytes);
            rn_air_free(fspv, fbytes);
        }

        // Also validate the same pair with a real rn_air_render_state (BGRA8Unorm + alpha blend).
        let att0 = rn_air_attachment {
            pixel_format: 80, // MTLPixelFormatBGRA8Unorm
            blending_enabled: 1,
            write_mask: 0xf, // MTLColorWriteMaskAll
            src_rgb: 4,      // MTLBlendFactorSourceAlpha
            dst_rgb: 5,      // MTLBlendFactorOneMinusSourceAlpha
            src_a: 1,        // MTLBlendFactorOne
            dst_a: 5,        // MTLBlendFactorOneMinusSourceAlpha
            op_rgb: 0,       // MTLBlendOperationAdd
            op_a: 0,         // MTLBlendOperationAdd
        };
        let rs = rn_air_render_state {
            attachments: &att0,
            nattachments: 1,
            depth_or_stencil: 0,
            alpha_to_coverage: 0,
            raster_sample_count: 1,
            rasterization_enabled: 1,
            max_call_stack_depth: 1,
            texture_write_rounding: 0,
        };
        let mut vi2: rn_air_kernel_info = unsafe { std::mem::zeroed() };
        let mut fi2: rn_air_kernel_info = unsafe { std::mem::zeroed() };
        let mut vspv2: *mut u32 = std::ptr::null_mut();
        let mut fspv2: *mut u32 = std::ptr::null_mut();
        let mut vbytes2 = 0usize;
        let mut fbytes2 = 0usize;
        let mut err2 = [0i8; 512];
        let rc2 = unsafe {
            rn_air_translate_render_pair(
                vf.bitcode.as_ptr() as *const _, vf.bitcode.len(), cvs.as_ptr(),
                vc.as_ptr(), vc.len() as u32,
                ff.bitcode.as_ptr() as *const _, ff.bitcode.len(), cfs.as_ptr(),
                fc.as_ptr(), fc.len() as u32,
                &rs,
                &mut vi2, &mut vspv2, &mut vbytes2,
                &mut fi2, &mut fspv2, &mut fbytes2,
                err2.as_mut_ptr(), err2.len(),
            )
        };
        let emsg2 = unsafe { CStr::from_ptr(err2.as_ptr()) }.to_string_lossy();
        assert_eq!(rc2, 0, "pair(rs) {vs_name} + {fs_name} failed: {emsg2}");
        let vwords2 = unsafe { std::slice::from_raw_parts(vspv2, vbytes2 / 4) };
        let fwords2 = unsafe { std::slice::from_raw_parts(fspv2, fbytes2 / 4) };
        spirv_val(vwords2).unwrap_or_else(|e| panic!("spirv-val VS(rs) {vs_name}: {e}"));
        spirv_val(fwords2).unwrap_or_else(|e| panic!("spirv-val FS(rs) {fs_name}: {e}"));
        unsafe {
            rn_air_free(vspv2, vbytes2);
            rn_air_free(fspv2, fbytes2);
        }
    }
}

fn has_opcode(words: &[u32], opcode: u32) -> bool {
    let mut i = 5usize;
    while i < words.len() {
        let wc = (words[i] >> 16) as usize;
        if wc == 0 || i + wc > words.len() {
            break;
        }
        if (words[i] & 0xffff) == opcode {
            return true;
        }
        i += wc;
    }
    false
}

#[test]
#[ignore = "requires /System/Library metallibs"]
fn validate_vulkan13_wave32_ubo_and_rba2() {
    assert_eq!(rn_air_abi_version(), 4, "expected ABI version 4");

    // 1. Check SkyLight + QuartzCore for UBO lowering (kind == 10) and zero software OpArrayLength (op 68).
    let mut ubo_bindings = 0usize;
    let mut shaders_with_ubo = 0usize;
    let mut shaders_with_array_len = 0usize;
    for mlib in [
        "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib",
        "/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib",
    ] {
        let bytes = std::fs::read(mlib).unwrap();
        let Library::Metallib(m) = container::parse(&bytes).unwrap() else { continue };
        for f in &m.functions {
            let stage = match f.stage {
                FunctionStage::Kernel => 0,
                FunctionStage::Vertex => 1,
                FunctionStage::Fragment => 2,
                _ => continue,
            };
            let cname = CString::new(f.name).unwrap();
            let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
            let mut spv: *mut u32 = std::ptr::null_mut();
            let mut nbytes = 0usize;
            let mut err = [0i8; 512];
            let rc = unsafe {
                rn_air_translate_stage(
                    stage,
                    f.bitcode.as_ptr() as *const _,
                    f.bitcode.len(),
                    cname.as_ptr(),
                    &mut info,
                    &mut spv,
                    &mut nbytes,
                    err.as_mut_ptr(),
                    err.len(),
                )
            };
            if rc != 0 {
                continue;
            }
            let words = unsafe { std::slice::from_raw_parts(spv, nbytes / 4) };
            let n_ubo = info.bindings[..info.binding_count as usize]
                .iter()
                .filter(|b| b.kind == 10)
                .count();
            if n_ubo > 0 {
                shaders_with_ubo += 1;
                ubo_bindings += n_ubo;
            }
            if has_opcode(words, 68) {
                shaders_with_array_len += 1;
            }
            unsafe { rn_air_free(spv, nbytes) };
        }
    }
    eprintln!(
        "VK1.3 UBO/RBA2 STATS: shaders_with_ubo={shaders_with_ubo}, ubo_bindings={ubo_bindings}, shaders_with_OpArrayLength={shaders_with_array_len}"
    );
    assert!(
        shaders_with_ubo >= 100,
        "expected >= 100 system shaders using RN_AIR_UNIFORM_BUFFER (10), got {shaders_with_ubo}"
    );
    assert_eq!(
        shaders_with_array_len, 0,
        "expected 0 OpArrayLength software bounds checks under VK_EXT_robustness2"
    );

    // 2. Check real Apple metallibs (CoreImage / MPS / QuartzCore) for Wave32 Direct subgroup pinning.
    let mut wave32_compute = 0usize;
    let mut wave32_fragment = 0usize;
    let mut wave32_sample = String::new();
    for mlib in [
        "/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib",
        "/System/Library/Frameworks/CoreImage.framework/Versions/A/Resources/default.metallib",
        "/System/Library/Frameworks/MetalPerformanceShaders.framework/Versions/A/Frameworks/MPSCore.framework/Versions/A/Resources/default.metallib",
        "/System/Library/Frameworks/MetalPerformanceShaders.framework/Versions/A/Frameworks/MPSFunctions.framework/Versions/A/Resources/default.metallib",
    ] {
        let Ok(bytes) = std::fs::read(mlib) else { continue };
        let Ok(Library::Metallib(m)) = container::parse(&bytes) else { continue };
        for f in &m.functions {
            let stage = match f.stage {
                FunctionStage::Kernel => 0,
                FunctionStage::Fragment => 2,
                _ => continue,
            };
            let cname = CString::new(f.name).unwrap();
            let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
            let mut spv: *mut u32 = std::ptr::null_mut();
            let mut nbytes = 0usize;
            let mut err = [0i8; 512];
            let rc = unsafe {
                rn_air_translate_stage(
                    stage,
                    f.bitcode.as_ptr() as *const _,
                    f.bitcode.len(),
                    cname.as_ptr(),
                    &mut info,
                    &mut spv,
                    &mut nbytes,
                    err.as_mut_ptr(),
                    err.len(),
                )
            };
            if rc != 0 {
                continue;
            }
            if info.required_subgroup_size == 32 {
                let words = unsafe { std::slice::from_raw_parts(spv, nbytes / 4) };
                spirv_val(words).unwrap_or_else(|e| panic!("spirv-val Wave32 {}: {e}", f.name));
                if stage == 0 {
                    assert_eq!(
                        info.requires_full_subgroups, 1,
                        "compute Wave32 shader {} should require full subgroups",
                        f.name
                    );
                    wave32_compute += 1;
                } else {
                    wave32_fragment += 1;
                }
                if wave32_sample.is_empty() {
                    wave32_sample = format!("{} (stage={}, full={}, {}B)", f.name, stage, info.requires_full_subgroups, nbytes);
                }
            }
            unsafe { rn_air_free(spv, nbytes) };
            if wave32_compute >= 5 {
                break;
            }
        }
        if wave32_compute >= 5 {
            break;
        }
    }
    eprintln!(
        "VK1.3 WAVE32 STATS: compute={wave32_compute}, fragment={wave32_fragment}, sample={wave32_sample}"
    );
    assert!(
        wave32_compute + wave32_fragment > 0,
        "expected at least one Wave32 Direct shader in system metallibs"
    );
}
