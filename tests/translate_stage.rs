//! Drives the C ABI the way the plug-in does for a stage without constants: bitcode + stage
//! in, SPIR-V words + rn_air_kernel_info out. AIR_STAGE names the .bc file, AIR_STAGE_KIND
//! the stage (0 kernel, 1 vertex, 2 fragment), AIR_ENTRY the function name.

use rn_air2spirv::{rn_air_kernel_info, rn_air_translate_stage};
use std::ffi::{CStr, CString};

#[test]
#[ignore = "requires AIR_STAGE/AIR_ENTRY pointing at an external .bc file"]
fn stage_translation() {
    let path = std::env::var("AIR_STAGE").expect("set AIR_STAGE to a .bc file");
    let code = std::fs::read(&path).expect("read bitcode");
    let entry = CString::new(std::env::var("AIR_ENTRY").expect("set AIR_ENTRY")).unwrap();
    let stage: i32 = std::env::var("AIR_STAGE_KIND")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
    let mut spirv: *mut u32 = std::ptr::null_mut();
    let mut bytes = 0usize;
    let mut err = [0i8; 512];
    let rc = unsafe {
        rn_air_translate_stage(
            stage,
            code.as_ptr() as *const _,
            code.len(),
            entry.as_ptr(),
            &mut info,
            &mut spirv,
            &mut bytes,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    let message = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
    assert_eq!(rc, 0, "translation failed: {message}");
    assert!(!spirv.is_null() && bytes > 0);
    if let Ok(dump) = std::env::var("AIR_DUMP_SPV") {
        let words = unsafe { std::slice::from_raw_parts(spirv, bytes / 4) };
        let mut f = std::fs::File::create(&dump).unwrap();
        use std::io::Write;
        for w in words {
            f.write_all(&w.to_le_bytes()).unwrap();
        }
    }
    eprintln!(
        "ok: {} bytes of SPIR-V, {} bindings, set {}, rt_count {}, vertex_index {}, instance_index {}",
        bytes, info.binding_count, info.set, info.render_target_count,
        info.uses_vertex_index, info.uses_instance_index
    );
    for i in 0..info.binding_count as usize {
        let b = info.bindings[i];
        eprintln!(
            "  binding {}: metal={} spirv={} kind={} dim={} writable={}",
            i, b.metal_index, b.binding, b.kind, b.dim, b.writable
        );
    }
    unsafe { rn_air2spirv::rn_air_free(spirv, bytes) };
}
