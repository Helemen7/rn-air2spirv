//! No Vulkan loader or display service is opened by these tests.
use metal2vulkan::{
    device::{Device, DeviceDescription},
    library::{FunctionConstantValue, FunctionConstantValues, Library},
    metal::{DataType, PixelFormat, VertexFormat},
    pipeline::{
        ColorAttachmentDescriptor, ComputePipelineDescriptor, FunctionDescriptor,
        RenderPipelineDescriptor, StageSource, VertexAttributeDescriptor,
        VertexBufferLayoutDescriptor, VertexDescriptor,
    },
    Budget,
};
use rn_m2v::*;
use std::{
    process::Command,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

fn air(name: &str) -> Vec<u8> {
    let result = Command::new("clang")
        .args([
            "-c",
            "-emit-llvm",
            "-Wno-override-module",
            &format!("shaders/{name}.ll"),
            "-o",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

fn radv_profile() -> Device {
    let json = std::fs::read_to_string(format!(
        ".upstream/{}/crates/metal2vulkan-validation/profiles/amd-780m-radv.json",
        env!("M2V_REV")
    ))
    .unwrap();

    Device::from_queries(DeviceDescription::from_khronos_json(&json, None).unwrap()).unwrap()
}

fn check_spirv(words: &[u32]) {
    assert_eq!(words[0], 0x07230203);
    if let Some(val) = std::env::var_os("SPIRV_VAL") {
        use std::io::Write;
        let mut child = Command::new(val)
            .args(["--target-env", "vulkan1.3", "--scalar-block-layout", "-"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let bytes: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn translate_compute_and_render_on_radv_profile() {
    let device = radv_profile();
    let budget = Budget::standard();
    let lib = Library::from_air(&air("copy_word")).unwrap();
    let kernel = FunctionDescriptor::new(lib.function("copy_word").unwrap());
    let compute = device
        .compile_compute_pipeline(
            &ComputePipelineDescriptor::new(StageSource::Function(kernel)),
            &budget,
        )
        .unwrap();
    check_spirv(&compute.stage.spirv);
    let lib = Library::from_air(&air("fullscreen")).unwrap();
    let stage = |name| StageSource::Function(FunctionDescriptor::new(lib.function(name).unwrap()));
    for format in [PixelFormat::RGBA8Unorm, PixelFormat::BGRA8Unorm] {
        let mut desc = RenderPipelineDescriptor::new(stage("fullscreen_vertex"));
        desc.fragment = Some(stage("constant_color"));
        desc.color_attachments[0] = Some(ColorAttachmentDescriptor::new(format));
        let render = device.compile_render_pipeline(&desc, &budget).unwrap();
        assert_eq!(render.stages.len(), 2);
        for s in &render.stages {
            check_spirv(&s.spirv);
        }
    }
}

#[test]
fn runtime_accepts_both_stages_in_one_library() {
    let bytes = air("fullscreen");
    let mut lib = ptr::null_mut();
    let mut err = [0; 256];
    unsafe {
        assert_eq!(
            rn_m2v_library_new(
                bytes.as_ptr(),
                bytes.len(),
                &mut lib,
                err.as_mut_ptr(),
                err.len()
            ),
            0
        );
        assert_eq!(rn_m2v_function_type(lib, c"fullscreen_vertex".as_ptr()), 1);
        assert_eq!(rn_m2v_function_type(lib, c"constant_color".as_ptr()), 2);
        assert_eq!(rn_m2v_function_type(lib, c"absent".as_ptr()), -1);
        rn_m2v_library_release(lib);
    }
}

#[test]
fn rejected_import_returns_owner_exactly_once() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn release(_: *mut std::ffi::c_void) {
        DROPS.fetch_add(1, Ordering::Relaxed);
    }
    let mut err = [1; 4];
    unsafe {
        assert_ne!(
            rn_m2v_buffer_from_host_owned(
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                Some(release),
                ptr::null_mut(),
                err.as_mut_ptr(),
                err.len()
            ),
            0
        );
    }
    assert_eq!(DROPS.load(Ordering::Relaxed), 1);
    assert_eq!(err[3], 0);
}

#[test]
fn core_display_real_metallib_offscreen() {
    let path =
        "/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib";
    let bytes = std::fs::read(path).unwrap();
    let runtime = metal2vulkan_runtime::Library::parse(&bytes).unwrap();
    let library = Library::parse(&bytes).unwrap();
    let device = radv_profile();
    let stage = |name| {
        runtime.function(name).unwrap();
        let mut desc = FunctionDescriptor::new(library.function(name).unwrap());
        desc.specialized = true;
        StageSource::Function(desc)
    };
    let mut desc = RenderPipelineDescriptor::new(stage("ViewportToNDC"));
    desc.fragment = Some(stage("ColorFill"));
    desc.color_attachments[0] = Some(ColorAttachmentDescriptor::new(PixelFormat::BGRA8Unorm));
    let pipeline = device
        .compile_render_pipeline(&desc, &Budget::standard())
        .unwrap();
    assert_eq!(pipeline.stages.len(), 2);
    for s in &pipeline.stages {
        check_spirv(&s.spirv);
    }

    let mut pass = FunctionDescriptor::new(library.function("GPUPass").unwrap());
    let zero = || FunctionConstantValue::new(DataType::UInt, 0_u32.to_le_bytes().to_vec());
    pass.constants = FunctionConstantValues::defaults()
        .with_index(0, zero())
        .with_index(1, zero());
    pass.specialized = true;
    desc.fragment = Some(StageSource::Function(pass));
    let pipeline = device
        .compile_render_pipeline(&desc, &Budget::standard())
        .unwrap();
    assert_eq!(pipeline.stages.len(), 2);
    for s in &pipeline.stages {
        check_spirv(&s.spirv);
    }
}

#[test]
fn quartz_compositor_real_metallib_offscreen() {
    let bytes =
        std::fs::read("/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib")
            .unwrap();
    let library = Library::parse(&bytes).unwrap();
    let stage = |name| {
        let mut fun = FunctionDescriptor::new(library.function(name).unwrap());
        fun.specialized = true;
        StageSource::Function(fun)
    };
    let mut desc = RenderPipelineDescriptor::new(stage("fixed_vert_lph_spc"));
    desc.fragment = Some(stage("fixed_frag_lph_cph"));
    desc.color_attachments[0] = Some(ColorAttachmentDescriptor::new(PixelFormat::BGRA8Unorm));
    let mut vertex = VertexDescriptor::new();
    use VertexFormat::*;
    for (i, (format, offset)) in [
        (Float4, 0),
        (Float2, 16),
        (Float2, 24),
        (Half4, 32),
        (Float, 40),
    ]
    .into_iter()
    .enumerate()
    {
        vertex
            .attributes
            .insert(i as u32, VertexAttributeDescriptor::new(format, offset, 0));
    }
    vertex
        .layouts
        .insert(0, VertexBufferLayoutDescriptor::new(Some(44)));
    desc.vertex_descriptor = Some(vertex);
    let pipeline = radv_profile()
        .compile_render_pipeline(&desc, &Budget::standard())
        .unwrap();
    assert_eq!(pipeline.stages.len(), 2);
    for s in &pipeline.stages {
        check_spirv(&s.spirv);
    }
}

#[test]
fn refused_event_notification_drops_its_context() {
    static RELEASED: AtomicUsize = AtomicUsize::new(0);
    static NOTIFIED: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn release(_: *mut std::ffi::c_void) {
        RELEASED.fetch_add(1, Ordering::Relaxed);
    }
    extern "C" fn notify(_: *mut std::ffi::c_void, _: u64) {
        NOTIFIED.fetch_add(1, Ordering::Relaxed);
    }
    unsafe {
        assert_ne!(
            rn_m2v_event_notify(ptr::null(), 8, ptr::null_mut(), notify, release),
            0
        );
    }
    assert_eq!(RELEASED.load(Ordering::Relaxed), 1);
    assert_eq!(NOTIFIED.load(Ordering::Relaxed), 0);
}

#[test]
fn skylight_compositor_real_metallib_offscreen() {
    let bytes = std::fs::read(
        "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib",
    )
    .unwrap();
    let library = Library::parse(&bytes).unwrap();
    let device = radv_profile();
    let stage = |name| {
        let mut fun = FunctionDescriptor::new(library.function(name).unwrap());
        fun.specialized = true;
        StageSource::Function(fun)
    };
    let mut vertex = VertexDescriptor::new();
    vertex.attributes.insert(
        0,
        VertexAttributeDescriptor::new(VertexFormat::Float4, 0, 0),
    );
    vertex.attributes.insert(
        1,
        VertexAttributeDescriptor::new(VertexFormat::Float2, 16, 0),
    );
    vertex.attributes.insert(
        2,
        VertexAttributeDescriptor::new(VertexFormat::Float, 24, 0),
    );
    vertex
        .layouts
        .insert(0, VertexBufferLayoutDescriptor::new(Some(28)));
    for (vs, fs) in [
        ("SimpleColorVertex", "SimpleColorFragment"),
        ("SimpleVertex", "SimpleTextureFragment"),
        ("UberCompositeVertex", "UberCompositeFragment"),
    ] {
        let mut desc = RenderPipelineDescriptor::new(stage(vs));
        desc.fragment = Some(stage(fs));
        desc.color_attachments[0] = Some(ColorAttachmentDescriptor::new(PixelFormat::BGRA8Unorm));
        desc.vertex_descriptor = Some(vertex.clone());
        let pipeline = device
            .compile_render_pipeline(&desc, &Budget::standard())
            .unwrap();
        assert_eq!(pipeline.stages.len(), 2);
        for s in &pipeline.stages {
            check_spirv(&s.spirv);
        }
    }
}

#[test]
fn mps_image_real_metallib_offscreen() {
    let bytes = std::fs::read(
        "/System/Library/Frameworks/MetalPerformanceShaders.framework/Versions/A/Frameworks/MPSImage.framework/Versions/A/Resources/default.metallib",
    )
    .unwrap();
    let library = Library::parse(&bytes).unwrap();
    let device = radv_profile();
    let u32_val = |v: u32| FunctionConstantValue::new(DataType::UInt, v.to_le_bytes().to_vec());
    let bool_val = |v: bool| FunctionConstantValue::new(DataType::Bool, vec![u8::from(v)]);

    // Exact kernels + function constants requested by SkyLight desktop_window_effects_update (MPSImageIntegral).
    for name in ["sum_rgba_columns", "sum_rgba_rows"] {
        let mut fun = FunctionDescriptor::new(library.function(name).unwrap());
        fun.constants = FunctionConstantValues::defaults().with_index(127, u32_val(8));
        fun.specialized = true;
        let compute = device
            .compile_compute_pipeline(
                &ComputePipelineDescriptor::new(StageSource::Function(fun)),
                &Budget::standard(),
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        check_spirv(&compute.stage.spirv);
    }

    // Also test MPSImageGaussianBlur kernels.
    for name in ["D2F6H", "D2F6V", "F13H", "F13V", "U2P3F3H", "U2P3F3V"] {
        let mut fun = FunctionDescriptor::new(library.function(name).unwrap());
        fun.constants = FunctionConstantValues::defaults()
            .with_index(0, bool_val(false))
            .with_index(127, u32_val(8));
        fun.specialized = true;
        let compute = device
            .compile_compute_pipeline(
                &ComputePipelineDescriptor::new(StageSource::Function(fun)),
                &Budget::standard(),
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        check_spirv(&compute.stage.spirv);
    }
}

#[test]
fn core_image_and_skylight_shadow_blur_metallibs_offscreen() {
    let device = radv_profile();
    let ci_bytes = std::fs::read(
        "/System/Library/Frameworks/CoreImage.framework/Versions/A/Resources/default.metallib",
    )
    .unwrap();
    let ci_lib = Library::parse(&ci_bytes).unwrap();
    for name in [
        "convert_rgb8_to_rgba8_texture",
        "convert_rgb8_to_rgba8_buffer",
        "halfToAlphaBL",
    ] {
        let mut fun = FunctionDescriptor::new(ci_lib.function(name).unwrap());
        fun.specialized = true;
        let compute = device
            .compile_compute_pipeline(
                &ComputePipelineDescriptor::new(StageSource::Function(fun)),
                &Budget::standard(),
            )
            .unwrap_or_else(|e| panic!("CoreImage {name}: {e}"));
        check_spirv(&compute.stage.spirv);
    }

    let sl_bytes = std::fs::read(
        "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib",
    )
    .unwrap();
    let sl_lib = Library::parse(&sl_bytes).unwrap();
    let stage = |name| {
        let mut fun = FunctionDescriptor::new(sl_lib.function(name).unwrap());
        fun.specialized = true;
        StageSource::Function(fun)
    };
    let mut vertex = VertexDescriptor::new();
    vertex.attributes.insert(
        0,
        VertexAttributeDescriptor::new(VertexFormat::Float4, 0, 0),
    );
    vertex.attributes.insert(
        1,
        VertexAttributeDescriptor::new(VertexFormat::Float2, 16, 0),
    );
    vertex
        .layouts
        .insert(0, VertexBufferLayoutDescriptor::new(Some(24)));
    for (vs, fs, fmt) in [
        (
            "SimpleVertexShadow",
            "ShadowHorizontalBlurFragment",
            PixelFormat::BGRA8Unorm,
        ),
        (
            "SimpleVertexShadow",
            "ShadowVerticalBlurFragment",
            PixelFormat::R8Unorm,
        ),
        (
            "SimpleVertexShadow",
            "ShadowVerticalBlurRGBAFragment",
            PixelFormat::BGRA8Unorm,
        ),
        (
            "SimpleVertex",
            "GroupFadeTextureFragment",
            PixelFormat::BGRA8Unorm,
        ),
    ] {
        let mut desc = RenderPipelineDescriptor::new(stage(vs));
        desc.fragment = Some(stage(fs));
        desc.color_attachments[0] = Some(ColorAttachmentDescriptor::new(fmt));
        desc.vertex_descriptor = Some(vertex.clone());
        let pipeline = device
            .compile_render_pipeline(&desc, &Budget::standard())
            .unwrap_or_else(|e| panic!("SkyLight {vs}+{fs}: {e}"));
        assert_eq!(pipeline.stages.len(), 2);
        for s in &pipeline.stages {
            check_spirv(&s.spirv);
        }
    }
}

fn fixture(name: &str) -> Vec<u8> {
    let file = format!(
        ".upstream/{}/crates/metal2vulkan-validation/fixtures/public/{name}.ll",
        env!("M2V_REV")
    );
    let result = Command::new("clang")
        .args(["-c", "-emit-llvm", "-Wno-override-module", &file, "-o", "-"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn translate_indirect_and_visible_function_kernels() {
    let device = radv_profile();
    for name in [
        "kernel_icb_encode_compute_commands",
        "kernel_icb_encode_render_commands",
        "kernel_visible_function_table_query",
    ] {
        let lib = Library::from_air(&fixture(name)).unwrap();
        let f = FunctionDescriptor::new(lib.function(name).unwrap());
        let desc = ComputePipelineDescriptor::new(StageSource::Function(f));
        let result = device
            .compile_compute_pipeline(&desc, &Budget::standard())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        check_spirv(&result.stage.spirv);
    }
}

#[test]
fn translate_mesh_stages() {
    use metal2vulkan::pipeline::MeshPipelineDescriptor;
    let device = radv_profile();
    let lib = Library::from_air(&fixture("shader_programs/mesh_groups")).unwrap();
    let stage = |name| StageSource::Function(FunctionDescriptor::new(lib.function(name).unwrap()));
    let mut desc = MeshPipelineDescriptor::new(stage("mg_mesh"));
    desc.object = Some(stage("mg_object"));
    desc.fragment = Some(stage("mg_fragment"));
    desc.color_attachments[0] = Some(ColorAttachmentDescriptor::new(PixelFormat::RGBA8Uint));
    desc.required_threads_per_object_threadgroup = Some([32, 1, 1]);
    desc.required_threads_per_mesh_threadgroup = Some([32, 1, 1]);
    let result = device
        .compile_mesh_pipeline(&desc, &Budget::standard())
        .unwrap();
    assert!(result.stages.len() >= 3);
    for stage in &result.stages {
        check_spirv(&stage.spirv);
    }
}

#[test]
fn translate_tessellation_stages() {
    use metal2vulkan::metal::VertexStepFunction;
    use metal2vulkan::pipeline::TessellationDescriptor;
    let device = radv_profile();
    let lib = Library::from_air(&fixture("reflection/tessellation")).unwrap();
    let f = FunctionDescriptor::new(lib.function("reflection_tessellation").unwrap());
    let mut desc = RenderPipelineDescriptor::new(StageSource::Function(f));
    desc.tessellation = Some(TessellationDescriptor::default());
    desc.rasterization_enabled = false;
    let mut inputs = VertexDescriptor::new();
    for (index, mode) in [
        (0, VertexStepFunction::PerPatchControlPoint),
        (3, VertexStepFunction::PerPatch),
    ] {
        let mut layout = VertexBufferLayoutDescriptor::new(Some(16));
        layout.step_function = mode;
        inputs.layouts.insert(index, layout);
        inputs.attributes.insert(
            index,
            VertexAttributeDescriptor::new(VertexFormat::Float4, 0, index),
        );
    }
    desc.vertex_descriptor = Some(inputs);
    let result = device
        .compile_render_pipeline(&desc, &Budget::standard())
        .unwrap();
    assert!(result.stages.len() >= 3);
    for stage in &result.stages {
        check_spirv(&stage.spirv);
    }
}

#[test]
fn render_finish_rejects_missing_state() {
    assert_eq!(unsafe { rn_m2v_render_code_bytes(ptr::null()) }, 0);
    assert_ne!(unsafe { rn_m2v_render_finish(ptr::null()) }, 0);
}
