//! One live image per matching descriptor. The import retains its texture
//! and descriptor-index lease together. The texture never owns the import.
use super::*;

pub(super) struct Root {
    pub desc: TextureDescriptor,
    pub offset: u64,
    pub pitch: u64,
    pub texture: Texture,
    pub lease: Option<Lease>,
    pub linear: bool,
}

impl Root {
    pub fn matches(&self, texture: &TextureHandle) -> bool {
        matches!((&self.lease,&texture.lease), (Some(a),Some(b)) if Arc::ptr_eq(a,b))
    }
}

impl SurfaceBinding {
    pub(super) fn image(
        &self,
        device: &DeviceHandle,
        desc: &TextureDescriptor,
        offset: u64,
        pitch: u64,
    ) -> Result<(Texture, Option<Lease>), String> {
        let mut cached = self.root.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(root) = &*cached {
            if (root.desc, root.offset, root.pitch) == (*desc, offset, pitch) {
                return Ok((root.texture.clone(), root.lease.clone()));
            }
            // An incompatible wrapper may still overlap this root's bytes.
            self.aliased
                .store(true, std::sync::atomic::Ordering::Release);
        }
        let (lease, index) =
            resources::reserve_texture_lease(device, desc.pixel_format, desc.usage)?;
        let mut linear = self.owner.chroma.is_none()
            && self.mirror.is_some()
            && cached.is_none()
            && damage::layout(desc, offset, pitch, self.buffer.length())
            && matches!(
                self.buffer.texture_copy_cause(desc, offset, pitch),
                Ok(None)
            );
        let ordinary = || self.buffer.new_texture(desc, index, offset, pitch);
        let texture = if linear {
            self.buffer
                .new_texture_in_place(desc, index, offset, pitch)
                .or_else(|_| {
                    linear = false;
                    ordinary()
                })
        } else {
            ordinary()
        }
        .map_err(|e| format!("texture over host: {e}"))?;
        if self.mirror.is_some() && cached.is_none() {
            *cached = Some(Root {
                desc: *desc,
                offset,
                pitch,
                texture: texture.clone(),
                lease: lease.clone(),
                linear,
            });
        }
        Ok((texture, lease))
    }

    pub(super) fn layout(&self, texture: &TextureHandle) -> Option<(u32, u32, u64)> {
        if self.aliased.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let root = self.root.lock().unwrap_or_else(|e| e.into_inner());
        let r = root.as_ref()?;
        (r.linear && r.matches(texture)).then_some((r.desc.width, r.desc.height, r.pitch))
    }
}
