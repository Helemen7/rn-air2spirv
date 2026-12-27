// SPDX-License-Identifier: LGPL-3.0-or-later
//! Exercise the pinned translator alone, with the same owned kernel used by
//! the C and macOS tests. No Vulkan instance, loader, query or runtime device.
use metal2vulkan::{
    device::{Device, DeviceDescription},
    library::Library,
    pipeline::{
        AccessSet, BufferKind, ComputePipelineDescriptor, FunctionDescriptor, SlotClass,
        SlotInterface, Stage, StageSource, Window,
    },
    Budget,
};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

#[cfg_attr(test, test)]
fn copy_word_interface() {
    let source = match option_env!("M2V_REV") {
        Some(rev) => PathBuf::from(".upstream").join(rev),
        None => PathBuf::from(env::var_os("RN_M2V_METAL4_SOURCE").expect("missing pinned source")),
    };
    let profile = source.join("crates/metal2vulkan-validation/profiles/amd-780m-radv.json");
    let json = fs::read_to_string(profile).expect("read offline profile");
    let desc = DeviceDescription::from_khronos_json(&json, None).expect("parse offline profile");
    let device = Device::from_queries(desc).expect("offline device description");
    let air = match env::var_os("RN_M2V_METAL4_BITCODE") {
        Some(file) => fs::read(file).expect("read assembled copy_word"),
        None => {
            let out = Command::new(env::var_os("CLANG").unwrap_or_else(|| "clang".into()))
                .args([
                    "-c",
                    "-emit-llvm",
                    "-Wno-override-module",
                    "shaders/copy_word.ll",
                    "-o",
                    "-",
                ])
                .output()
                .expect("assemble copy_word");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            out.stdout
        }
    };
    let library = Library::from_air(&air).expect("decode AIR");
    let kernel = FunctionDescriptor::new(library.function("copy_word").expect("find copy_word"));
    let descriptor = ComputePipelineDescriptor::new(StageSource::Function(kernel));
    let pipeline = device
        .compile_compute_pipeline(&descriptor, &Budget::standard())
        .expect("translate copy_word");
    let slots = &pipeline.interface.slots;
    assert_eq!(slots.len(), 2);
    for (i, (slot, binding)) in slots.iter().enumerate() {
        assert_eq!(slot.stage, Stage::Kernel);
        assert_eq!(slot.class, SlotClass::Buffer);
        assert_eq!(slot.index, i as u32);
        let SlotInterface::Buffer(buffer) = binding else {
            panic!("unexpected {binding:?}")
        };
        assert_eq!(buffer.kind, BufferKind::Buffer);
        assert_eq!(buffer.access, [AccessSet::READ, AccessSet::WRITE][i]);
        assert_eq!(buffer.window, Window::Bounded { start: 0, len: 4 });
    }
    let words = &pipeline.stage.spirv;
    assert_eq!(words[0], 0x0723_0203);
    println!(
        "copy_word offline amd-780m-radv: buffer 0 R and 1 W, 4 B each, {} SPIR-V words",
        words.len()
    );
    if let Some(val) = env::var_os("SPIRV_VAL").filter(|v| !v.is_empty()) {
        let mut child = Command::new(val)
            .args(["--target-env", "vulkan1.3", "--scalar-block-layout", "-"])
            .stdin(Stdio::piped())
            .spawn()
            .expect("start spirv-val");
        let data: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        child.stdin.take().unwrap().write_all(&data).unwrap();
        assert!(child.wait().unwrap().success());
        println!("copy_word offline spirv-val passed");
    } else {
        println!("SKIP external SPIR-V validation: SPIRV_VAL unset");
    }
}

#[cfg(not(test))]
fn main() {
    copy_word_interface();
}
