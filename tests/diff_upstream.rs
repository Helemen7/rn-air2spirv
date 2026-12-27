//! Differential comparison between the upstream 64-slot dylib and our native 0.2.0 shell.
//! Compares return code, rn_air_kernel_info, and SPIR-V interface (Input/Output Locations,
//! DescriptorSet/Binding, BuiltIns, SpecIds, PushConstants, ExecutionModes) on real metallib
//! functions.

use m2v_air::container::{self, FunctionStage, Library};
use rn_air2spirv::{rn_air_const, rn_air_kernel_info};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};

type TranslateFcFn = unsafe extern "C" fn(
    c_int,
    *const c_void,
    usize,
    *const c_char,
    *const rn_air_const,
    u32,
    *mut rn_air_kernel_info,
    *mut *mut u32,
    *mut usize,
    *mut c_char,
    usize,
) -> c_int;
type FreeFn = unsafe extern "C" fn(*mut u32, usize);

struct SpvSummary {
    exec_modes: Vec<String>,
    inputs: Vec<(u32, Option<u32>, Option<u32>, String)>,  // (id, loc, builtin, name)
    outputs: Vec<(u32, Option<u32>, Option<u32>, String)>, // (id, loc, builtin, name)
    descriptors: Vec<(u32, u32, u32, String)>,             // (set, binding, id, name)
    spec_ids: Vec<(u32, u32, String)>,                     // (spec_id, id, name)
    push_vars: Vec<(u32, String)>,
}

fn summarize_spv(words: &[u32]) -> SpvSummary {
    let mut names: BTreeMap<u32, String> = BTreeMap::new();
    let mut locs: BTreeMap<u32, u32> = BTreeMap::new();
    let mut builtins: BTreeMap<u32, u32> = BTreeMap::new();
    let mut sets: BTreeMap<u32, u32> = BTreeMap::new();
    let mut binds: BTreeMap<u32, u32> = BTreeMap::new();
    let mut specs: BTreeMap<u32, u32> = BTreeMap::new();
    let mut storage: BTreeMap<u32, u32> = BTreeMap::new();
    let mut exec_modes = Vec::new();

    let mut i = 5usize;
    while i < words.len() {
        let wc = (words[i] >> 16) as usize;
        if wc == 0 || i + wc > words.len() {
            break;
        }
        let op = words[i] & 0xffff;
        match op {
            5 if wc >= 3 => {
                // OpName
                let id = words[i + 1];
                let mut bytes = Vec::new();
                for &w in &words[i + 2..i + wc] {
                    for b in w.to_le_bytes() {
                        if b == 0 {
                            break;
                        }
                        bytes.push(b);
                    }
                }
                names.insert(id, String::from_utf8_lossy(&bytes).into_owned());
            }
            16 if wc >= 3 => {
                // OpExecutionMode
                let mode = words[i + 2];
                let extra: Vec<u32> = words[i + 3..i + wc].to_vec();
                exec_modes.push(format!("mode={mode} args={extra:?}"));
            }
            71 if wc >= 3 => {
                // OpDecorate
                let id = words[i + 1];
                let dec = words[i + 2];
                if wc >= 4 {
                    let val = words[i + 3];
                    match dec {
                        30 => { locs.insert(id, val); }
                        11 => { builtins.insert(id, val); }
                        34 => { sets.insert(id, val); }
                        33 => { binds.insert(id, val); }
                        1 => { specs.insert(id, val); }
                        _ => {}
                    }
                }
            }
            59 if wc >= 4 => {
                // OpVariable
                storage.insert(words[i + 2], words[i + 3]);
            }
            _ => {}
        }
        i += wc;
    }

    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut descriptors = Vec::new();
    let mut push_vars = Vec::new();
    for (&id, &sc) in &storage {
        let name = names.get(&id).cloned().unwrap_or_default();
        match sc {
            1 => inputs.push((id, locs.get(&id).copied(), builtins.get(&id).copied(), name)),
            3 => outputs.push((id, locs.get(&id).copied(), builtins.get(&id).copied(), name)),
            9 => push_vars.push((id, name)),
            0 | 2 | 12 => {
                if let (Some(&s), Some(&b)) = (sets.get(&id), binds.get(&id)) {
                    descriptors.push((s, b, id, name));
                }
            }
            _ => {}
        }
    }
    inputs.sort_by_key(|x| (x.1.unwrap_or(999), x.2.unwrap_or(999)));
    outputs.sort_by_key(|x| (x.1.unwrap_or(999), x.2.unwrap_or(999)));
    descriptors.sort_by_key(|x| (x.0, x.1));
    let mut spec_ids: Vec<_> = specs
        .iter()
        .map(|(&id, &sid)| (sid, id, names.get(&id).cloned().unwrap_or_default()))
        .collect();
    spec_ids.sort_by_key(|x| x.0);

    SpvSummary {
        exec_modes,
        inputs,
        outputs,
        descriptors,
        spec_ids,
        push_vars,
    }
}

fn dump_result(label: &str, rc: c_int, err: &[i8], info: &rn_air_kernel_info, words: &[u32]) {
    let emsg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
    if rc != 0 {
        eprintln!("  [{label}] FAILED rc={rc}: {emsg}");
        return;
    }
    let s = summarize_spv(words);
    eprintln!(
        "  [{label}] OK {}B set={} rt={:?} vidx={} iidx={} local={:?} spec={:?} push={}",
        words.len() * 4,
        info.set,
        &info.render_target_locations[..info.render_target_count as usize],
        info.uses_vertex_index,
        info.uses_instance_index,
        info.local_size,
        info.local_size_spec_ids,
        info.dispatch_push_bytes
    );
    for i in 0..info.binding_count as usize {
        let b = info.bindings[i];
        eprintln!(
            "    bind[{i}]: metal={} spv={} kind={} dim={} w={} samp=(min={},mag={},mip={},addr={:?},px={},bdr={})",
            b.metal_index, b.binding, b.kind, b.dim, b.writable,
            b.min_filter, b.mag_filter, b.mip_filter, b.address, b.pixel_coords, b.border
        );
    }
    eprintln!("    spv descriptors: {:?}", s.descriptors);
    eprintln!("    spv inputs:      {:?}", s.inputs);
    eprintln!("    spv outputs:     {:?}", s.outputs);
    if !s.spec_ids.is_empty() {
        eprintln!("    spv spec_ids:    {:?}", s.spec_ids);
    }
    if !s.push_vars.is_empty() {
        eprintln!("    spv push_vars:   {:?}", s.push_vars);
    }
    if !s.exec_modes.is_empty() {
        eprintln!("    spv exec_modes:  {:?}", s.exec_modes);
    }
}

#[test]
#[ignore = "requires /System/Library metallibs and legacy upstream dylib"]
fn diff_upstream_vs_native() {
    let upstream_dir = "/Users/Shared/rednavi-air/vk-upstream64";
    std::env::set_var("METAL2VULKAN_LLVM_DIS", format!("{upstream_dir}/llvm-dis"));
    std::env::set_var("METAL2VULKAN_SPIRV_VAL", format!("{upstream_dir}/spirv-val"));
    std::env::set_var("METAL2VULKAN_NO_VALIDATE", "1");
    std::env::set_var("NVMTL_NO_BINDLESS_ALL", "1");

    let lib_path = CString::new(format!("{upstream_dir}/librn_air2spirv.dylib")).unwrap();
    let lib = unsafe { libc::dlopen(lib_path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    assert!(!lib.is_null(), "failed to dlopen upstream dylib");
    let up_fn: TranslateFcFn = unsafe {
        std::mem::transmute(libc::dlsym(lib, c"rn_air_translate_stage_fc".as_ptr()))
    };
    let up_free: FreeFn = unsafe {
        std::mem::transmute(libc::dlsym(lib, c"rn_air_free".as_ptr()))
    };

    let cases: &[(&str, &str)] = &[
        ("/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib", "fixed_vert_lpf_spc"),
        ("/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib", "fixed_frag_lpf_cpf"),
        ("/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib", "downsample_blur_vert_lpf"),
        ("/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib", "downsample_4_frag_lpf"),
        ("/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib", "SimpleColorVertex"),
        ("/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib", "SimpleColorFragment"),
        ("/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib", "UberCompositeVertex"),
        ("/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib", "SimpleVertexShadow"),
        ("/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib", "mipGenPolyphaseFast_Wodd_Hodd"),
        ("/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib", "ViewportToNDC"),
        ("/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib", "GPUPass"),
    ];

    for &(mlib_path, fn_name) in cases {
        let bytes = std::fs::read(mlib_path).expect("read metallib");
        let Library::Metallib(m) = container::parse(&bytes).expect("parse") else { panic!() };
        let f = m.functions.iter().find(|f| f.name == fn_name).unwrap_or_else(|| panic!("no {fn_name}"));
        let stage = match f.stage {
            FunctionStage::Kernel => 0,
            FunctionStage::Vertex => 1,
            FunctionStage::Fragment => 2,
            _ => continue,
        };
        let cname = CString::new(fn_name).unwrap();
        eprintln!("\n=== {fn_name} (stage={stage}) ===");

        // Upstream
        let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
        let mut spv: *mut u32 = std::ptr::null_mut();
        let mut nbytes = 0usize;
        let mut err = [0i8; 512];
        let rc = unsafe {
            up_fn(stage, f.bitcode.as_ptr() as *const _, f.bitcode.len(), cname.as_ptr(),
                  std::ptr::null(), 0, &mut info, &mut spv, &mut nbytes, err.as_mut_ptr(), err.len())
        };
        let words = if rc == 0 && !spv.is_null() {
            unsafe { std::slice::from_raw_parts(spv, nbytes / 4) }
        } else { &[] };
        dump_result("UPSTREAM", rc, &err, &info, words);
        if !spv.is_null() { unsafe { up_free(spv, nbytes) }; }

        // Native
        let mut info2: rn_air_kernel_info = unsafe { std::mem::zeroed() };
        let mut spv2: *mut u32 = std::ptr::null_mut();
        let mut nbytes2 = 0usize;
        let mut err2 = [0i8; 512];
        let rc2 = unsafe {
            rn_air2spirv::rn_air_translate_stage_fc(stage, f.bitcode.as_ptr() as *const _, f.bitcode.len(), cname.as_ptr(),
                  std::ptr::null(), 0, &mut info2, &mut spv2, &mut nbytes2, err2.as_mut_ptr(), err2.len())
        };
        let words2 = if rc2 == 0 && !spv2.is_null() {
            unsafe { std::slice::from_raw_parts(spv2, nbytes2 / 4) }
        } else { &[] };
        dump_result("NATIVE  ", rc2, &err2, &info2, words2);
        if !spv2.is_null() { unsafe { rn_air2spirv::rn_air_free(spv2, nbytes2) }; }
    }
}
