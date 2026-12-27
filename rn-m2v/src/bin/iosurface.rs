use metal2vulkan_runtime::{
    ClearColor, ColorAttachmentDescriptor, CommandBufferStatus, Device, DeviceOptions,
    FunctionDescriptor, IndexClass, Instance, Library, LoadAction, PixelFormat, PrimitiveType,
    Region, RenderPassDescriptor, RenderPipelineDescriptor, StageSource, StoreAction,
    TextureDescriptor, TextureType, TextureUsage,
};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const LOADER: &str =
    "/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk/libvulkan.1.dylib";
const ICD: &str =
    "/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk/libvulkan_radeon.dylib";
const SIDE: i32 = 8;
const SEED_BYTE: u8 = 0x11;

#[link(name = "rn_iosurface", kind = "static")]
#[link(name = "IOSurface", kind = "framework")]
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn rn_surface_create(
        width: i32,
        height: i32,
        bytes_per_row: i32,
        alloc_size: i32,
    ) -> *mut c_void;
    fn rn_surface_destroy(held: *mut c_void);
    fn rn_surface_base(held: *mut c_void) -> *mut c_void;
    fn rn_surface_alloc_size(held: *mut c_void) -> u64;
    fn rn_surface_bytes_per_row(held: *mut c_void) -> u64;
    fn rn_surface_seed(held: *mut c_void) -> u32;
    fn rn_surface_lock(held: *mut c_void, write: i32, seed: *mut u32) -> i32;
    fn rn_surface_unlock(held: *mut c_void, write: i32, seed: *mut u32) -> i32;
}

struct Surface(*mut c_void);

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe { rn_surface_destroy(self.0) }
    }
}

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

fn fill(surface: &Surface, value: u8) -> Result<(), String> {
    let mut seed = 0;
    if unsafe { rn_surface_lock(surface.0, 1, &mut seed) } != 0 {
        return Err("IOSurfaceLock write failed".into());
    }
    let base = unsafe { rn_surface_base(surface.0) } as *mut u8;
    let len = unsafe { rn_surface_alloc_size(surface.0) } as usize;
    unsafe { std::ptr::write_bytes(base, value, len) };
    if unsafe { rn_surface_unlock(surface.0, 1, &mut seed) } != 0 {
        return Err("IOSurfaceUnlock write failed".into());
    }
    Ok(())
}

fn center_pixel(surface: &Surface, row_bytes: u64) -> Result<[u8; 4], String> {
    let mut seed = 0;
    if unsafe { rn_surface_lock(surface.0, 0, &mut seed) } != 0 {
        return Err("IOSurfaceLock read failed".into());
    }
    let base = unsafe { rn_surface_base(surface.0) } as *const u8;
    let at = ((SIDE as u64 / 2) * row_bytes + (SIDE as u64 / 2) * 4) as usize;
    let mut pixel = [0u8; 4];
    unsafe { std::ptr::copy_nonoverlapping(base.add(at), pixel.as_mut_ptr(), 4) };
    if unsafe { rn_surface_unlock(surface.0, 0, &mut seed) } != 0 {
        return Err("IOSurfaceUnlock read failed".into());
    }
    Ok(pixel)
}

fn main() {
    if let Err(msg) = run() {
        eprintln!("{msg}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = std::env::temp_dir().join(format!("rn-m2v-iosurface-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|e| format!("scratch: {e}"))?;
    let result = run_in(&root, &scratch);
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

fn run_in(root: &Path, scratch: &Path) -> Result<(), String> {
    let row_bytes = (SIDE * 4) as u64;
    let alloc = 65536;
    let held = unsafe { rn_surface_create(SIDE, SIDE, row_bytes as i32, alloc) };
    if held.is_null() {
        return Err("IOSurfaceCreate failed".into());
    }
    let surface = Surface(held);
    fill(&surface, SEED_BYTE)?;
    let seed_after_cpu = unsafe { rn_surface_seed(surface.0) };
    let base = unsafe { rn_surface_base(surface.0) };
    let len = unsafe { rn_surface_alloc_size(surface.0) };
    let pitch = unsafe { rn_surface_bytes_per_row(surface.0) };
    println!(
        "iosurface: base {base:?} alloc {len} pitch {pitch} seed {seed_after_cpu}"
    );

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
    println!(
        "device: opened, unified_memory={}",
        device.has_unified_memory()
    );

    let released = Arc::new(AtomicBool::new(false));
    let released_flag = Arc::clone(&released);
    let pointer = NonNull::new(base.cast::<u8>()).ok_or("IOSurface base is null")?;
    let (block, memory_type) = unsafe {
        device.import_host_memory(
            pointer,
            len,
            Some(Box::new(move || {
                released_flag.store(true, Ordering::SeqCst);
            })),
        )
    }
    .map_err(|e| format!("import_host_memory: {e}"))?;
    println!("import: memory type {memory_type}");

    let buffer = device
        .new_buffer(block.id, 0, len, None)
        .map_err(|e| format!("buffer: {e}"))?;
    let align = device
        .minimum_linear_texture_alignment(PixelFormat::RGBA8Unorm)
        .map_err(|e| format!("linear alignment: {e}"))?;
    println!("texture: linear alignment {align}, surface pitch {pitch}");

    let _textures = device
        .grant_indices(IndexClass::Texture, 1, 1)
        .map_err(|e| format!("texture index: {e}"))?;
    let mut descriptor = TextureDescriptor::new(
        TextureType::Type2D,
        PixelFormat::RGBA8Unorm,
        SIDE as u32,
        SIDE as u32,
    );
    descriptor.usage = TextureUsage::RENDER_TARGET | TextureUsage::SHADER_READ;
    let target = buffer
        .new_texture(&descriptor, Some(1), 0, pitch)
        .map_err(|e| format!("texture over IOSurface: {e}"))?;
    match buffer
        .texture_copy_cause(&descriptor, 0, pitch)
        .map_err(|e| format!("texture copy cause: {e}"))?
    {
        Some(cause) => println!("texture: counted copy ({cause:?})"),
        None => println!("texture: in place"),
    }

    let mut seeded = vec![0u8; (SIDE as u32 * SIDE as u32 * 4) as usize];
    target
        .get_bytes(
            &mut seeded,
            u64::from(SIDE as u32 * 4),
            u64::from(SIDE as u32 * SIDE as u32 * 4),
            Region {
                origin: [0, 0, 0],
                size: [SIDE as u32, SIDE as u32, 1],
            },
            0,
            0,
        )
        .map_err(|e| format!("seed get_bytes: {e}"))?;
    if seeded.iter().any(|&b| b != SEED_BYTE) {
        return Err(format!(
            "GPU seed read did not see CPU fill, first bytes {:?}",
            &seeded[..8]
        ));
    }
    println!("seed: GPU read CPU fill {SEED_BYTE:#x}");

    let draw = library(&root.join("shaders/fullscreen.ll"), scratch)?;
    let mut render = RenderPipelineDescriptor::new(stage(&draw, "fullscreen_vertex")?);
    render.fragment = Some(stage(&draw, "constant_color")?);
    render.color_attachments[0] = Some(ColorAttachmentDescriptor::new(PixelFormat::RGBA8Unorm));
    let render_state = device
        .new_render_pipeline_state(&render, |_| Ok(Vec::new()))
        .map_err(|e| format!("render state: {e}"))?;

    let queue = device
        .new_command_queue(8)
        .map_err(|e| format!("queue: {e}"))?;
    let mut pass = RenderPassDescriptor::default();
    pass.color_attachments[0].texture = Some(target.clone());
    pass.color_attachments[0].load_action = LoadAction::Clear;
    pass.color_attachments[0].store_action = StoreAction::Store;
    pass.color_attachments[0].clear_color = ClearColor::new(0.0, 0.0, 0.0, 1.0);
    let cb = queue
        .command_buffer()
        .map_err(|e| format!("command buffer: {e}"))?;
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
    if !device.wait_idle(Duration::from_secs(5)).unwrap_or(false) {
        return Err("device did not go idle".into());
    }

    let pixel = center_pixel(&surface, pitch)?;
    let expect = [64u8, 128, 191, 255];
    for (i, (got, want)) in pixel.iter().zip(expect).enumerate() {
        if got.abs_diff(want) > 1 {
            return Err(format!(
                "CPU IOSurface pixel {pixel:?}, expected near {expect:?} (channel {i})"
            ));
        }
    }
    println!("write: CPU IOSurface center {pixel:?}");

    let mut published = 0;
    if unsafe { rn_surface_lock(surface.0, 1, &mut published) } != 0 {
        return Err("seed publish lock failed".into());
    }
    if unsafe { rn_surface_unlock(surface.0, 1, &mut published) } != 0 {
        return Err("seed publish unlock failed".into());
    }
    let seed_after_gpu = unsafe { rn_surface_seed(surface.0) };
    if seed_after_gpu == seed_after_cpu {
        return Err(format!(
            "IOSurface seed stayed {seed_after_cpu} after GPU write publication"
        ));
    }
    println!("seed: {seed_after_cpu} -> {seed_after_gpu}");

    drop(pass);
    drop(target);
    drop(buffer);
    drop(block);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !released.load(Ordering::SeqCst) {
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if !released.load(Ordering::SeqCst) {
        drop(queue);
        drop(device);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !released.load(Ordering::SeqCst) {
            if std::time::Instant::now() >= deadline {
                return Err("import release did not run after device drop".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("reclaim: import released at device drop");
    } else {
        println!("reclaim: import released");
    }
    let after = center_pixel(&surface, pitch)?;
    if after != pixel {
        return Err(format!(
            "IOSurface pixel changed after reclaim: {after:?} vs {pixel:?}"
        ));
    }
    println!("iosurface: import, seed, write and reclaim passed");
    Ok(())
}
