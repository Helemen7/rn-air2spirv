// SPDX-License-Identifier: LGPL-3.0-or-later
//! The blit encoder's calls on textures, and its fences.

use metal2vulkan_runtime as rt;

use crate::encode::said;
use crate::{call, texture::Texture, Buffer};

/// A place in a texture: slice, level and origin.
#[repr(C)]
pub struct Place {
    slice: u32,
    level: u32,
    origin: [u32; 3],
}

impl Place {
    fn to_rt(&self) -> rt::TexturePlace {
        rt::TexturePlace { slice: self.slice, level: self.level, origin: self.origin }
    }
}

#[repr(C)]
pub struct Layout {
    offset: u64,
    bytes_per_row: u64,
    bytes_per_image: u64,
}

impl Layout {
    fn to_rt(&self) -> rt::BufferLayout {
        rt::BufferLayout { offset: self.offset, bytes_per_row: self.bytes_per_row, bytes_per_image: self.bytes_per_image }
    }
}

/// MTLBlitOption.
fn option(bits: u32) -> Result<rt::BlitOption, String> {
    match bits {
        0 => Ok(rt::BlitOption::None),
        1 => Ok(rt::BlitOption::DepthFromDepthStencil),
        2 => Ok(rt::BlitOption::StencilFromDepthStencil),
        b => Err(format!("MTLBlitOption {b:#x}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_copy_texture(
    e: *mut rt::BlitCommandEncoder,
    from: *const Texture,
    at: *const Place,
    size: *const [u32; 3],
    to: *const Texture,
    to_at: *const Place,
) -> i32 {
    call(0, || said((*e).copy_from_texture(&(*from).texture, (*at).to_rt(), *size, &(*to).texture, (*to_at).to_rt())))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_copy_texture_levels(
    e: *mut rt::BlitCommandEncoder,
    from: *const Texture,
    slice: u32,
    level: u32,
    to: *const Texture,
    to_slice: u32,
    to_level: u32,
    slices: u32,
    levels: u32,
) -> i32 {
    let (s, l) = (slice..slice.saturating_add(slices), level..level.saturating_add(levels));
    call(0, || said((*e).copy_from_texture_slices_and_levels(&(*from).texture, s, l, &(*to).texture, to_slice, to_level)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_copy_texture_whole(e: *mut rt::BlitCommandEncoder, from: *const Texture, to: *const Texture) -> i32 {
    call(0, || said((*e).copy_from_texture_to_texture(&(*from).texture, &(*to).texture)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_copy_buffer_to_texture(
    e: *mut rt::BlitCommandEncoder,
    from: *const Buffer,
    layout: *const Layout,
    size: *const [u32; 3],
    to: *const Texture,
    at: *const Place,
    options: u32,
) -> i32 {
    call(0, || {
        let option = option(options)?;
        said((*e).copy_from_buffer_with_options(&(*from).buffer, (*layout).to_rt(), *size, &(*to).texture, (*at).to_rt(), option))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_copy_texture_to_buffer(
    e: *mut rt::BlitCommandEncoder,
    from: *const Texture,
    at: *const Place,
    size: *const [u32; 3],
    to: *const Buffer,
    layout: *const Layout,
    options: u32,
) -> i32 {
    call(0, || {
        let option = option(options)?;
        said((*e).copy_from_texture_to_buffer_with_options(&(*from).texture, (*at).to_rt(), *size, &(*to).buffer, (*layout).to_rt(), option))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_generate_mipmaps(e: *mut rt::BlitCommandEncoder, t: *const Texture) -> i32 {
    call(0, || said((*e).generate_mipmaps(&(*t).texture)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_synchronize_texture(e: *mut rt::BlitCommandEncoder, t: *const Texture) -> i32 {
    call(0, || said((*e).synchronize_resource(rt::Resource::Texture(&(*t).texture))))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_synchronize_texture_level(e: *mut rt::BlitCommandEncoder, t: *const Texture, slice: u32, level: u32) -> i32 {
    call(0, || said((*e).synchronize_texture(&(*t).texture, slice, level)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_optimize_contents(e: *mut rt::BlitCommandEncoder, t: *const Texture, cpu: i32) -> i32 {
    call(0, || {
        let t = &(*t).texture;
        said(if cpu != 0 { (*e).optimize_contents_for_cpu_access(t) } else { (*e).optimize_contents_for_gpu_access(t) })
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_optimize_contents_level(e: *mut rt::BlitCommandEncoder, t: *const Texture, cpu: i32, slice: u32, level: u32) -> i32 {
    call(0, || {
        let t = &(*t).texture;
        said(if cpu != 0 {
            (*e).optimize_contents_for_cpu_access_of_level(t, slice, level)
        } else {
            (*e).optimize_contents_for_gpu_access_of_level(t, slice, level)
        })
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_update_fence(e: *mut rt::BlitCommandEncoder, f: *const rt::Fence) -> i32 {
    call(0, || said((*e).update_fence(&*f)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_wait_fence(e: *mut rt::BlitCommandEncoder, f: *const rt::Fence) -> i32 {
    call(0, || said((*e).wait_for_fence(&*f)))
}
