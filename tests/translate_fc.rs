//! Drives the C ABI the way the plug-in does: bitcode + stage + rn_air_const values in,
//! SPIR-V words + rn_air_kernel_info out. AIR_FC names the .bc file; the function constants
//! of ShadowHorizontalBlurFragment are all bool and are set to a plausible specialization.

use rn_air2spirv::{rn_air_const, rn_air_kernel_info, rn_air_translate_stage_fc};
use std::ffi::{CStr, CString};

#[test]
#[ignore = "requires AIR_FC pointing at an external .bc file"]
fn fc_translation() {
    let path = std::env::var("AIR_FC").expect("set AIR_FC to a .bc file");
    let code = std::fs::read(&path).expect("read bitcode");
    let entry = CString::new(std::env::var("AIR_ENTRY").unwrap_or_else(|_| {
        "ShadowHorizontalBlurFragment".to_string()
    }))
    .unwrap();
    // 52 bool constants of the shadow shaders: is_horizontal set, everything else clear.
    let mut values = [0u8; 52];
    values[0] = 1;
    let consts: Vec<rn_air_const> = (0..52usize)
        .map(|i| rn_air_const {
            index: i as i32,
            name: std::ptr::null(),
            size: 1,
            data: unsafe { values.as_ptr().add(i) } as *const _,
        })
        .collect();
    let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
    let mut spirv: *mut u32 = std::ptr::null_mut();
    let mut bytes = 0usize;
    let mut err = [0i8; 512];
    let rc = unsafe {
        rn_air_translate_stage_fc(
            2, // fragment
            code.as_ptr() as *const _,
            code.len(),
            entry.as_ptr(),
            consts.as_ptr(),
            consts.len() as u32,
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
    eprintln!(
        "ok: {} bytes of SPIR-V, {} bindings, set {}, rt_count {}",
        bytes, info.binding_count, info.set, info.render_target_count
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
