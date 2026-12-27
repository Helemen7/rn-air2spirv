// A private render destination that may be offered to a display later. No mapping,
// import, presentation or implicit copy fallback is allowed at this boundary.
use super::*;

#[repr(C)]
pub struct TargetStats {
    submissions: u64,
    implicit_bytes: u64,
    over_copies: u64,
    over_bytes: u64,
    managed_bytes: u64,
    synchronizations: u64,
    blit_barriers: u64,
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_target_counters(
    device: *mut DeviceHandle,
    out: *mut TargetStats,
) -> i32 {
    let (Some(device), Some(out)) = (device.as_ref(), out.as_mut()) else {
        return 1;
    };
    let m = device.device.counters().metrics();
    *out = TargetStats {
        submissions: m.submissions,
        implicit_bytes: m.bytes_copied,
        over_copies: m.over_copies,
        over_bytes: m.over_copy_bytes,
        managed_bytes: m.managed_bytes_captured,
        synchronizations: m.synchronizations,
        blit_barriers: m.blit_barriers,
    };
    0
}

fn make_target(
    device: &Device,
    width: u32,
    height: u32,
    pitch: u64,
) -> Result<(BufferHandle, TextureHandle), String> {
    if (width, height, pitch) != (1920, 1080, 7680) {
        return Err("unsupported BGRA8 layout".into());
    }
    let raw = device.raw();
    let p = unsafe {
        raw.instance
            .get_physical_device_properties(raw.physical_device)
    };
    if (p.vendor_id, p.device_id) != (0x1002, 0x7480)
        || p.device_type != ash::vk::PhysicalDeviceType::DISCRETE_GPU
    {
        return Err(format!(
            "expected discrete 1002:7480, got {:04x}:{:04x}",
            p.vendor_id, p.device_id
        ));
    }
    let len = pitch * u64::from(height);
    let block = device
        .take_block(MemoryClass::Private, len)
        .map_err(|e| format!("target allocation: {e}"))?;
    if !block.device_local || block.class != MemoryClass::Private || block.contents.is_some() {
        return Err("target is not private VRAM".into());
    }
    // Zero once on allocation. Reuses always begin with a full clear.
    let buffer = device
        .new_buffer(block.id, 0, len, Some(0))
        .map_err(|e| format!("target buffer: {e}"))?;
    if block.gpu_address != Some(buffer.gpu_address())
        || buffer.gpu_address() == 0
        || buffer.contents().is_some()
    {
        return Err("target backing mismatch".into());
    }

    let fmt = PixelFormat::BGRA8Unorm;
    let mut d = TextureDescriptor::new(TextureType::Type2D, fmt, width, height);
    d.storage_mode = StorageMode::Private;
    d.usage = TextureUsage::RENDER_TARGET;
    if let Some(why) = buffer
        .texture_copy_cause(&d, 0, pitch)
        .map_err(|e| format!("target layout: {e}"))?
    {
        return Err(format!("target would require a copy: {why:?}"));
    }
    let texture = buffer
        .new_texture_in_place(&d, None, 0, pitch)
        .map_err(|e| format!("in-place bind: {e}"))?;
    let tex = TextureHandle {
        texture,
        lease: None,
        usage: d.usage,
        info: device.pixel_format_info((fmt as u32).into()),
        shared_host: None,
        _buffer: Some(buffer.clone()),
        _block: Some(block.clone()),
    };
    Ok((
        BufferHandle {
            buffer,
            _block: block,
        },
        tex,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_target_new(
    device: *mut DeviceHandle,
    width: u32,
    height: u32,
    pitch: u64,
    buffer: *mut *mut BufferHandle,
    texture: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if !buffer.is_null() {
        *buffer = std::ptr::null_mut();
    }
    if !texture.is_null() {
        *texture = std::ptr::null_mut();
    }
    if buffer.is_null() || texture.is_null() || buffer.cast::<u8>() == texture.cast::<u8>() {
        return fail(err, errlen, "expected two distinct target outputs");
    }
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    match make_target(&device.device, width, height, pitch) {
        Ok((buf, tex)) => {
            *buffer = Box::into_raw(Box::new(buf));
            *texture = Box::into_raw(Box::new(tex));
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}
