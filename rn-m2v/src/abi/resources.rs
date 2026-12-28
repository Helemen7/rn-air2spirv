use super::*;

const HOST_CACHE_MAX_ENTRIES: usize = 32;
const HOST_CACHE_MAX_BYTES: u64 = 128 * 1024 * 1024;

// The iterator is oldest first. Plan the entire eviction before releasing
// anything, so a pair that still cannot fit leaves all idle mirrors intact.
fn x420_victims(
    len: u64,
    reserved: u64,
    reclaimable: impl Iterator<Item = Option<u64>>,
) -> Option<Vec<usize>> {
    let mut need = len.saturating_sub(surfaces::COMPOSITOR_LIMIT.saturating_sub(reserved));
    let mut selected = Vec::new();
    if need != 0 {
        for (i, bytes) in reclaimable.enumerate() {
            if let Some(bytes) = bytes {
                selected.push(i);
                need = need.saturating_sub(bytes);
                if need == 0 {
                    break;
                }
            }
        }
    }
    (need == 0).then_some(selected)
}

// Recheck after allocation outside the cache lock. The only permitted
// owners are the recent cache and the caller. A concurrent wrapper or
// command must keep using its original authoritative mapping.
fn publish_retry<T>(
    current: &mut Arc<T>,
    live: &mut Weak<T>,
    held: Arc<T>,
    attempt: Result<Arc<T>, surfaces::MirrorFailure>,
    disable: impl FnOnce(&mut T),
) -> Arc<T> {
    if !Arc::ptr_eq(current, &held) || Arc::strong_count(&held) != 2 {
        return held;
    }
    drop(held);
    match attempt {
        Ok(next) => *current = next,
        Err(surfaces::MirrorFailure::Budget) => return current.clone(),
        Err(surfaces::MirrorFailure::Unavailable) => {
            // Release the cache's weak reference to permit exclusive access.
            *live = Weak::new();
            if let Some(entry) = Arc::get_mut(current) {
                disable(entry);
            }
        }
    }
    *live = Arc::downgrade(current);
    current.clone()
}

impl HostImportCache {
    // Both a new import and an idle cached fallback can make room for a
    // validated pair. Mirror::make still charges the actual rounded sizes.
    fn prepare_x420(&mut self, key: HostImportKey, ctx: usize) -> bool {
        let hit = self.live.contains_key(&key);
        if hit
            && !self.recent.iter().any(|e| {
                e.key == key
                    && e.shared.retry_x420
                    && e.shared.surface_ctx == ctx
                    && Arc::strong_count(&e.shared) == 1
            })
        {
            return false;
        }
        let candidates = self.recent.iter().map(|entry| {
            let shared = &entry.shared;
            if Arc::strong_count(shared) != 1 {
                return None;
            }
            std::iter::once(&shared.first)
                .chain(shared.chroma.as_deref())
                .try_fold(0u64, |bytes, plane| {
                    bytes.checked_add(plane.mirror.as_ref()?.reclaimable_bytes()?)
                })
        });
        let Some(indices) = x420_victims(key.len, surfaces::occupancy().0, candidates) else {
            return false;
        };
        for i in indices.into_iter().rev() {
            let old = self.recent.remove(i).unwrap();
            self.recent_bytes -= old.key.len;
            self.live.remove(&old.key);
        }
        hit
    }

    fn finish_x420(
        &mut self,
        key: HostImportKey,
        original: Arc<SharedHostImport>,
        attempt: Result<Arc<SharedHostImport>, surfaces::MirrorFailure>,
    ) -> Arc<SharedHostImport> {
        let Some(entry) = self.recent.iter_mut().find(|e| e.key == key) else {
            return original;
        };
        let Some(live) = self.live.get_mut(&key) else {
            return original;
        };
        publish_retry(&mut entry.shared, live, original, attempt, |old| {
            old.retry_x420 = false;
        })
    }

    fn sweep(&mut self) {
        self.live.retain(|_, weak| weak.strong_count() > 0);
        let mut i = 0;
        while i < self.recent.len() {
            let evict = Arc::strong_count(&self.recent[i].shared) == 1
                && self.recent[i].shared.is_sole_owner();
            if evict {
                if let Some(old) = self.recent.remove(i) {
                    self.recent_bytes = self.recent_bytes.saturating_sub(old.key.len);
                    self.live.remove(&old.key);
                }
            } else {
                i += 1;
            }
        }
        while self.recent.len() > HOST_CACHE_MAX_ENTRIES || self.recent_bytes > HOST_CACHE_MAX_BYTES
        {
            if let Some(old) = self.recent.pop_front() {
                self.recent_bytes = self.recent_bytes.saturating_sub(old.key.len);
                if Arc::strong_count(&old.shared) == 1 {
                    self.live.remove(&old.key);
                }
            } else {
                break;
            }
        }
    }

    fn evict_surface_mismatch(&mut self, key: HostImportKey) {
        self.live
            .retain(|k, _| k.surface_id != key.surface_id || *k == key);
        let mut i = 0;
        while i < self.recent.len() {
            if self.recent[i].key.surface_id == key.surface_id && self.recent[i].key != key {
                if let Some(old) = self.recent.remove(i) {
                    self.recent_bytes = self.recent_bytes.saturating_sub(old.key.len);
                }
            } else {
                i += 1;
            }
        }
    }

    fn touch_recent(&mut self, key: HostImportKey, shared: &Arc<SharedHostImport>) {
        if key.len > HOST_CACHE_MAX_BYTES / 2 {
            return;
        }
        if let Some(pos) = self.recent.iter().position(|e| e.key == key) {
            if let Some(entry) = self.recent.remove(pos) {
                self.recent.push_back(entry);
            }
        } else {
            self.recent.push_back(CachedHostImport {
                key,
                shared: Arc::clone(shared),
            });
            self.recent_bytes = self.recent_bytes.saturating_add(key.len);
        }
        self.sweep();
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_new(
    device: *mut DeviceHandle,
    len: u64,
    out: *mut *mut BufferHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_buffer_new_with_storage(device, len, 0, out, err, errlen)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_new_with_storage(
    device: *mut DeviceHandle,
    len: u64,
    storage_mode: u32,
    out: *mut *mut BufferHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let class = if storage_mode == 2 {
        MemoryClass::Private
    } else {
        MemoryClass::Shared
    };
    let result: Result<BufferHandle, String> = (|| {
        let block = device
            .device
            .take_block(class, len.max(256))
            .map_err(|e| format!("block: {e}"))?;
        let buffer = device
            .device
            .new_buffer(block.id, 0, len, Some(0))
            .map_err(|e| format!("buffer: {e}"))?;
        Ok(BufferHandle {
            buffer,
            _block: block,
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_contents(buffer: *mut BufferHandle) -> *mut c_void {
    buffer
        .as_ref()
        .and_then(|b| b.buffer.contents())
        .map(|p| p.as_ptr().cast())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_release(buffer: *mut BufferHandle) {
    if !buffer.is_null() {
        unsafe { drop(Box::from_raw(buffer)) };
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_new(
    device: *mut DeviceHandle,
    width: u32,
    height: u32,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    rn_m2v_texture_new_fmt(
        device,
        width,
        height,
        PixelFormat::RGBA8Unorm as u32,
        out,
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_from_host(
    device: *mut DeviceHandle,
    pointer: *mut c_void,
    len: u64,
    width: u32,
    height: u32,
    pitch: u64,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    rn_m2v_texture_from_host_fmt(
        device,
        pointer,
        len,
        width,
        height,
        pitch,
        PixelFormat::RGBA8Unorm as u32,
        out,
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_get_bytes(
    texture: *mut TextureHandle,
    bytes: *mut u8,
    len: u64,
    bytes_per_row: u64,
    origin_x: u32,
    origin_y: u32,
    width: u32,
    height: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(texture) = texture.as_ref() else {
        return fail(err, errlen, "texture is null");
    };
    if bytes.is_null() || len > isize::MAX as u64 {
        return fail(err, errlen, "bytes is null");
    }
    let Some(span) = transfer_span(texture.info, width, height, bytes_per_row) else {
        return fail(err, errlen, "invalid texture layout");
    };
    if span > len {
        return fail(err, errlen, "readback too short");
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(bytes, span as usize) };
    match texture.texture.get_bytes(
        slice,
        bytes_per_row,
        span,
        Region {
            origin: [origin_x, origin_y, 0],
            size: [width, height, 1],
        },
        0,
        0,
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("get_bytes: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_release(texture: *mut TextureHandle) {
    if !texture.is_null() {
        unsafe { drop(Box::from_raw(texture)) };
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_from_host(
    device: *mut DeviceHandle,
    pointer: *mut c_void,
    len: u64,
    out: *mut *mut BufferHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    rn_m2v_buffer_from_host_owned(
        device,
        pointer,
        len,
        std::ptr::null_mut(),
        None,
        out,
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_from_host_owned(
    device: *mut DeviceHandle,
    pointer: *mut c_void,
    len: u64,
    ctx: *mut c_void,
    release: Option<extern "C" fn(*mut c_void)>,
    out: *mut *mut BufferHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let guard = Release {
        ctx: ctx as usize,
        release,
    };
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(pointer) = NonNull::new(pointer.cast::<u8>()) else {
        return fail(err, errlen, "host pointer is null");
    };
    let result: Result<BufferHandle, String> = (|| {
        let (block, _) = unsafe {
            device
                .device
                .import_host_memory(pointer, len, Some(Box::new(move || drop(guard))))
        }
        .map_err(|e| format!("import: {e}"))?;
        let buffer = device
            .device
            .new_buffer(block.id, 0, len, None)
            .map_err(|e| format!("import buffer: {e}"))?;
        Ok(BufferHandle {
            buffer,
            _block: block,
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_new_fmt(
    device: *mut DeviceHandle,
    width: u32,
    height: u32,
    format: u32,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_texture_with_usage(device, width, height, format, 5, out, err, errlen)
}

pub(crate) fn texture_needs_index(pf: PixelFormat, raw_usage: TextureUsage) -> bool {
    let usage = if raw_usage.is_empty() {
        TextureUsage::SHADER_READ
            | TextureUsage::SHADER_WRITE
            | TextureUsage::RENDER_TARGET
            | TextureUsage::PIXEL_FORMAT_VIEW
    } else if raw_usage.contains(TextureUsage::BLOCK_WRITES_ONLY) {
        raw_usage | TextureUsage::SHADER_WRITE
    } else {
        raw_usage
    };
    let taken = match pf {
        PixelFormat::GBGR422 | PixelFormat::BGRG422 => {
            if usage.contains(TextureUsage::SHADER_READ) {
                TextureUsage::SHADER_READ
            } else {
                TextureUsage::UNKNOWN
            }
        }
        _ => usage,
    };
    let is_depth_stencil = matches!(
        pf,
        PixelFormat::Depth16Unorm
            | PixelFormat::Depth32Float
            | PixelFormat::Stencil8
            | PixelFormat::Depth24UnormStencil8
            | PixelFormat::Depth32FloatStencil8
            | PixelFormat::X32Stencil8
            | PixelFormat::X24Stencil8
    );
    taken.intersects(TextureUsage::SHADER_READ | TextureUsage::SHADER_WRITE)
        || (taken.contains(TextureUsage::RENDER_TARGET) && !is_depth_stencil)
}

pub(super) fn reserve_texture_lease(
    device: &DeviceHandle,
    pf: PixelFormat,
    usage: TextureUsage,
) -> Result<(Option<Lease>, Option<u32>), String> {
    if texture_needs_index(pf, usage) {
        let lease = device.textures.one()?;
        let index = lease.index();
        Ok((Some(lease), Some(index)))
    } else {
        Ok((None, None))
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_with_usage(
    device: *mut DeviceHandle,
    width: u32,
    height: u32,
    format: u32,
    usage: u32,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let result: Result<TextureHandle, String> = (|| {
        let pf = pixel_format(format)?;
        let tex_usage = TextureUsage::try_from(usage).map_err(|e| e.to_string())?;
        let mut descriptor = TextureDescriptor::new(TextureType::Type2D, pf, width, height);
        descriptor.usage = tex_usage;
        let (lease, index) = reserve_texture_lease(device, pf, tex_usage)?;
        let texture = device
            .device
            .new_texture(&descriptor, index)
            .map_err(|e| format!("texture: {e}"))?;
        Ok(TextureHandle {
            texture,
            lease,
            usage: tex_usage,
            info: device.device.pixel_format_info(format.into()),
            shared_host: None,
            _buffer: None,
            _block: None,
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_from_host_fmt(
    device: *mut DeviceHandle,
    pointer: *mut c_void,
    len: u64,
    width: u32,
    height: u32,
    pitch: u64,
    format: u32,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    rn_m2v_texture_from_host_fmt_owned(
        device,
        pointer,
        len,
        width,
        height,
        pitch,
        format,
        std::ptr::null_mut(),
        None,
        out,
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_from_host_fmt_owned(
    device: *mut DeviceHandle,
    pointer: *mut c_void,
    len: u64,
    width: u32,
    height: u32,
    pitch: u64,
    format: u32,
    ctx: *mut c_void,
    release: Option<extern "C" fn(*mut c_void)>,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_texture_import(
        device, pointer, len, width, height, pitch, format, 5, ctx, release, out, err, errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_import(
    device: *mut DeviceHandle,
    pointer: *mut c_void,
    len: u64,
    width: u32,
    height: u32,
    pitch: u64,
    format: u32,
    usage: u32,
    ctx: *mut c_void,
    release: Option<extern "C" fn(*mut c_void)>,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let guard = Release {
        ctx: ctx as usize,
        release,
    };
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(pointer) = NonNull::new(pointer.cast::<u8>()) else {
        return fail(err, errlen, "host pointer is null");
    };
    let result: Result<TextureHandle, String> = (|| {
        let (block, _) = unsafe {
            device
                .device
                .import_host_memory(pointer, len, Some(Box::new(move || drop(guard))))
        }
        .map_err(|e| format!("import: {e}"))?;
        let buffer = device
            .device
            .new_buffer(block.id, 0, len, None)
            .map_err(|e| format!("import buffer: {e}"))?;
        let pf = pixel_format(format)?;
        let tex_usage = TextureUsage::try_from(usage).map_err(|e| e.to_string())?;
        let mut descriptor = TextureDescriptor::new(TextureType::Type2D, pf, width, height);
        descriptor.usage = tex_usage;
        let (lease, index) = reserve_texture_lease(device, pf, tex_usage)?;
        let texture = buffer
            .new_texture(&descriptor, index, 0, pitch)
            .map_err(|e| format!("texture over host: {e}"))?;
        Ok(TextureHandle {
            texture,
            lease,
            usage: tex_usage,
            info: device.device.pixel_format_info(format.into()),
            shared_host: None,
            _buffer: Some(buffer),
            _block: Some(block),
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_sampler_new_desc(
    device: *mut DeviceHandle,
    raw: *const RnSamplerDesc,
    out: *mut *mut SamplerHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(raw) = raw.as_ref() else {
        return fail(err, errlen, "sampler descriptor is null");
    };
    let result: Result<SamplerHandle, String> = (|| {
        let mut descriptor = SamplerDescriptor::new();
        descriptor.min_filter =
            SamplerMinMagFilter::try_from(raw.min_filter).map_err(|e| e.to_string())?;
        descriptor.mag_filter =
            SamplerMinMagFilter::try_from(raw.mag_filter).map_err(|e| e.to_string())?;
        descriptor.mip_filter =
            SamplerMipFilter::try_from(raw.mip_filter).map_err(|e| e.to_string())?;
        descriptor.s_address_mode =
            SamplerAddressMode::try_from(raw.s_address).map_err(|e| e.to_string())?;
        descriptor.t_address_mode =
            SamplerAddressMode::try_from(raw.t_address).map_err(|e| e.to_string())?;
        descriptor.r_address_mode =
            SamplerAddressMode::try_from(raw.r_address).map_err(|e| e.to_string())?;
        descriptor.border_color =
            SamplerBorderColor::try_from(raw.border_color).map_err(|e| e.to_string())?;
        descriptor.normalized_coordinates = raw.normalized != 0;
        descriptor.lod_min_clamp = raw.lod_min_clamp;
        descriptor.lod_max_clamp = raw.lod_max_clamp;
        descriptor.lod_average = raw.lod_average != 0;
        descriptor.max_anisotropy = raw.max_anisotropy.max(1);
        descriptor.compare_function =
            CompareFunction::try_from(raw.compare_function).map_err(|e| e.to_string())?;
        let lease = device.samplers.one()?;
        let sampler = device
            .device
            .new_sampler_state(&descriptor, lease.index())
            .map_err(|e| format!("sampler: {e}"))?;
        Ok(SamplerHandle { sampler, lease })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_sampler_new(
    device: *mut DeviceHandle,
    min_filter: u32,
    mag_filter: u32,
    mip_filter: u32,
    s_address: u32,
    t_address: u32,
    r_address: u32,
    normalized: u32,
    out: *mut *mut SamplerHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let result: Result<SamplerHandle, String> = (|| {
        let mut descriptor = SamplerDescriptor::new();
        descriptor.min_filter =
            SamplerMinMagFilter::try_from(min_filter).map_err(|e| e.to_string())?;
        descriptor.mag_filter =
            SamplerMinMagFilter::try_from(mag_filter).map_err(|e| e.to_string())?;
        descriptor.mip_filter =
            SamplerMipFilter::try_from(mip_filter).map_err(|e| e.to_string())?;
        descriptor.s_address_mode =
            SamplerAddressMode::try_from(s_address).map_err(|e| e.to_string())?;
        descriptor.t_address_mode =
            SamplerAddressMode::try_from(t_address).map_err(|e| e.to_string())?;
        descriptor.r_address_mode =
            SamplerAddressMode::try_from(r_address).map_err(|e| e.to_string())?;
        descriptor.normalized_coordinates = normalized != 0;
        let lease = device.samplers.one()?;
        let sampler = device
            .device
            .new_sampler_state(&descriptor, lease.index())
            .map_err(|e| format!("sampler: {e}"))?;
        Ok(SamplerHandle { sampler, lease })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_sampler_release(sampler: *mut SamplerHandle) {
    if !sampler.is_null() {
        unsafe { drop(Box::from_raw(sampler)) };
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_replace(
    texture: *mut TextureHandle,
    bytes: *const u8,
    pitch: u64,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(t) = texture.as_ref() else {
        return fail(err, errlen, "null texture");
    };
    let Some(span) = transfer_span(t.info, w, h, pitch) else {
        return fail(err, errlen, "invalid texture layout");
    };
    if bytes.is_null() {
        return fail(err, errlen, "null upload");
    }
    if let Some(import) = &t.shared_host {
        import.invalidate_export();
    }
    let src = metal2vulkan_runtime::HostBytes::from_raw(bytes, span as usize);
    match t.texture.replace_region(
        Region {
            origin: [x, y, 0],
            size: [w, h, 1],
        },
        0,
        0,
        src,
        pitch,
        span,
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("replace_region: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_read(
    texture: *mut TextureHandle,
    bytes: *mut u8,
    bytes_per_row: u64,
    origin_x: u32,
    origin_y: u32,
    width: u32,
    height: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(texture) = texture.as_ref() else {
        return fail(err, errlen, "texture is null");
    };
    let Some(span) = transfer_span(texture.info, width, height, bytes_per_row) else {
        return fail(err, errlen, "invalid readback layout");
    };
    rn_m2v_texture_get_bytes(
        texture as *const _ as *mut _,
        bytes,
        span,
        bytes_per_row,
        origin_x,
        origin_y,
        width,
        height,
        err,
        errlen,
    )
}

pub(crate) fn parse_swizzle(r: u8, g: u8, b: u8, a: u8) -> Result<TextureSwizzleChannels, String> {
    Ok(TextureSwizzleChannels::new(
        TextureSwizzle::try_from(u32::from(r)).map_err(|e| format!("swizzle r: {e}"))?,
        TextureSwizzle::try_from(u32::from(g)).map_err(|e| format!("swizzle g: {e}"))?,
        TextureSwizzle::try_from(u32::from(b)).map_err(|e| format!("swizzle b: {e}"))?,
        TextureSwizzle::try_from(u32::from(a)).map_err(|e| format!("swizzle a: {e}"))?,
    ))
}

pub(crate) fn parse_storage_mode(mode: u32) -> StorageMode {
    match mode {
        1 => StorageMode::Managed,
        2 => StorageMode::Private,
        3 => StorageMode::Memoryless,
        _ => StorageMode::Shared,
    }
}

fn build_texture_descriptor(raw: &RnTextureDesc) -> Result<TextureDescriptor, String> {
    let texture_type =
        TextureType::try_from(raw.texture_type).map_err(|e| format!("texture type: {e}"))?;
    let format = pixel_format(raw.pixel_format)?;
    let mut descriptor = TextureDescriptor::new(texture_type, format, raw.width, raw.height);
    descriptor.depth = raw.depth.max(1);
    descriptor.mipmap_level_count = raw.mipmap_level_count.max(1);
    descriptor.sample_count = raw.sample_count.max(1);
    descriptor.array_length = raw.array_length.max(1);
    descriptor.usage = TextureUsage::try_from(raw.usage).map_err(|e| e.to_string())?;
    descriptor.storage_mode = parse_storage_mode(raw.storage_mode);
    if raw.swizzle_set != 0 {
        descriptor.swizzle =
            parse_swizzle(raw.swizzle_r, raw.swizzle_g, raw.swizzle_b, raw.swizzle_a)?;
    }
    Ok(descriptor)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_new_desc(
    device: *mut DeviceHandle,
    desc: *const RnTextureDesc,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(desc) = desc.as_ref() else {
        return fail(err, errlen, "texture descriptor is null");
    };
    let result: Result<TextureHandle, String> = (|| {
        let descriptor = build_texture_descriptor(desc)?;
        let (lease, index) =
            reserve_texture_lease(device, descriptor.pixel_format, descriptor.usage)?;
        let texture = device
            .device
            .new_texture(&descriptor, index)
            .map_err(|e| format!("texture: {e}"))?;
        Ok(TextureHandle {
            texture,
            lease,
            usage: descriptor.usage,
            info: device.device.pixel_format_info(desc.pixel_format.into()),
            shared_host: None,
            _buffer: None,
            _block: None,
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_new_view(
    device: *mut DeviceHandle,
    texture: *mut TextureHandle,
    format: u32,
    texture_type: u32,
    level_start: u32,
    level_count: u32,
    slice_start: u32,
    slice_count: u32,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(texture) = texture.as_ref() else {
        return fail(err, errlen, "texture is null");
    };
    let result: Result<TextureHandle, String> = (|| {
        let pf = pixel_format(format)?;
        let tt = TextureType::try_from(texture_type).map_err(|e| format!("texture type: {e}"))?;
        let level_end = level_start
            .checked_add(level_count)
            .ok_or_else(|| "level range overflow".to_string())?;
        let slice_end = slice_start
            .checked_add(slice_count)
            .ok_or_else(|| "slice range overflow".to_string())?;
        let (lease, index) = reserve_texture_lease(device, pf, texture.usage)?;
        let view = texture
            .texture
            .new_texture_view(
                pf,
                tt,
                level_start..level_end,
                slice_start..slice_end,
                index,
            )
            .map_err(|e| format!("texture view: {e}"))?;
        if let Some(import) = &texture.shared_host {
            import
                .aliased
                .store(true, std::sync::atomic::Ordering::Release);
        }
        Ok(TextureHandle {
            texture: view,
            lease,
            usage: texture.usage,
            info: device.device.pixel_format_info(format.into()),
            shared_host: texture.shared_host.clone(),
            _buffer: None,
            _block: None,
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_new_view_swizzle(
    device: *mut DeviceHandle,
    texture: *mut TextureHandle,
    format: u32,
    texture_type: u32,
    level_start: u32,
    level_count: u32,
    slice_start: u32,
    slice_count: u32,
    swizzle_r: u8,
    swizzle_g: u8,
    swizzle_b: u8,
    swizzle_a: u8,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(texture) = texture.as_ref() else {
        return fail(err, errlen, "texture is null");
    };
    let result: Result<TextureHandle, String> = (|| {
        let pf = pixel_format(format)?;
        let tt = TextureType::try_from(texture_type).map_err(|e| format!("texture type: {e}"))?;
        let swizzle = parse_swizzle(swizzle_r, swizzle_g, swizzle_b, swizzle_a)?;
        let level_end = level_start
            .checked_add(level_count)
            .ok_or_else(|| "level range overflow".to_string())?;
        let slice_end = slice_start
            .checked_add(slice_count)
            .ok_or_else(|| "slice range overflow".to_string())?;
        let (lease, index) = reserve_texture_lease(device, pf, texture.usage)?;
        let view = texture
            .texture
            .new_texture_view_with_swizzle(
                pf,
                tt,
                level_start..level_end,
                slice_start..slice_end,
                swizzle,
                index,
            )
            .map_err(|e| format!("texture swizzle view: {e}"))?;
        if let Some(import) = &texture.shared_host {
            import
                .aliased
                .store(true, std::sync::atomic::Ordering::Release);
        }
        Ok(TextureHandle {
            texture: view,
            lease,
            usage: texture.usage,
            info: device.device.pixel_format_info(format.into()),
            shared_host: texture.shared_host.clone(),
            _buffer: None,
            _block: None,
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_new_texture(
    device: *mut DeviceHandle,
    buffer: *mut BufferHandle,
    desc: *const RnTextureDesc,
    offset: u64,
    bytes_per_row: u64,
    tiled: u32,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(buffer) = buffer.as_ref() else {
        return fail(err, errlen, "buffer is null");
    };
    let Some(desc) = desc.as_ref() else {
        return fail(err, errlen, "texture descriptor is null");
    };
    let result: Result<TextureHandle, String> = (|| {
        let mut descriptor = build_texture_descriptor(desc)?;
        descriptor.storage_mode = StorageMode::Shared;
        let (lease, index) =
            reserve_texture_lease(device, descriptor.pixel_format, descriptor.usage)?;
        let texture = if tiled != 0 {
            buffer
                .buffer
                .new_tiled_texture(&descriptor, index, offset, bytes_per_row)
                .map_err(|e| format!("tiled buffer texture: {e}"))?
        } else {
            buffer
                .buffer
                .new_texture(&descriptor, index, offset, bytes_per_row)
                .map_err(|e| format!("linear buffer texture: {e}"))?
        };
        Ok(TextureHandle {
            texture,
            lease,
            usage: descriptor.usage,
            info: device.device.pixel_format_info(desc.pixel_format.into()),
            shared_host: None,
            _buffer: None,
            _block: None,
        })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_import_desc(
    device: *mut DeviceHandle,
    pointer: *mut c_void,
    len: u64,
    desc: *const RnTextureDesc,
    offset: u64,
    pitch: u64,
    ctx: *mut c_void,
    release: Option<extern "C" fn(*mut c_void)>,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_texture_import_surface(
        device, 0, pointer, len, desc, offset, pitch, ctx, release, None, out, err, errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_import_surface(
    device: *mut DeviceHandle,
    surface_id: u32,
    pointer: *mut c_void,
    len: u64,
    desc: *const RnTextureDesc,
    offset: u64,
    pitch: u64,
    ctx: *mut c_void,
    release: Option<extern "C" fn(*mut c_void)>,
    sole_owner: Option<extern "C" fn(*mut c_void) -> i32>,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_texture_import_seeded_surface(
        device, surface_id, pointer, len, desc, offset, pitch, ctx, release, sole_owner, None, out,
        err, errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_import_seeded_surface(
    device: *mut DeviceHandle,
    surface_id: u32,
    pointer: *mut c_void,
    len: u64,
    desc: *const RnTextureDesc,
    offset: u64,
    pitch: u64,
    ctx: *mut c_void,
    release: Option<extern "C" fn(*mut c_void)>,
    sole_owner: Option<extern "C" fn(*mut c_void) -> i32>,
    read_seed: Option<ReadSeed>,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_texture_import_planes(
        device,
        surface_id,
        pointer,
        len,
        desc,
        offset,
        pitch,
        std::ptr::null(),
        ctx,
        release,
        sole_owner,
        read_seed,
        out,
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_import_planes(
    device: *mut DeviceHandle,
    surface_id: u32,
    pointer: *mut c_void,
    len: u64,
    desc: *const RnTextureDesc,
    offset: u64,
    pitch: u64,
    layout: *const X420Layout,
    ctx: *mut c_void,
    release: Option<extern "C" fn(*mut c_void)>,
    sole_owner: Option<extern "C" fn(*mut c_void) -> i32>,
    read_seed: Option<ReadSeed>,
    out: *mut *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let guard = Release {
        ctx: ctx as usize,
        release,
    };
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let Some(desc) = desc.as_ref() else {
        return fail(err, errlen, "texture descriptor is null");
    };
    let Some(pointer) = NonNull::new(pointer.cast::<u8>()) else {
        return fail(err, errlen, "host pointer is null");
    };
    let result: Result<TextureHandle, String> = (|| {
        let mut descriptor = build_texture_descriptor(desc)?;
        descriptor.storage_mode = StorageMode::Shared;
        let info = device.device.pixel_format_info(desc.pixel_format.into());
        let resolved_pitch = if pitch == 0 {
            tight_row_bytes(info, desc.width)
                .ok_or_else(|| "cannot derive linear bytesPerRow".to_string())?
        } else {
            pitch
        };
        let key = HostImportKey {
            surface_id,
            ptr: pointer.as_ptr() as usize,
            len,
        };
        let limit = device.mirror_limit;
        let x420 = layout.as_ref().zip(read_seed).and_then(|(layout, read)| {
            let ranges = layout.admit(len, limit, offset, resolved_pitch, &descriptor)?;
            Some((ranges, read))
        });
        let bind = |shared: Arc<SharedHostImport>| -> Result<TextureHandle, String> {
            let (shared, offset) = shared.bind(offset)?;
            let (texture, lease) = shared.image(device, &descriptor, offset, resolved_pitch)?;
            Ok(TextureHandle {
                texture,
                lease,
                usage: descriptor.usage,
                info,
                shared_host: Some(shared),
                _buffer: None,
                _block: None,
            })
        };
        let (cached, retry) = if surface_id != 0 {
            let mut cache = device.host_cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.evict_surface_mismatch(key);
            cache.sweep();
            let retry = x420.is_some()
                && !device.device.has_unified_memory()
                && cache.prepare_x420(key, guard.ctx);
            let hit = cache.live.get(&key).and_then(Weak::upgrade);
            if let Some(ref shared) = hit {
                cache.touch_recent(key, shared);
            }
            (hit, retry)
        } else {
            (None, false)
        };
        let shared = if let Some(shared) = cached {
            drop(guard);
            let Some((ranges, read)) = x420.filter(|_| retry) else {
                return bind(shared);
            };
            // Build both mirrors and the requested image over the existing
            // host block. No second import or release callback is needed.
            let mut image = None;
            let attempt =
                ImportedPlane::pair(&device.device, key, &shared._block, ranges, read, limit)
                    .and_then(|(first, chroma)| {
                        let next = Arc::new(SharedHostImport {
                            first,
                            chroma: Some(chroma),
                            _block: shared._block.clone(),
                            surface_ctx: shared.surface_ctx,
                            sole_owner: shared.sole_owner,
                            retry_x420: false,
                        });
                        image = Some(
                            bind(next.clone()).map_err(|_| surfaces::MirrorFailure::Unavailable)?,
                        );
                        Ok(next)
                    });
            let winner = device
                .host_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .finish_x420(key, shared, attempt);
            if let Some(handle) = image {
                if handle
                    .shared_host
                    .as_ref()
                    .is_some_and(|s| Arc::ptr_eq(&s.owner, &winner))
                {
                    return Ok(handle);
                }
            }
            winner
        } else {
            let surface_ctx = guard.ctx;
            let (block, _) = unsafe {
                device
                    .device
                    .import_host_memory(pointer, len, Some(Box::new(move || drop(guard))))
            }
            .map_err(|e| format!("import: {e}"))?;
            let pair = x420.map(|(ranges, read)| {
                ImportedPlane::pair(&device.device, key, &block, ranges, read, limit)
            });
            let retry_x420 = matches!(pair, Some(Err(surfaces::MirrorFailure::Budget)));
            let (first, chroma) = if let Some(Ok((y, uv))) = pair {
                (y, Some(uv))
            } else {
                // No split means no mirror for a multi-plane allocation.
                let packed = layout.is_null() && (256 << 10..=32 << 20).contains(&len);
                let mirrored = if packed {
                    surfaces::Mirror::make(
                        &device.device,
                        surface_id,
                        0..len,
                        &block,
                        read_seed,
                        limit,
                    )
                    .ok()
                } else {
                    None
                };
                let first = match mirrored {
                    Some((buffer, mirror)) => ImportedPlane::new(0, buffer, Some(mirror)),
                    None => {
                        let buffer = device
                            .device
                            .new_buffer(block.id, 0, len, None)
                            .map_err(|e| format!("import buffer: {e}"))?;
                        ImportedPlane::new(0, buffer, None)
                    }
                };
                (first, None)
            };
            let shared = Arc::new(SharedHostImport {
                retry_x420,
                first,
                chroma,
                _block: block,
                surface_ctx,
                sole_owner,
            });
            if surface_id != 0 {
                let mut cache = device.host_cache.lock().unwrap_or_else(|e| e.into_inner());
                // Another queue may have imported this surface while we were
                // outside the lock. Keep one authoritative device copy.
                let winner = cache
                    .live
                    .get(&key)
                    .and_then(Weak::upgrade)
                    .unwrap_or_else(|| {
                        cache.live.insert(key, Arc::downgrade(&shared));
                        Arc::clone(&shared)
                    });
                cache.touch_recent(key, &winner);
                winner
            } else {
                shared
            }
        };
        bind(shared)
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_replace_ex(
    texture: *mut TextureHandle,
    bytes: *const u8,
    bytes_per_row: u64,
    bytes_per_image: u64,
    x: u32,
    y: u32,
    z: u32,
    w: u32,
    h: u32,
    d: u32,
    level: u32,
    slice: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(t) = texture.as_ref() else {
        return fail(err, errlen, "null texture");
    };
    let Some((bpr, bpi, span)) = transfer_span_3d(t.info, w, h, d, bytes_per_row, bytes_per_image)
    else {
        return fail(err, errlen, "invalid texture layout");
    };
    if bytes.is_null() {
        return fail(err, errlen, "null upload");
    }
    if let Some(import) = &t.shared_host {
        import.invalidate_export();
    }
    let src = metal2vulkan_runtime::HostBytes::from_raw(bytes, span as usize);
    match t.texture.replace_region(
        Region {
            origin: [x, y, z],
            size: [w, h, d],
        },
        level,
        slice,
        src,
        bpr,
        bpi,
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("replace_region: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_get_bytes_ex(
    texture: *mut TextureHandle,
    bytes: *mut u8,
    bytes_per_row: u64,
    bytes_per_image: u64,
    x: u32,
    y: u32,
    z: u32,
    w: u32,
    h: u32,
    d: u32,
    level: u32,
    slice: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(t) = texture.as_ref() else {
        return fail(err, errlen, "texture is null");
    };
    if bytes.is_null() {
        return fail(err, errlen, "bytes is null");
    }
    let Some((bpr, bpi, span)) = transfer_span_3d(t.info, w, h, d, bytes_per_row, bytes_per_image)
    else {
        return fail(err, errlen, "invalid readback layout");
    };
    let dst = unsafe { std::slice::from_raw_parts_mut(bytes, span as usize) };
    match t.texture.get_bytes(
        dst,
        bpr,
        bpi,
        Region {
            origin: [x, y, z],
            size: [w, h, d],
        },
        level,
        slice,
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("get_bytes: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_did_modify_range(
    buffer: *mut BufferHandle,
    start: u64,
    len: u64,
) {
    if let Some(buffer) = buffer.as_ref() {
        let _ = buffer.buffer.did_modify_range(start, len);
    }
}

fn build_stencil(raw: &RnStencilDesc) -> Result<StencilDescriptor, String> {
    let mut desc = StencilDescriptor::default();
    desc.stencil_failure_operation =
        StencilOperation::try_from(raw.failure_op).map_err(|e| e.to_string())?;
    desc.depth_failure_operation =
        StencilOperation::try_from(raw.depth_failure_op).map_err(|e| e.to_string())?;
    desc.depth_stencil_pass_operation =
        StencilOperation::try_from(raw.pass_op).map_err(|e| e.to_string())?;
    desc.stencil_compare_function =
        CompareFunction::try_from(raw.compare).map_err(|e| e.to_string())?;
    desc.read_mask = raw.read_mask;
    desc.write_mask = raw.write_mask;
    Ok(desc)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_depth_stencil_new(
    device: *mut DeviceHandle,
    desc: *const RnDepthStencilDesc,
    out: *mut *mut DepthStencilHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    let result: Result<DepthStencilHandle, String> = (|| {
        let mut descriptor = DepthStencilDescriptor::default();
        if let Some(raw) = desc.as_ref() {
            descriptor.depth_compare_function =
                CompareFunction::try_from(raw.depth_compare).map_err(|e| e.to_string())?;
            descriptor.depth_write_enabled = raw.depth_write != 0;
            descriptor.front_face_stencil = build_stencil(&raw.front)?;
            descriptor.back_face_stencil = build_stencil(&raw.back)?;
        }
        let state = device.device.new_depth_stencil_state(&descriptor);
        Ok(DepthStencilHandle { state })
    })();
    match result {
        Ok(handle) => {
            unsafe { *out = Box::into_raw(Box::new(handle)) };
            0
        }
        Err(msg) => fail(err, errlen, msg),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_depth_stencil_release(state: *mut DepthStencilHandle) {
    if !state.is_null() {
        unsafe { drop(Box::from_raw(state)) };
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_buffer_gpu_address(buffer: *const BufferHandle) -> u64 {
    buffer.as_ref().map_or(0, |b| b.buffer.gpu_address())
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_texture_gpu_resource_id(texture: *const TextureHandle) -> u64 {
    texture
        .as_ref()
        .map_or(0, |t| t.texture.gpu_resource_id().to_bits())
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_sampler_gpu_resource_id(sampler: *const SamplerHandle) -> u64 {
    sampler
        .as_ref()
        .map_or(0, |s| s.sampler.gpu_resource_id().to_bits())
}

use metal2vulkan_runtime::HeapRange;
pub struct Heap {
    storage: Block,
    range: HeapRange,
}
#[repr(C)]
#[derive(Default)]
pub struct Fit {
    size: u64,
    align: u64,
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_heap_fit(
    dev: *const DeviceHandle,
    len: u64,
    options: u64,
    tex: *const RnTextureDesc,
) -> Fit {
    let Some(d) = dev.as_ref() else {
        return Fit::default();
    };
    let fit = if let Some(t) = tex.as_ref() {
        let Ok(desc) = build_texture_descriptor(t) else {
            return Fit::default();
        };
        let Ok(fit) = d.device.heap_texture_size_and_align(&desc) else {
            return Fit::default();
        };
        fit
    } else {
        d.device.heap_buffer_size_and_align(len, options)
    };
    Fit {
        size: fit.size,
        align: fit.align,
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_heap_new(
    dev: *const DeviceHandle,
    len: u64,
    mode: u32,
) -> *mut Heap {
    let Some(d) = dev.as_ref() else {
        return std::ptr::null_mut();
    };
    let class = match mode {
        0 => MemoryClass::Shared,
        2 => MemoryClass::Private,
        _ => return std::ptr::null_mut(),
    };
    if len == 0 {
        return std::ptr::null_mut();
    }
    let Ok(storage) = d.device.take_block(class, len) else {
        return std::ptr::null_mut();
    };
    let range = HeapRange {
        block: storage.id,
        offset: 0,
        len,
    };
    Box::into_raw(Box::new(Heap { storage, range }))
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_heap_free(heap: *mut Heap) {
    if !heap.is_null() {
        drop(Box::from_raw(heap))
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_heap_buffer(
    dev: *const DeviceHandle,
    h: *const Heap,
    off: u64,
    len: u64,
) -> *mut BufferHandle {
    let (Some(d), Some(h)) = (dev.as_ref(), h.as_ref()) else {
        return std::ptr::null_mut();
    };
    d.device
        .new_heap_buffer(h.range, off, len)
        .map_or(std::ptr::null_mut(), |buffer| {
            Box::into_raw(Box::new(BufferHandle {
                buffer,
                _block: h.storage.clone(),
            }))
        })
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_heap_texture(
    dev: *const DeviceHandle,
    h: *const Heap,
    off: u64,
    tex: *const RnTextureDesc,
) -> *mut TextureHandle {
    let result = (|| {
        let (d, h, t) = (dev.as_ref()?, h.as_ref()?, tex.as_ref()?);
        let desc = build_texture_descriptor(t).ok()?;
        let (lease, index) = reserve_texture_lease(d, desc.pixel_format, desc.usage).ok()?;
        let texture = d.device.new_heap_texture(&desc, index, h.range, off).ok()?;
        Some(TextureHandle {
            texture,
            lease,
            usage: desc.usage,
            info: d.device.pixel_format_info(t.pixel_format.into()),
            shared_host: None,
            _buffer: None,
            _block: Some(h.storage.clone()),
        })
    })();
    result.map_or(std::ptr::null_mut(), |v| Box::into_raw(Box::new(v)))
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_use_heap(
    cmd: *mut CommandHandle,
    h: *const Heap,
    err: *mut c_char,
    n: usize,
) -> i32 {
    advanced::finish(
        (|| {
            let c = cmd.as_mut().ok_or("no command")?;
            let id = h.as_ref().ok_or("missing heap")?.storage.id;
            if let Some(e) = c.compute.as_mut() {
                e.use_heap(id)
            } else {
                c.render.as_mut().ok_or("no resource encoder")?.use_heap(id)
            }
            .map_err(|e| e.to_string())
        })(),
        err,
        n,
    )
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use surfaces::MirrorFailure::{Budget, Unavailable};

    #[test]
    fn x420_reclamation_is_all_or_nothing_for_misses_and_cached_fallbacks() {
        let plan = |reserved, entries: &[Option<u64>]| {
            x420_victims(63_770_368, reserved, entries.iter().copied())
        };
        // Active, dirty and unmirrored entries contribute no bytes.
        assert_eq!(plan(508 << 20, &[None, Some(61 << 20)]), Some(vec![1]));
        assert_eq!(plan(508 << 20, &[None, Some(8 << 20)]), None);
        assert_eq!(
            plan(
                508 << 20,
                &[Some(8 << 20), None, Some(50 << 20), Some(1 << 20)]
            ),
            Some(vec![0, 2])
        );
        assert_eq!(
            plan(surfaces::COMPOSITOR_LIMIT - 63_770_368, &[]),
            Some(vec![])
        );
    }

    #[test]
    fn x420_retry_preserves_original_and_stops_after_non_budget_failure() {
        for (failure, retry) in [(Budget, true), (Unavailable, false)] {
            let mut slot = Arc::new(true);
            let held = slot.clone();
            let ptr = Arc::as_ptr(&held);
            let mut live = Arc::downgrade(&slot);
            let result = publish_retry(&mut slot, &mut live, held, Err(failure), |retry| {
                *retry = false
            });
            assert_eq!(Arc::as_ptr(&result), ptr);
            assert!(Arc::ptr_eq(&live.upgrade().unwrap(), &result));
            assert_eq!(*result, retry);
        }
    }

    #[test]
    fn x420_retry_must_still_be_exclusive_after_allocation() {
        let mut slot = Arc::new(1);
        let mut live = Arc::downgrade(&slot);
        let mut upgrade = |slot: &mut Arc<i32>| {
            let held = slot.clone();
            publish_retry(slot, &mut live, held, Ok(Arc::new(2)), |_| unreachable!())
        };
        let command = slot.clone();
        assert!(Arc::ptr_eq(&upgrade(&mut slot), &command));
        drop(command);
        assert_eq!(*upgrade(&mut slot), 2);
        assert!(Arc::ptr_eq(&slot, &live.upgrade().unwrap()));
    }
}
