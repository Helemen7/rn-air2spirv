//! A fragment function that reads [[color(n)]] (framebuffer fetch) translated under a render
//! state: METALLIB + AIR_ENTRY name the function, AIR_RP formats give the attachments
//! (comma list of MTLPixelFormat raw values; default one BGRA8Unorm).

use m2v_air::container::{self, FunctionStage, Library};
use rn_air2spirv::{rn_air_kernel_info, rn_air_render_state, rn_air_translate_stage_rp};
use std::ffi::{CStr, CString};

#[test]
#[ignore = "requires METALLIB/AIR_ENTRY pointing at an external .metallib file"]
fn rp_translation() {
    let path = std::env::var("METALLIB").expect("set METALLIB");
    let want = std::env::var("AIR_ENTRY").expect("set AIR_ENTRY");
    let bytes = std::fs::read(&path).expect("read metallib");
    let lib = container::parse(&bytes).expect("container");
    let Library::Metallib(m) = lib else { panic!("not a metallib") };
    let f = m
        .functions
        .iter()
        .find(|f| f.name == want && matches!(f.stage, FunctionStage::Fragment))
        .unwrap_or_else(|| panic!("no fragment function {want}"));

    // One BGRA8Unorm color attachment unless AIR_RP names the formats.
    let fmts: Vec<u32> = std::env::var("AIR_RP")
        .ok()
        .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![80]);
    let mut attachments = vec![rn_air2spirv::rn_air_attachment::default(); fmts.len()];
    for (i, a) in attachments.iter_mut().enumerate() {
        a.pixel_format = fmts[i];
        a.blending_enabled = 0;
        a.write_mask = 0xf;
        a.src_rgb = 0; // MTLBlendFactorOne
        a.dst_rgb = 1; // MTLBlendFactorZero
        a.src_a = 0;
        a.dst_a = 1;
        a.op_rgb = 0; // MTLBlendOperationAdd
        a.op_a = 0;
    }
    let rs = rn_air_render_state {
        attachments: attachments.as_ptr(),
        nattachments: attachments.len() as u32,
        depth_or_stencil: 1,
        alpha_to_coverage: 0,
        raster_sample_count: 1,
        rasterization_enabled: 1,
        max_call_stack_depth: 0,
        texture_write_rounding: 0,
    };
    let entry = CString::new(f.name).unwrap();
    let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
    let mut spirv: *mut u32 = std::ptr::null_mut();
    let mut nbytes = 0usize;
    let mut err = [0i8; 512];
    let rc = unsafe {
        rn_air_translate_stage_rp(
            2,
            f.bitcode.as_ptr() as *const _,
            f.bitcode.len(),
            entry.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &rs,
            &mut info,
            &mut spirv,
            &mut nbytes,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    let msg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
    assert_eq!(rc, 0, "translation failed: {msg}");
    assert!(!spirv.is_null() && nbytes > 0);
    eprintln!(
        "ok: {} bytes SPIR-V, {} bindings, set {}, rt {}",
        nbytes, info.binding_count, info.set, info.render_target_count
    );
    for i in 0..info.binding_count as usize {
        let b = info.bindings[i];
        eprintln!(
            "  binding {}: metal={} spirv={} kind={} dim={} writable={}",
            i, b.metal_index, b.binding, b.kind, b.dim, b.writable
        );
    }
    unsafe { rn_air2spirv::rn_air_free(spirv, nbytes) };
}
