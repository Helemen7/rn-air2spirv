use metal2vulkan_runtime::{
    ClearColor, ColorAttachmentDescriptor, CommandBufferStatus, ComputePipelineDescriptor,
    Device, DeviceOptions, DispatchType, FunctionDescriptor, IndexClass, Instance, Library,
    LoadAction, MemoryClass, PixelFormat, PrimitiveType, Region, RenderPassDescriptor,
    RenderPipelineDescriptor, StageSource, StoreAction, TextureDescriptor, TextureType,
    TextureUsage,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const LOADER: &str =
    "/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk/libvulkan.1.dylib";
const ICD: &str =
    "/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk/libvulkan_radeon.dylib";
const SIDE: u32 = 8;
const WORD: u32 = 0xA5A5_1234;

fn assemble(ll: &Path, bc: &Path) -> Result<(), String> {
    let status = Command::new("clang")
        .args(["-c", "-emit-llvm", "-Wno-override-module"])
        .arg(ll)
        .arg("-o")
        .arg(bc)
        .status()
        .map_err(|e| format!("clang: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("clang failed on {}", ll.display()))
    }
}

fn library(ll: &Path, dir: &Path) -> Result<Library, String> {
    let bc = dir.join(ll.file_stem().unwrap()).with_extension("bc");
    assemble(ll, &bc)?;
    let bytes = std::fs::read(&bc).map_err(|e| format!("read {}: {e}", bc.display()))?;
    Library::from_air(&bytes).map_err(|e| format!("{}: {e}", ll.display()))
}

fn stage(library: &Library, name: &str) -> Result<StageSource, String> {
    library
        .function(name)
        .map(FunctionDescriptor::new)
        .map(StageSource::Function)
        .map_err(|e| format!("{name}: {e}"))
}

fn wait(cb: &metal2vulkan_runtime::CommandBuffer, what: &str) -> Result<(), String> {
    cb.commit().map_err(|e| format!("{what} commit: {e}"))?;
    cb.wait_until_completed()
        .map_err(|e| format!("{what} wait: {e}"))?;
    match cb.status() {
        CommandBufferStatus::Completed => Ok(()),
        other => Err(format!("{what} status {other:?} error {:?}", cb.error())),
    }
}

fn main() {
    if let Err(msg) = run() {
        eprintln!("{msg}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = std::env::temp_dir().join(format!("rn-m2v-offscreen-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|e| format!("scratch: {e}"))?;
    let result = run_in(&root, &scratch);
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

fn run_in(root: &Path, scratch: &Path) -> Result<(), String> {
    std::env::set_var("RN_VK_ICD", ICD);
    let instance = unsafe { Instance::with_drivers(Some(Path::new(LOADER)), &[], &[]) }
        .map_err(|e| format!("instance: {e}"))?;
    let devices = instance
        .physical_devices()
        .map_err(|e| format!("physical devices: {e}"))?;
    let physical = devices
        .first()
        .ok_or_else(|| "no Vulkan device".to_string())?;
    physical
        .check()
        .map_err(|e| format!("below floor: {e}"))?;
    let cache = scratch.join("cache");
    std::fs::create_dir_all(&cache).map_err(|e| format!("cache: {e}"))?;
    let mut options = DeviceOptions::default();
    options.pipeline_cache_dir = Some(cache);
    let device = Device::new(physical, options).map_err(|e| format!("Device::new: {e}"))?;
    println!("device: opened");

    let copy = library(&root.join("shaders/copy_word.ll"), scratch)?;
    let mut compute = ComputePipelineDescriptor::new(stage(&copy, "copy_word")?);
    let compute_state = device
        .new_compute_pipeline_state(&compute, |_| Ok(Vec::new()))
        .map_err(|e| format!("compute state: {e}"))?;
    let _ = &mut compute;

    let block = device
        .take_block(MemoryClass::Shared, 256)
        .map_err(|e| format!("block: {e}"))?;
    let input = device
        .new_buffer(block.id, 0, 4, Some(0))
        .map_err(|e| format!("input: {e}"))?;
    let output = device
        .new_buffer(block.id, 64, 4, Some(0))
        .map_err(|e| format!("output: {e}"))?;
    unsafe {
        input
            .contents()
            .ok_or("input has no host mapping")?
            .as_ptr()
            .cast::<u32>()
            .write(WORD);
    }

    let queue = device
        .new_command_queue(8)
        .map_err(|e| format!("queue: {e}"))?;
    let cb = queue
        .command_buffer()
        .map_err(|e| format!("compute command buffer: {e}"))?;
    let mut encoder = cb
        .compute_command_encoder(DispatchType::Serial)
        .map_err(|e| format!("compute encoder: {e}"))?;
    encoder
        .set_compute_pipeline_state(&compute_state)
        .map_err(|e| format!("set compute: {e}"))?;
    encoder
        .set_buffer(Some(&input), 0, 0)
        .map_err(|e| format!("set input: {e}"))?;
    encoder
        .set_buffer(Some(&output), 0, 1)
        .map_err(|e| format!("set output: {e}"))?;
    encoder
        .dispatch_threadgroups([1, 1, 1], [1, 1, 1])
        .map_err(|e| format!("dispatch: {e}"))?;
    encoder.end_encoding();
    wait(&cb, "compute")?;
    let got = unsafe {
        output
            .contents()
            .ok_or("output has no host mapping")?
            .as_ptr()
            .cast::<u32>()
            .read()
    };
    if got != WORD {
        return Err(format!("compute readback {got:#x}, expected {WORD:#x}"));
    }
    println!("compute: copy_word {got:#x}");

    let draw = library(&root.join("shaders/fullscreen.ll"), scratch)?;
    let mut render = RenderPipelineDescriptor::new(stage(&draw, "fullscreen_vertex")?);
    render.fragment = Some(stage(&draw, "constant_color")?);
    render.color_attachments[0] = Some(ColorAttachmentDescriptor::new(PixelFormat::RGBA8Unorm));
    let render_state = device
        .new_render_pipeline_state(&render, |_| Ok(Vec::new()))
        .map_err(|e| format!("render state: {e}"))?;

    let mut descriptor = TextureDescriptor::new(
        TextureType::Type2D,
        PixelFormat::RGBA8Unorm,
        SIDE,
        SIDE,
    );
    descriptor.usage = TextureUsage::RENDER_TARGET | TextureUsage::SHADER_READ;
    let _textures = device
        .grant_indices(IndexClass::Texture, 1, 1)
        .map_err(|e| format!("texture index: {e}"))?;
    let target = device
        .new_texture(&descriptor, Some(1))
        .map_err(|e| format!("texture: {e}"))?;
    let mut pass = RenderPassDescriptor::default();
    pass.color_attachments[0].texture = Some(target.clone());
    pass.color_attachments[0].load_action = LoadAction::Clear;
    pass.color_attachments[0].store_action = StoreAction::Store;
    pass.color_attachments[0].clear_color = ClearColor::new(0.0, 0.0, 0.0, 1.0);

    let cb = queue
        .command_buffer()
        .map_err(|e| format!("render command buffer: {e}"))?;
    let mut encoder = cb
        .render_command_encoder(&pass)
        .map_err(|e| format!("render encoder: {e}"))?;
    encoder
        .set_render_pipeline_state(&render_state)
        .map_err(|e| format!("set render: {e}"))?;
    encoder
        .draw_primitives(PrimitiveType::Triangle, 0, 3, 1, 0)
        .map_err(|e| format!("draw: {e}"))?;
    encoder.end_encoding();
    wait(&cb, "render")?;

    let mut bytes = vec![0u8; (SIDE * SIDE * 4) as usize];
    target
        .get_bytes(
            &mut bytes,
            u64::from(SIDE * 4),
            u64::from(SIDE * SIDE * 4),
            Region {
                origin: [0, 0, 0],
                size: [SIDE, SIDE, 1],
            },
            0,
            0,
        )
        .map_err(|e| format!("get_bytes: {e}"))?;
    let at = ((SIDE / 2 * SIDE + SIDE / 2) * 4) as usize;
    let pixel = &bytes[at..at + 4];
    let expect = [64u8, 128, 191, 255];
    for (i, (got, want)) in pixel.iter().zip(expect).enumerate() {
        if got.abs_diff(want) > 1 {
            return Err(format!(
                "render pixel {pixel:?}, expected near {expect:?} (channel {i})"
            ));
        }
    }
    println!("render: center pixel {pixel:?}");

    if !device.wait_idle(Duration::from_secs(5)).unwrap_or(false) {
        return Err("device did not go idle".into());
    }
    println!("offscreen: compute and render passed");
    Ok(())
}
