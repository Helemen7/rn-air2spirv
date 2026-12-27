// SPDX-License-Identifier: LGPL-3.0-or-later
//! Exercise the pinned translator alone, with the same owned kernels used by
//! the command and macOS tests. No Vulkan instance, loader or runtime device.
use metal2vulkan::{
    device::{Device, DeviceDescription},
    library::Library,
    pipeline::{
        own_kernel, AccessSet, BufferKind, ComputePipeline, ComputePipelineDescriptor,
        FunctionDescriptor, KernelVariant, OwnKernel, PushField, PushLoc, SlotClass, SlotInterface,
        Stage, StageSource, TextureAccess, Window,
    },
    Budget,
};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

fn profile() -> Device {
    let source = match option_env!("M2V_REV") {
        Some(rev) => PathBuf::from(".upstream").join(rev),
        None => PathBuf::from(env::var_os("RN_M2V_METAL4_SOURCE").expect("missing pinned source")),
    };
    let profile = source.join("crates/metal2vulkan-validation/profiles/amd-780m-radv.json");
    let json = fs::read_to_string(profile).expect("read offline profile");
    let desc = DeviceDescription::from_khronos_json(&json, None).expect("parse offline profile");
    Device::from_queries(desc).expect("offline device description")
}

fn fixture(path: &str, name: &str) -> FunctionDescriptor {
    let air = match env::var_os("RN_M2V_METAL4_BITCODE_DIR") {
        Some(dir) => fs::read(PathBuf::from(dir).join(format!("{name}.bc"))).expect("read bitcode"),
        None => {
            let out = Command::new(env::var_os("CLANG").unwrap_or_else(|| "clang".into()))
                .args(["-c", "-emit-llvm", "-Wno-override-module", path, "-o", "-"])
                .output()
                .expect("assemble fixture");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            out.stdout
        }
    };
    let library = Library::from_air(&air).expect("decode AIR");
    FunctionDescriptor::new(library.function(name).expect("find kernel"))
}

fn translate(device: &Device, path: &str, name: &str) -> ComputePipeline {
    let kernel = fixture(path, name);
    let descriptor = ComputePipelineDescriptor::new(StageSource::Function(kernel));
    let pipeline = device
        .compile_compute_pipeline(&descriptor, &Budget::standard())
        .expect("translate compute pipeline");
    validate(&pipeline.stage.spirv, name);
    pipeline
}

fn validate(words: &[u32], name: &str) {
    assert_eq!(words[0], 0x0723_0203);
    println!("{name} offline amd-780m-radv: {} SPIR-V words", words.len());
    if let Some(val) = env::var_os("SPIRV_VAL").filter(|v| !v.is_empty()) {
        let mut child = Command::new(val)
            .args(["--target-env", "vulkan1.3", "--scalar-block-layout", "-"])
            .stdin(Stdio::piped())
            .spawn()
            .expect("start spirv-val");
        let data: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        child.stdin.take().unwrap().write_all(&data).unwrap();
        assert!(child.wait().unwrap().success());
        println!("{name} offline spirv-val passed");
    } else {
        println!("SKIP external SPIR-V validation: SPIRV_VAL unset");
    }
}

fn check_buffer(binding: &SlotInterface, access: AccessSet, len: u64) {
    let SlotInterface::Buffer(buffer) = binding else {
        panic!("unexpected {binding:?}")
    };
    assert_eq!(buffer.kind, BufferKind::Buffer);
    assert_eq!(buffer.access, access);
    assert_eq!(buffer.window, Window::Bounded { start: 0, len });
}

#[cfg_attr(test, test)]
fn copy_word_interface() {
    let pipeline = translate(&profile(), "shaders/copy_word.ll", "copy_word");
    let slots = &pipeline.interface.slots;
    assert_eq!(slots.len(), 2);
    for (i, (slot, binding)) in slots.iter().enumerate() {
        assert_eq!(slot.stage, Stage::Kernel);
        assert_eq!(slot.class, SlotClass::Buffer);
        assert_eq!(slot.index, i as u32);
        check_buffer(binding, [AccessSet::READ, AccessSet::WRITE][i], 4);
    }
    println!("copy_word: buffer 0 R and 1 W, 4 B each");
}

#[cfg_attr(test, test)]
fn sample_interface() {
    let pipeline = translate(&profile(), "tests/metal4_sample.ll", "sample_rgba");
    let slots = &pipeline.interface.slots;
    assert_eq!(slots.len(), 3);
    for (slot, binding) in slots {
        assert_eq!(slot.stage, Stage::Kernel);
        match (slot.class, slot.index, binding) {
            (SlotClass::Buffer, 0, b) => check_buffer(b, AccessSet::WRITE, 16),
            (SlotClass::Texture, 3, SlotInterface::Texture(t)) => {
                assert_eq!(t.access, TextureAccess::new(true, false, false));
            }
            (SlotClass::Sampler, 2, SlotInterface::Sampler(s)) => assert!(!s.compare),
            _ => panic!("unexpected slot {slot:?} {binding:?}"),
        }
    }
    println!("sample_rgba: texture 3, sampler 2, buffer 0 W 16 B");
}

#[cfg_attr(test, test)]
fn indirect_commands() {
    // Mirror the pinned runtime's commands_content lowering for this
    // partition-independent copy, including the record layout push fields.
    let device = profile();
    let kernel = fixture("shaders/copy_word.ll", "copy_word");
    let mut descriptor = ComputePipelineDescriptor::new(StageSource::Function(kernel.clone()));
    descriptor.support_indirect_command_buffers = true;
    let mut inputs = descriptor.lowering_inputs();
    inputs.indirect_records = true;
    inputs.stated_alignments = true;
    let variant = inputs.kernel_variant(KernelVariant::PartialThreadgroups);
    let compiled = device
        .compile_function(&kernel, &variant, &Budget::standard())
        .expect("lower kernel reading ICB records");
    assert!(!compiled.observes_threadgroup_partition());
    descriptor.kernel = StageSource::Compiled(compiled);
    let pipeline = device
        .compile_compute_pipeline(&descriptor, &Budget::standard())
        .expect("link ICB kernel");
    let fields = &pipeline.interface.push[0].fields;
    for wanted in [PushField::IndirectRecords, PushField::IndirectLayout] {
        assert!(fields
            .iter()
            .any(|f| f.field == wanted && matches!(f.loc, PushLoc::Push { .. })));
    }
    assert!(!fields.iter().any(|f| f.field == PushField::DispatchRegion));
    validate(&pipeline.stage.spirv, "copy_word ICB");
    let ranges =
        own_kernel(OwnKernel::RangeDispatches, device.profile()).expect("lower range kernel");
    validate(&ranges, "RangeDispatches");
}

#[cfg(not(test))]
fn main() {
    copy_word_interface();
    sample_interface();
    indirect_commands();
}
