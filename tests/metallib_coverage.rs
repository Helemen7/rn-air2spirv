//! Coverage of a real metallib through the C ABI: every function of the file is translated
//! with the stage its TYPE tag names, and the failures are bucketed by their normalised reason.
//! METALLIB names the file (a fat file's AIR slice is picked by the container layer itself).
//! AIR_LIMIT caps how many functions are tried.

use m2v_air::container::{self, FunctionStage, Library};
use rn_air2spirv::{rn_air_kernel_info, rn_air_translate_stage};
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};

fn normalise(err: &str) -> String {
    let mut out = String::new();
    let mut last_hash = false;
    for c in err.chars().take(120) {
        if c.is_ascii_digit() {
            if !last_hash && !out.is_empty() {
                out.push('#');
                last_hash = true;
            }
        } else {
            out.push(c);
            last_hash = false;
        }
    }
    out
}

#[test]
#[ignore = "requires METALLIB pointing at an external .metallib file"]
fn metallib_coverage() {
    let path = std::env::var("METALLIB").expect("set METALLIB to a .metallib");
    let bytes = std::fs::read(&path).expect("read metallib");
    let lib = container::parse(&bytes).expect("container");
    let Library::Metallib(m) = lib else {
        panic!("not a metallib");
    };
    let limit: usize = std::env::var("AIR_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(usize::MAX);
    let mut ok = [0usize; 3];
    let mut fail = [0usize; 3];
    let mut skipped = 0usize;
    let mut buckets: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut tried = 0usize;
    for f in &m.functions {
        let stage = match f.stage {
            FunctionStage::Vertex => 1,
            FunctionStage::Fragment => 2,
            FunctionStage::Kernel => 0,
            _ => {
                skipped += 1;
                continue;
            }
        };
        if tried >= limit {
            break;
        }
        tried += 1;
        let entry = CString::new(f.name).unwrap();
        let mut info: rn_air_kernel_info = unsafe { std::mem::zeroed() };
        let mut spirv: *mut u32 = std::ptr::null_mut();
        let mut nbytes = 0usize;
        let mut err = [0i8; 512];
        let rc = unsafe {
            rn_air_translate_stage(
                stage,
                f.bitcode.as_ptr() as *const _,
                f.bitcode.len(),
                entry.as_ptr(),
                &mut info,
                &mut spirv,
                &mut nbytes,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc == 0 {
            ok[stage as usize] += 1;
            unsafe { rn_air2spirv::rn_air_free(spirv, nbytes) };
        } else {
            fail[stage as usize] += 1;
            let msg = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
            let key = normalise(&msg);
            buckets
                .entry(key)
                .or_insert_with(|| (0, format!("{}: {}", f.name, &msg[..msg.len().min(110)])))
                .0 += 1;
        }
    }
    eprintln!(
        "{}: {} functions, tried {} ({} vertex {} fragment {} kernel ok; {} vertex {} fragment {} kernel failed; {} skipped)",
        path, m.functions.len(), tried,
        ok[1], ok[2], ok[0], fail[1], fail[2], fail[0], skipped
    );
    for (k, (n, ex)) in &buckets {
        eprintln!("  {:5} x {}\n         e.g. {}", n, k, ex);
    }
}
