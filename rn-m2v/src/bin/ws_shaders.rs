//! Side-process probe: load the metallibs WindowServer opened on this boot and
//! compile the vertex/fragment pairs it asked for. No WindowServer load.

use metal2vulkan::metal::{DataType, VertexFormat};
use metal2vulkan::pipeline::{VertexAttributeDescriptor, VertexBufferLayoutDescriptor};
use metal2vulkan::Budget;
use metal2vulkan_runtime::{
    ColorAttachmentDescriptor, Device, DeviceOptions, FunctionDescriptor, IndexClass, Instance,
    Library, PixelFormat, RenderPipelineDescriptor, StageSource, VertexDescriptor,
};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

const LOADER: &str =
    "/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk/libvulkan.1.dylib";
const ICD: &str =
    "/Library/GPUBundles/RedNaviMTLDriver.bundle/Contents/Resources/vk/libvulkan_radeon.dylib";
const LOG: &str = "/private/var/tmp/rednavi-metal-0.log";

const LIBS: &[&str] = &[
    "/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib",
    "/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib",
    "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/SkyLightShaders.air64.metallib",
    "/System/Library/Frameworks/MetalPerformanceShaders.framework/Versions/A/Frameworks/MPSImage.framework/Resources/default.metallib",
];

fn stage(library: &Library, name: &str) -> Result<StageSource, String> {
    let function = library
        .function(name)
        .map_err(|e| format!("{name}: {e}"))?;
    let mut descriptor = FunctionDescriptor::new(function);
    descriptor.specialized = true;
    Ok(StageSource::Function(descriptor))
}

fn find<'a>(libs: &'a [Library], name: &str) -> Option<&'a Library> {
    libs.iter().find(|lib| lib.function(name).is_ok())
}

fn vertex_format(ty: DataType) -> Option<(VertexFormat, u32)> {
    Some(match ty {
        DataType::Float => (VertexFormat::Float, 4),
        DataType::Float2 => (VertexFormat::Float2, 8),
        DataType::Float3 => (VertexFormat::Float3, 12),
        DataType::Float4 => (VertexFormat::Float4, 16),
        DataType::Half => (VertexFormat::Half, 2),
        DataType::Half2 => (VertexFormat::Half2, 4),
        DataType::Half3 => (VertexFormat::Half3, 6),
        DataType::Half4 => (VertexFormat::Half4, 8),
        DataType::Int => (VertexFormat::Int, 4),
        DataType::Int2 => (VertexFormat::Int2, 8),
        DataType::Int3 => (VertexFormat::Int3, 12),
        DataType::Int4 => (VertexFormat::Int4, 16),
        DataType::UInt => (VertexFormat::UInt, 4),
        DataType::UInt2 => (VertexFormat::UInt2, 8),
        DataType::UInt3 => (VertexFormat::UInt3, 12),
        DataType::UInt4 => (VertexFormat::UInt4, 16),
        DataType::Short => (VertexFormat::Short, 2),
        DataType::Short2 => (VertexFormat::Short2, 4),
        DataType::Short3 => (VertexFormat::Short3, 6),
        DataType::Short4 => (VertexFormat::Short4, 8),
        DataType::UShort => (VertexFormat::UShort, 2),
        DataType::UShort2 => (VertexFormat::UShort2, 4),
        DataType::UShort3 => (VertexFormat::UShort3, 6),
        DataType::UShort4 => (VertexFormat::UShort4, 8),
        DataType::Char => (VertexFormat::Char, 1),
        DataType::Char2 => (VertexFormat::Char2, 2),
        DataType::Char3 => (VertexFormat::Char3, 3),
        DataType::Char4 => (VertexFormat::Char4, 4),
        DataType::UChar => (VertexFormat::UChar, 1),
        DataType::UChar2 => (VertexFormat::UChar2, 2),
        DataType::UChar3 => (VertexFormat::UChar3, 3),
        DataType::UChar4 => (VertexFormat::UChar4, 4),
        _ => return None,
    })
}

fn inferred_vertex(library: &Library, name: &str) -> Result<Option<VertexDescriptor>, String> {
    let function = library
        .function(name)
        .map_err(|e| format!("{name}: {e}"))?;
    let properties = function
        .properties(&Budget::standard())
        .map_err(|e| format!("{name} properties: {e}"))?;
    let Some(attributes) = properties.vertex_attributes() else {
        return Ok(None);
    };
    if attributes.is_empty() {
        return Ok(None);
    }
    let mut descriptor = VertexDescriptor::new();
    let mut offset = 0u32;
    for attribute in attributes {
        let (format, size) = vertex_format(attribute.attribute_type()).ok_or_else(|| {
            format!(
                "{name} attribute {} type {:?}",
                attribute.attribute_index(),
                attribute.attribute_type()
            )
        })?;
        descriptor.attributes.insert(
            attribute.attribute_index(),
            VertexAttributeDescriptor::new(format, offset, 0),
        );
        offset = offset.saturating_add(size);
    }
    descriptor
        .layouts
        .insert(0, VertexBufferLayoutDescriptor::new(Some(offset.max(1))));
    Ok(Some(descriptor))
}

fn pairs_from_log() -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(LOG) else {
        return Vec::new();
    };
    let mut pairs = BTreeSet::new();
    for line in text.lines() {
        let Some(rest) = line.split("render pipeline asked: vertex ").nth(1) else {
            continue;
        };
        let Some((vertex, fragment)) = rest.split_once(", fragment ") else {
            continue;
        };
        pairs.insert((vertex.to_string(), fragment.to_string()));
    }
    pairs.into_iter().collect()
}

fn main() {
    if let Err(msg) = run() {
        eprintln!("{msg}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    std::env::set_var("RN_VK_ICD", ICD);
    let instance = unsafe { Instance::with_drivers(Some(Path::new(LOADER)), &[], &[]) }
        .map_err(|e| format!("instance: {e}"))?;
    let devices = instance
        .physical_devices()
        .map_err(|e| format!("physical devices: {e}"))?;
    let physical = devices
        .first()
        .ok_or_else(|| "no Vulkan device".to_string())?;
    physical.check().map_err(|e| format!("below floor: {e}"))?;
    let cache = std::env::temp_dir().join("rn-m2v-ws-shaders-cache");
    std::fs::create_dir_all(&cache).map_err(|e| format!("cache: {e}"))?;
    let mut options = DeviceOptions::default();
    options.pipeline_cache_dir = Some(cache);
    let device = Device::new(physical, options).map_err(|e| format!("Device::new: {e}"))?;
    device
        .grant_indices(IndexClass::Texture, 1, 4096)
        .map_err(|e| format!("texture indices: {e}"))?;
    device
        .grant_indices(IndexClass::Sampler, 1, 256)
        .map_err(|e| format!("sampler indices: {e}"))?;
    println!("device: opened");

    let mut libraries = Vec::new();
    for path in LIBS {
        let started = Instant::now();
        let bytes = std::fs::read(path).map_err(|e| format!("read {path}: {e}"))?;
        let library = Library::parse(&bytes).map_err(|e| format!("{path}: {e}"))?;
        println!(
            "library: {path} bytes {} functions {} in {:.2}s",
            bytes.len(),
            library.functions().count(),
            started.elapsed().as_secs_f64()
        );
        libraries.push(library);
    }

    let pairs = pairs_from_log();
    if pairs.is_empty() {
        return Err("no WindowServer pipeline pairs in the log".into());
    }
    println!("pairs: {}", pairs.len());

    let mut failed = 0usize;
    for (vertex, fragment) in &pairs {
        let Some(vlib) = find(&libraries, vertex) else {
            println!("FAIL {vertex} + {fragment}: vertex missing");
            failed += 1;
            continue;
        };
        let Some(flib) = find(&libraries, fragment) else {
            println!("FAIL {vertex} + {fragment}: fragment missing");
            failed += 1;
            continue;
        };
        let started = Instant::now();
        let result = (|| {
            let mut descriptor = RenderPipelineDescriptor::new(stage(vlib, vertex)?);
            descriptor.fragment = Some(stage(flib, fragment)?);
            descriptor.vertex_descriptor = inferred_vertex(vlib, vertex)?;
            descriptor.color_attachments[0] =
                Some(ColorAttachmentDescriptor::new(PixelFormat::BGRA8Unorm));
            device
                .new_render_pipeline_state(&descriptor, |samplers| {
                    Ok((1..=samplers.len() as u32).collect())
                })
                .map_err(|e| format!("{e}"))
        })();
        match result {
            Ok(_) => println!(
                "OK {vertex} + {fragment} in {:.2}s",
                started.elapsed().as_secs_f64()
            ),
            Err(e) => {
                println!("FAIL {vertex} + {fragment}: {e}");
                failed += 1;
            }
        }
    }
    if failed == 0 {
        println!("ws shaders: {} pairs compiled", pairs.len());
        Ok(())
    } else {
        Err(format!(
            "ws shaders: {failed} of {} pairs failed",
            pairs.len()
        ))
    }
}
