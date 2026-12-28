//! Large, padded 10-bit 4:2:0 sources used by the compositor. Validate both
//! active planes before admitting either. Never include another plane, leading
//! extended pixels or final row padding in a managed synchronization.
use super::*;
use std::ops::Range;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct X420Layout {
    pub offsets: [u64; 2],
    pub pitches: [u64; 2],
    pub width: u32,
    pub height: u32,
}

impl X420Layout {
    fn spans(&self, len: u64) -> Option<[Range<u64>; 2]> {
        let (w, h) = (u64::from(self.width), u64::from(self.height));
        if w == 0 || h <= 96 || w % 2 != 0 || h % 2 != 0 {
            return None;
        }
        // Both planes have 2 * width active bytes per row. UV has half
        // as many texels per row, with twice as many bytes in each.
        let stride = w * 2;
        let plane = |i: usize, rows: u64| {
            let (start, pitch) = (self.offsets[i], self.pitches[i]);
            if pitch < stride || (start | pitch) % 4 != 0 {
                return None;
            }
            let end = start
                .checked_add((rows - 1).checked_mul(pitch)?)?
                .checked_add(stride)?;
            (end <= len).then_some(start..end)
        };
        let y = plane(0, h)?;
        let uv = plane(1, h / 2)?;
        (y.end <= uv.start).then_some([y, uv])
    }

    // The larger size limit applies only to the compositor's large x420
    // sources. Ordinary client surfaces keep their original policy.
    pub(super) fn admit(
        &self,
        len: u64,
        limit: u64,
        offset: u64,
        pitch: u64,
        desc: &TextureDescriptor,
    ) -> Option<[Range<u64>; 2]> {
        if limit != surfaces::COMPOSITOR_LIMIT
            || !(32 << 20..=64 << 20).contains(&len)
            || desc.texture_type != TextureType::Type2D
            || desc.depth != 1
            || desc.array_length != 1
            || desc.sample_count != 1
            || desc.mipmap_level_count != 1
            || desc.usage != TextureUsage::SHADER_READ
        {
            return None;
        }
        let ranges = self.spans(len)?;
        let i = match desc.pixel_format {
            PixelFormat::R16Unorm | PixelFormat::R16Uint => 0,
            PixelFormat::RG16Unorm | PixelFormat::RG16Uint => 1,
            _ => return None,
        };
        (offset == self.offsets[i]
            && pitch == self.pitches[i]
            && desc.width == self.width >> i
            && desc.height == self.height >> i)
            .then_some(ranges)
    }
}

impl ImportedPlane {
    pub(super) fn new(start: u64, buffer: Buffer, mirror: Option<surfaces::Mirror>) -> Self {
        Self {
            root: Mutex::new(None),
            aliased: std::sync::atomic::AtomicBool::new(false),
            start,
            buffer,
            mirror,
        }
    }

    pub(super) fn pair(
        device: &Device,
        key: HostImportKey,
        block: &Block,
        ranges: [Range<u64>; 2],
        read: surfaces::ReadSeed,
        limit: u64,
    ) -> Result<(Self, Box<Self>), surfaces::MirrorFailure> {
        let make = |span: Range<u64>| {
            let start = span.start;
            let (buf, mirror) =
                surfaces::Mirror::make(device, key.surface_id, span, block, Some(read), limit)?;
            Ok(Self::new(start, buf, Some(mirror)))
        };
        // Allocation is all or nothing. A failed second reservation drops
        // the first and the caller uses the original shared mapping.
        let [y, uv] = ranges;
        Ok((make(y)?, Box::new(make(uv)?)))
    }
}

impl SharedHostImport {
    pub(super) fn bind(self: Arc<Self>, offset: u64) -> Result<(SurfaceBinding, u64), String> {
        let chroma = self.chroma.as_ref().is_some_and(|p| offset >= p.start);
        let binding = SurfaceBinding {
            owner: self,
            chroma,
        };
        let relative = offset
            .checked_sub(binding.start)
            .filter(|&n| n < binding.buffer.length())
            .ok_or_else(|| "IOSurface texture outside its plane".to_string())?;
        // Buffer::new_texture bounds the complete texture against this plane.
        Ok((binding, relative))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Extended left/top pixels and two non-page-aligned active origins.
    const SAMPLE: X420Layout = X420Layout {
        offsets: [822_720, 42_919_040],
        pitches: [11_584, 11_584],
        width: 5632,
        height: 3524,
    };
    const SIZE: u64 = 63_770_368;

    fn view(i: usize) -> TextureDescriptor {
        let fmt = [PixelFormat::R16Unorm, PixelFormat::RG16Unorm][i];
        let mut desc = TextureDescriptor::new(
            TextureType::Type2D,
            fmt,
            SAMPLE.width >> i,
            SAMPLE.height >> i,
        );
        desc.usage = TextureUsage::SHADER_READ;
        desc
    }

    #[test]
    fn luma_and_chroma_choose_the_same_two_bounded_ranges_in_either_order() {
        for i in [1, 0] {
            let [y, uv] = SAMPLE
                .admit(
                    SIZE,
                    surfaces::COMPOSITOR_LIMIT,
                    SAMPLE.offsets[i],
                    SAMPLE.pitches[i],
                    &view(i),
                )
                .unwrap();
            assert_eq!(y, 822_720..(822_720 + 3523 * 11_584 + 11_264));
            assert_eq!(uv, 42_919_040..(42_919_040 + 1761 * 11_584 + 11_264));
            assert!(y.end < uv.start && uv.end < SIZE);
        }
    }

    #[test]
    fn bad_footprints_do_not_admit_either_plane() {
        let end = SAMPLE.spans(SIZE).unwrap()[1].end;
        assert!(SAMPLE.spans(end).is_some());
        assert!(SAMPLE.spans(end - 1).is_none());
        for offsets in [[0, 0], [0, 8], [4, 43_000_002], [u64::MAX - 3, 44_000_000]] {
            assert!(X420Layout { offsets, ..SAMPLE }.spans(SIZE).is_none());
        }
        for pitches in [[0, 11584], [11584, 11260], [u64::MAX - 3, 11584]] {
            assert!(X420Layout { pitches, ..SAMPLE }.spans(SIZE).is_none());
        }
        assert!(X420Layout {
            height: 0,
            ..SAMPLE
        }
        .spans(SIZE)
        .is_none());
        assert!(X420Layout {
            width: 5631,
            ..SAMPLE
        }
        .spans(SIZE)
        .is_none());
    }

    #[test]
    fn admit_only_compositor_readers_of_the_expected_shape_and_size() {
        let (off, pitch) = (SAMPLE.offsets[0], SAMPLE.pitches[0]);
        let limit = surfaces::COMPOSITOR_LIMIT;
        let mut desc = view(0);
        assert!(SAMPLE
            .admit(SIZE, surfaces::DEFAULT_LIMIT, off, pitch, &desc)
            .is_none());
        assert!(SAMPLE.admit(65 << 20, limit, off, pitch, &desc).is_none());
        assert!(SAMPLE.admit(SIZE, limit, off + 4, pitch, &desc).is_none());
        assert!(SAMPLE.admit(SIZE, limit, off, pitch + 4, &desc).is_none());
        assert!(SAMPLE.admit(SIZE, limit, off, pitch, &view(1)).is_none());
        desc.width -= 1;
        assert!(SAMPLE.admit(SIZE, limit, off, pitch, &desc).is_none());
        desc = view(0);
        desc.pixel_format = PixelFormat::BGRA8Unorm;
        assert!(SAMPLE.admit(SIZE, limit, off, pitch, &desc).is_none());
        for usage in [
            TextureUsage::empty(),
            TextureUsage::RENDER_TARGET,
            TextureUsage::SHADER_WRITE,
        ] {
            desc = view(0);
            desc.usage = usage;
            assert!(SAMPLE.admit(SIZE, limit, off, pitch, &desc).is_none());
        }
    }
}
