//! Link the LLVM archives the `llvm-inproc` feature disassembles bitcode with.
//!
//! The archives are the static libraries of an LLVM release (llvm-config's component closure of
//! `core bitreader irprinter support demangle targetparser option remarks binaryformat
//! bitstreamreader`), kept outside the repository: `RN_LLVM_LIB_DIR` names the directory, and
//! the default is `../llvm/LLVM-19.1.7-macOS-X64/lib` next to this crate. They hold LLVM
//! bitcode, which the Apple linker lowers during the final link; nothing of them ships in the
//! sources.

fn main() {
    if std::env::var_os("CARGO_FEATURE_LLVM_INPROC").is_none() {
        return;
    }
    let dir = std::env::var("RN_LLVM_LIB_DIR").unwrap_or_else(|_| {
        format!(
            "{}/../llvm/LLVM-19.1.7-macOS-X64/lib",
            env!("CARGO_MANIFEST_DIR")
        )
    });
    println!("cargo:rustc-link-search=native={dir}");
    for lib in [
        "Analysis",
        "AsmParser",
        "BinaryFormat",
        "BitReader",
        "BitstreamReader",
        "Core",
        "DebugInfoBTF",
        "DebugInfoCodeView",
        "DebugInfoDWARF",
        "DebugInfoMSF",
        "DebugInfoPDB",
        "Demangle",
        "IRPrinter",
        "IRReader",
        "MC",
        "MCParser",
        "Object",
        "Option",
        "ProfileData",
        "Remarks",
        "Support",
        "Symbolize",
        "TargetParser",
        "TextAPI",
    ] {
        println!("cargo:rustc-link-lib=static=LLVM{lib}");
    }
    // LLVM is C++; the archives' objects need the C++ runtime.
    println!("cargo:rustc-link-lib=dylib=c++");
    println!("cargo:rerun-if-env-changed=RN_LLVM_LIB_DIR");
}
