// SPDX-License-Identifier: LGPL-3.0-or-later
//! Textures: their making (of the device, over a buffer, as a view), and the CPU's access to their texels.

use std::ffi::c_void;
use std::ptr::null_mut;

use metal2vulkan::metal::{PixelFormat, TextureSwizzle, TextureSwizzleChannels, TextureType, TextureUsage};
use metal2vulkan_runtime as rt;

use crate::{call, done, give, heap, take, Buffer, Device, Index, Indices};

/// A texture of the runtime with the index this library gave it. The render calls take `texture`.
pub struct Texture {
    // The texture goes before what it lies in, and its index is free last.
    pub(crate) texture: rt::Texture,
    _heap: Option<heap::Lease>,
    _index: Option<Index>,
    pool: std::sync::Arc<Indices>,
    device: rt::Device,
}

#[repr(C)]
pub struct Descriptor {
    texture_type: u32,
    pixel_format: u32,
    width: u32,
    height: u32,
    depth: u32,
    mipmap_level_count: u32,
    sample_count: u32,
    array_length: u32,
    usage: u32,
    storage: u32,
    swizzle: [u8; 4],
}

fn swizzle(c: [u8; 4]) -> Result<TextureSwizzleChannels, String> {
    let one = |v: u8| TextureSwizzle::try_from(u32::from(v)).map_err(|e| e.to_string());
    Ok(TextureSwizzleChannels::new(one(c[0])?, one(c[1])?, one(c[2])?, one(c[3])?))
}

fn format(v: u32) -> Result<PixelFormat, String> {
    PixelFormat::try_from(v).map_err(|e| e.to_string())
}

fn kind(v: u32) -> Result<TextureType, String> {
    TextureType::try_from(v).map_err(|e| e.to_string())
}

impl Descriptor {
    pub(crate) fn to_rt(&self) -> Result<rt::TextureDescriptor, String> {
        let mut d = rt::TextureDescriptor::new(kind(self.texture_type)?, format(self.pixel_format)?, self.width, self.height);
        d.depth = self.depth;
        d.mipmap_level_count = self.mipmap_level_count;
        d.sample_count = self.sample_count;
        d.array_length = self.array_length;
        d.usage = TextureUsage::try_from(self.usage).map_err(|e| e.to_string())?;
        d.storage_mode = match self.storage {
            0 => rt::StorageMode::Shared,
            1 => rt::StorageMode::Managed,
            2 => rt::StorageMode::Private,
            3 => rt::StorageMode::Memoryless,
            s => return Err(format!("unknown MTLStorageMode {s}")),
        };
        d.swizzle = swizzle(self.swizzle)?;
        Ok(d)
    }
}

/// Makes a texture with an index of the pool where shaders reach it, and without one where the runtime says they do not.
pub(crate) fn made(
    device: &rt::Device,
    pool: &std::sync::Arc<Indices>,
    lease: Option<heap::Lease>,
    make: impl Fn(Option<u32>) -> Result<rt::Texture, rt::Error>,
) -> Result<*mut Texture, String> {
    let mut index = Some(pool.take()?);
    let texture = match make(index.as_ref().map(|i| i.0)) {
        Err(rt::Error::Refused(rt::Refusal::TextureIndex { .. })) => {
            index = None;
            make(None)
        }
        other => other,
    }
    .map_err(|e| e.to_string())?;
    Ok(give(Texture { texture, _heap: lease, _index: index, pool: pool.clone(), device: device.clone() }))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_new(d: *mut Device, descriptor: *const Descriptor) -> *mut Texture {
    call(null_mut(), || {
        let (d, descriptor) = (&*d, (*descriptor).to_rt()?);
        if descriptor.texture_type == TextureType::TextureBuffer {
            return own_buffer(d, &descriptor);
        }
        made(&d.device, &d.textures, None, |index| d.device.new_texture(&descriptor, index))
    })
}

/// A texture buffer of the device: the runtime makes one only over a buffer (or in a heap), so it gets one of its own, which it keeps.
fn own_buffer(d: &Device, descriptor: &rt::TextureDescriptor) -> Result<*mut Texture, String> {
    let e = |e: rt::Error| e.to_string();
    let format = u64::from(descriptor.pixel_format.as_raw());
    let row = d.device.texture_level_info(&rt::TextureLevelQuery::plane_2d(format, u64::from(descriptor.width), 1)).bytes_per_row;
    let align = d.device.minimum_texture_buffer_alignment(descriptor.pixel_format).map_err(e)?.max(1);
    let row = row.max(1).checked_next_multiple_of(align).ok_or("a texture buffer past the address space")?;
    let private = descriptor.storage_mode == rt::StorageMode::Private;
    let block = d.device.take_block(if private { rt::MemoryClass::Private } else { rt::MemoryClass::Shared }, row).map_err(e)?;
    if let Some(bytes) = block.contents.filter(|_| !private) {
        // SAFETY: the block was taken with `row` bytes.
        unsafe { std::ptr::write_bytes(bytes.as_ptr(), 0, row as usize) }
    }
    let buffer = d.device.new_buffer(block.id, 0, row, private.then_some(0)).map_err(e)?;
    let mut over = descriptor.clone();
    if over.storage_mode == rt::StorageMode::Managed {
        over.storage_mode = rt::StorageMode::Shared;
    }
    made(&d.device, &d.textures, None, |index| buffer.new_texture(&over, index, 0, row))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_new_buffer(d: *mut Device, b: *const Buffer, descriptor: *const Descriptor, offset: u64, bytes_per_row: u64) -> *mut Texture {
    call(null_mut(), || {
        let (d, b, descriptor) = (&*d, &*b, (*descriptor).to_rt()?);
        made(&d.device, &d.textures, None, |index| b.buffer.new_texture(&descriptor, index, offset, bytes_per_row))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_new_buffer_in_place(d: *mut Device, b: *const Buffer, descriptor: *const Descriptor, offset: u64, bytes_per_row: u64) -> *mut Texture {
    call(null_mut(), || {
        let (d, b, descriptor) = (&*d, &*b, (*descriptor).to_rt()?);
        made(&d.device, &d.textures, None, |index| b.buffer.new_texture_in_place(&descriptor, index, offset, bytes_per_row))
    })
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn rn_rt_texture_new_view(
    t: *const Texture,
    pixel_format: u32,
    texture_type: u32,
    level: u32,
    levels: u32,
    slice: u32,
    slices: u32,
    channels: *const [u8; 4],
) -> *mut Texture {
    call(null_mut(), || {
        let t = &*t;
        let (f, k) = (format(pixel_format)?, kind(texture_type)?);
        let (levels, slices) = (level..level.saturating_add(levels), slice..slice.saturating_add(slices));
        let channels = channels.as_ref().map(|c| swizzle(*c)).transpose()?;
        made(&t.device, &t.pool, None, |index| match channels {
            None => t.texture.new_texture_view(f, k, levels.clone(), slices.clone(), index),
            Some(c) => t.texture.new_texture_view_with_swizzle(f, k, levels.clone(), slices.clone(), c, index),
        })
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_free(t: *mut Texture) {
    take(t)
}

impl Texture {
    pub(crate) fn heap_lease(&self) -> Option<&heap::Lease> {
        self._heap.as_ref()
    }
}

/// What the runtime holds of the texture.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_descriptor(t: *const Texture, out: *mut Descriptor) {
    let d = (*t).texture.descriptor();
    let c = d.swizzle;
    *out = Descriptor {
        texture_type: d.texture_type.as_raw(),
        pixel_format: d.pixel_format.as_raw(),
        width: d.width,
        height: d.height,
        depth: d.depth,
        mipmap_level_count: d.mipmap_level_count,
        sample_count: d.sample_count,
        array_length: d.array_length,
        usage: d.usage.as_raw(),
        storage: match d.storage_mode {
            rt::StorageMode::Shared => 0,
            rt::StorageMode::Managed => 1,
            rt::StorageMode::Private => 2,
            rt::StorageMode::Memoryless => 3,
        },
        swizzle: [c.red, c.green, c.blue, c.alpha].map(|v| v.as_raw() as u8),
    };
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_gpu_resource_id(t: *const Texture) -> u64 {
    (*t).texture.gpu_resource_id().to_bits()
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_size_and_align(d: *mut Device, descriptor: *const Descriptor, size: *mut u64, align: *mut u64) -> i32 {
    call(0, || {
        let a = (*d).device.heap_texture_size_and_align(&(*descriptor).to_rt()?).map_err(|e| e.to_string())?;
        (*size, *align) = (a.size, a.align);
        Ok(1)
    })
}

/// The bytes a region takes at the caller's pitches: from its first texel to the end of its last row.
unsafe fn region_bytes(t: &Texture, size: [u32; 3], bytes_per_row: u64, bytes_per_image: u64) -> Result<usize, String> {
    if size.contains(&0) {
        return Ok(0);
    }
    let format = u64::from(t.texture.descriptor().pixel_format.as_raw());
    let query = rt::TextureLevelQuery::plane_2d(format, u64::from(size[0]), u64::from(size[1]));
    let level = t.device.texture_level_info(&query);
    (u64::from(size[2]) - 1)
        .checked_mul(bytes_per_image)
        .and_then(|n| n.checked_add((level.blocks_down.max(1) - 1).checked_mul(bytes_per_row)?))
        .and_then(|n| n.checked_add(level.bytes_per_row))
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n <= isize::MAX as usize)
        .ok_or_else(|| "a region past the address space".into())
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_replace_region(
    t: *mut Texture,
    origin: *const [u32; 3],
    size: *const [u32; 3],
    level: u32,
    slice: u32,
    bytes: *const c_void,
    bytes_per_row: u64,
    bytes_per_image: u64,
) -> i32 {
    call(0, || {
        let (t, region) = (&*t, rt::Region { origin: *origin, size: *size });
        let length = region_bytes(t, region.size, bytes_per_row, bytes_per_image)?;
        if bytes.is_null() && length != 0 {
            return Err("no bytes".into());
        }
        let bytes = rt::HostBytes::from_raw(bytes.cast(), length);
        t.texture.replace_region(region, level, slice, bytes, bytes_per_row, bytes_per_image).map(|()| 1).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_get_bytes(
    t: *const Texture,
    bytes: *mut c_void,
    bytes_per_row: u64,
    bytes_per_image: u64,
    origin: *const [u32; 3],
    size: *const [u32; 3],
    level: u32,
    slice: u32,
) -> i32 {
    call(0, || {
        let (t, region) = (&*t, rt::Region { origin: *origin, size: *size });
        let length = region_bytes(t, region.size, bytes_per_row, bytes_per_image)?;
        if bytes.is_null() && length != 0 {
            return Err("no bytes".into());
        }
        let out: &mut [u8] = if length == 0 { &mut [] } else { std::slice::from_raw_parts_mut(bytes.cast(), length) };
        t.texture.get_bytes(out, bytes_per_row, bytes_per_image, region, level, slice).map(|()| 1).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_did_modify(t: *mut Texture) -> i32 {
    done((*t).texture.did_modify_data())
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_linear_texture_alignment(d: *mut Device, pixel_format: u32) -> u64 {
    call(0, || (*d).device.minimum_linear_texture_alignment(format(pixel_format)?).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_buffer_alignment(d: *mut Device, pixel_format: u32) -> u64 {
    call(0, || (*d).device.minimum_texture_buffer_alignment(format(pixel_format)?).map_err(|e| e.to_string()))
}
