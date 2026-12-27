//! Dumps what the AIR of a bitcode file declares: the ABI entries and the function constants,
//! so the C-ABI reflection can be checked against the metadata a real metallib carries.
//! Run with `cargo test --test abi_probe -- --nocapture`, path in AIR_PROBE.

use m2v_air::budget::{Budget, Meter};

#[test]
#[ignore = "requires AIR_PROBE pointing at an external .bc file"]
fn abi_probe() {
    let path = std::env::var("AIR_PROBE").expect("set AIR_PROBE to a .bc file");
    let code = std::fs::read(&path).expect("read the bitcode");
    let (_w, stream) = m2v_air::container::bitcode_stream(&code).expect("bitcode stream");
    let mut meter = Meter::new(&Budget::standard());
    let decoded = m2v_air::decode(stream, &mut meter).expect("decode");
    let abi = &decoded.abi;
    eprintln!("== {path}");
    for e in &abi.entries {
        eprintln!("entry: name={} stage={:?}", e.name, e.stage);
        for p in &e.params {
            eprintln!("  param {}: role={:?} name={:?} unused={}", p.param, p.role, p.name, p.unused);
        }
        for o in &e.outputs {
            eprintln!("  output: {:?}", o);
        }
    }
    for d in &abi.function_constants {
        eprintln!(
            "fc: index={} name={} type_name={} data_type={:?} ty={:?}",
            d.index, d.name, d.type_name, d.data_type, d.ty
        );
    }
    eprintln!("function constants: {}", abi.function_constants.len());
}
