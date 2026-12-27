use metal2vulkan_runtime::{
    ClearColor, ColorAttachmentDescriptor, CommandBufferStatus, Device, DeviceOptions,
    FunctionDescriptor, IndexClass, Instance, Library, LoadAction, MemoryClass, PixelFormat,
    PrimitiveType, Region, RenderPassDescriptor, RenderPipelineDescriptor, StageSource, StoreAction,
    TextureDescriptor, TextureType, TextureUsage,
};
use std::path::Path;

const LOADER: &str =
    "/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk/libvulkan.1.dylib";
const ICD: &str =
    "/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk/libvulkan_radeon.dylib";

fn stage(library: &Library, name: &str) -> StageSource {
    let mut descriptor = FunctionDescriptor::new(library.function(name).unwrap());
    descriptor.specialized = true;
    StageSource::Function(descriptor)
}

fn write_f32(buf: &metal2vulkan_runtime::Buffer, values: &[f32]) {
    let ptr = buf.contents().unwrap().as_ptr() as *mut f32;
    unsafe {
        for (i, v) in values.iter().enumerate() {
            ptr.add(i).write(*v);
        }
    }
}

fn main() {
    std::env::set_var("RN_VK_ICD", ICD);
    let instance =
        unsafe { Instance::with_drivers(Some(Path::new(LOADER)), &[], &[]) }.unwrap();
    let physical = instance.physical_devices().unwrap().into_iter().next().unwrap();
    physical.check().unwrap();
    let device = Device::new(&physical, DeviceOptions::default()).unwrap();
    device.grant_indices(IndexClass::Texture, 1, 8).unwrap();
    device.grant_indices(IndexClass::Sampler, 1, 8).unwrap();
    let bytes = std::fs::read(
        "/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib",
    )
    .unwrap();
    let library = Library::parse(&bytes).unwrap();
    let mut pipeline = RenderPipelineDescriptor::new(stage(&library, "ViewportToNDC"));
    pipeline.fragment = Some(stage(&library, "ColorFill"));
    pipeline.color_attachments[0] = Some(ColorAttachmentDescriptor::new(PixelFormat::BGRA8Unorm));
    let state = device
        .new_render_pipeline_state(&pipeline, |samplers| Ok((1..=samplers.len() as u32).collect()))
        .unwrap();

    let verts = device.take_block(MemoryClass::Shared, 256).unwrap();
    let vertex_array = device.new_buffer(verts.id, 0, 24, Some(0)).unwrap();
    let tex_coords = device.new_buffer(verts.id, 32, 24, Some(0)).unwrap();
    let mvp = device.new_buffer(verts.id, 64, 64, Some(0)).unwrap();
    let color = device.new_buffer(verts.id, 128, 16, Some(0)).unwrap();
    write_f32(&vertex_array, &[-1.0, -1.0, 3.0, -1.0, -1.0, 3.0]);
    write_f32(&tex_coords, &[0.0, 1.0, 2.0, 1.0, 0.0, -1.0]);
    write_f32(
        &mvp,
        &[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
    );
    write_f32(&color, &[0.25, 0.50, 0.75, 1.0]);

    let mut descriptor =
        TextureDescriptor::new(TextureType::Type2D, PixelFormat::BGRA8Unorm, 64, 64);
    descriptor.usage = TextureUsage::RENDER_TARGET | TextureUsage::SHADER_READ;
    let texture = device.new_texture(&descriptor, Some(1)).unwrap();
    let queue = device.new_command_queue(4).unwrap();
    let commands = queue.command_buffer().unwrap();
    let mut pass = RenderPassDescriptor::default();
    pass.color_attachments[0].texture = Some(texture.clone());
    pass.color_attachments[0].load_action = LoadAction::Clear;
    pass.color_attachments[0].store_action = StoreAction::Store;
    pass.color_attachments[0].clear_color = ClearColor::new(0.0, 0.0, 0.0, 1.0);
    let mut encoder = commands.render_command_encoder(&pass).unwrap();
    encoder.set_render_pipeline_state(&state).unwrap();
    encoder.set_vertex_buffer(Some(&vertex_array), 0, 0).unwrap();
    encoder.set_vertex_buffer(Some(&tex_coords), 0, 1).unwrap();
    encoder.set_vertex_buffer(Some(&mvp), 0, 2).unwrap();
    encoder.set_fragment_buffer(Some(&color), 0, 0).unwrap();
    encoder
        .draw_primitives(PrimitiveType::Triangle, 0, 3, 1, 0)
        .unwrap();
    encoder.end_encoding();
    commands.commit().unwrap();
    commands.wait_until_completed().unwrap();
    assert_eq!(commands.status(), CommandBufferStatus::Completed);
    let mut pixel = [0u8; 4];
    texture
        .get_bytes(
            &mut pixel,
            4,
            4,
            Region {
                origin: [32, 32, 0],
                size: [1, 1, 1],
            },
            0,
            0,
        )
        .unwrap();
    println!("colorfill pixel {:?}", pixel);
    if pixel[3] == 255 && (pixel[0] | pixel[1] | pixel[2]) != 0 {
        println!("colorfill draw passed");
    } else {
        eprintln!("colorfill stayed clear");
        std::process::exit(1);
    }
}
