//! DaVinci Resolve's display shader (compiled from Metal source at run time) loads a float4 through a struct that wraps
//! a struct that holds an array of four ints; the translator failed "non-bitcastable pointee ... to Vector(Float, 4)".
use metal2vulkan::passes::Stage;
use metal2vulkan::translate_sanitized_native;
use std::io::Write;

#[test]
fn a_float4_loaded_through_a_wrapped_int_array_translates() {
    let dir = std::env::temp_dir().join(format!("m2v_nested_vec_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    for (name, ll) in [("gep", include_str!("fixtures/srclib/a.ll")), ("copy", include_str!("fixtures/srclib/b.ll"))] {
        let r = translate_sanitized_native(ll, Stage::Vertex, &dir);
        let spv = r.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let val = std::process::Command::new("spirv-val").args(["--target-env", "vulkan1.2", "-"]).stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().and_then(|mut c| { c.stdin.take().unwrap().write_all(&spv)?; c.wait_with_output() });
        if let Ok(out) = val { assert!(out.status.success(), "{name}: spirv-val: {}", String::from_utf8_lossy(&out.stderr)); }
    }
}
