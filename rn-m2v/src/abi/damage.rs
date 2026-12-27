//! Conservative output bounds. Only a LOAD + STORE of the exact packed
//! 2D root may patch an established host image. Accumulate every draw's
//! effective scissor, including a full area before the first scissor.
use super::*;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: u32,
    pub y: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Rect {
    fn clip(x: u64, y: u64, w: u64, h: u64, width: u32, height: u32) -> Option<Self> {
        let right = x.checked_add(w)?.min(u64::from(width));
        let bottom = y.checked_add(h)?.min(u64::from(height));
        if right <= x || bottom <= y {
            return None;
        }
        Some(Self {
            x: x as u32,
            y: y as u32,
            right: right as u32,
            bottom: bottom as u32,
        })
    }
    pub fn width(self) -> u32 {
        self.right - self.x
    }
    pub fn height(self) -> u32 {
        self.bottom - self.y
    }
    // The caller verified the full pitch times height fits the import.
    // Offset the buffer and the source image by the same clipped origin.
    pub fn transfer(self, pitch: u64) -> (TexturePlace, [u32; 3], BufferLayout) {
        let place = TexturePlace {
            slice: 0,
            level: 0,
            origin: [self.x, self.y, 0],
        };
        let layout = BufferLayout {
            offset: u64::from(self.y) * pitch + u64::from(self.x) * 4,
            bytes_per_row: pitch,
            bytes_per_image: pitch * u64::from(self.height()),
        };
        (place, [self.width(), self.height(), 1], layout)
    }
    pub fn bytes(self) -> u64 {
        u64::from(self.width()) * u64::from(self.height()) * 4
    }
    fn union(self, b: Self) -> Self {
        Self {
            x: self.x.min(b.x),
            y: self.y.min(b.y),
            right: self.right.max(b.right),
            bottom: self.bottom.max(b.bottom),
        }
    }
}

#[derive(Default)]
pub(super) struct Damage {
    size: Option<(u32, u32)>,
    scissor: Option<Rect>,
    written: Option<Rect>,
    unknown: bool,
}

impl Damage {
    pub fn begin(&mut self, width: u32, height: u32, load: u32, store: u32) {
        if self.size.is_some() || load != 1 || store != 1 || width == 0 || height == 0 {
            self.reject();
        }
        self.size = Some((width, height));
        self.scissor = None;
    }
    pub fn reject(&mut self) {
        self.unknown = true;
    }
    pub fn scissor(&mut self, x: u64, y: u64, w: u64, h: u64) {
        if let Some((width, height)) = self.size {
            self.scissor = Rect::clip(x, y, w, h, width, height);
            if self.scissor.is_none() {
                self.reject();
            }
        }
    }
    pub fn draw(&mut self) {
        if let Some(rect) = self.scissor {
            self.written = Some(self.written.map_or(rect, |prior| prior.union(rect)));
        } else {
            self.reject();
        }
    }
    pub fn patch(&self) -> Option<Rect> {
        let rect = self.written?;
        let (w, h) = self.size?;
        // Use the ordinary sync for dense updates, including disjoint draws
        // whose bounding box would cover most of the image.
        (!self.unknown && rect.bytes() <= u64::from(w) * u64::from(h)).then_some(rect)
    }
}

pub(super) fn layout(desc: &TextureDescriptor, offset: u64, pitch: u64, len: u64) -> bool {
    if !matches!(
        desc.pixel_format,
        PixelFormat::BGRA8Unorm | PixelFormat::RGBA8Unorm
    ) || desc.texture_type != TextureType::Type2D
        || desc.array_length != 1
        || desc.depth != 1
        || desc.sample_count != 1
        || desc.mipmap_level_count != 1
        || !desc.usage.contains(TextureUsage::RENDER_TARGET)
        || desc
            .usage
            .intersects(TextureUsage::SHADER_WRITE | TextureUsage::BLOCK_WRITES_ONLY)
    {
        return false;
    }
    valid_layout(desc.width, desc.height, offset, pitch, len)
}

fn valid_layout(w: u32, h: u32, offset: u64, pitch: u64, len: u64) -> bool {
    w > 0
        && h > 0
        && offset == 0
        && pitch % 4 == 0
        && pitch >= u64::from(w) * 4
        && pitch
            .checked_mul(u64::from(h))
            .is_some_and(|end| end <= len)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_small_proven_draw_union_can_patch() {
        let mut p = Damage::default();
        p.begin(1920, 1080, 1, 1);
        assert_eq!(p.patch(), None);
        p.scissor(7, 5, 576, 360);
        p.draw();
        assert_eq!(p.patch().unwrap().bytes(), 829440);
        p.scissor(3, 12, 35, 17);
        p.draw();
        assert_eq!(
            p.patch(),
            Some(Rect {
                x: 3,
                y: 5,
                right: 583,
                bottom: 365
            })
        );
        p.scissor(1919, 1079, 16, 4);
        p.draw();
        assert!(p.patch().is_none());
        assert!(valid_layout(1920, 1080, 0, 7744, 7744 * 1080));
        assert!(!valid_layout(1920, 1080, 0, 7744, 7744 * 1080 - 1));
        assert!(!valid_layout(1920, 1080, 0, u64::MAX - 3, u64::MAX));
    }
    #[test]
    fn padded_export_preserves_every_untouched_pixel_and_row_guard() {
        const PITCH: usize = 7744;
        let mut p = Damage::default();
        p.begin(1920, 1080, 1, 1);
        p.scissor(1344, 720, 576, 360);
        p.draw();
        let (from, size, layout) = p.patch().unwrap().transfer(PITCH as u64);
        assert_eq!(from.origin, [1344, 720, 0]);
        assert_eq!(size, [576, 360, 1]);
        assert_eq!(layout.bytes_per_image, 7744 * 360);
        let mut host = vec![0x31u8; 1080 * PITCH];
        for y in 0..size[1] as usize {
            let row = layout.offset as usize + y * layout.bytes_per_row as usize;
            host[row..row + size[0] as usize * 4].fill(0x97);
        }
        for (y, row) in host.chunks_exact(PITCH).enumerate() {
            let first = if y < 720 { 7680 } else { 1344 * 4 };
            assert!(row[..first].iter().all(|b| *b == 0x31));
            assert!(row[first..7680].iter().all(|b| *b == 0x97));
            assert!(row[7680..].iter().all(|b| *b == 0x31));
        }
    }
    #[test]
    fn unknown_coverage_is_sticky() {
        for variant in 0..7 {
            let mut p = Damage::default();
            p.begin(
                1920,
                1080,
                if variant == 0 { 2 } else { 1 },
                if variant == 1 { 0 } else { 1 },
            );
            match variant {
                2 => p.draw(),
                3 => p.reject(),
                4 => p.scissor(u64::MAX, 0, 1, 1),
                5 => p.begin(1920, 1080, 1, 1),
                6 => p.scissor(0, 0, 0, 1),
                _ => (),
            }
            p.scissor(1, 1, 128, 11);
            p.draw();
            assert!(p.patch().is_none());
        }
    }
}
