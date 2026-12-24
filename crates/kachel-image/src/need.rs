//! How large a picture is shown (ADR 0091): a computed picture is kept no larger than that needs, so that thumbnails of large
//! photos stay cheap.

/// The size in device pixels of the largest box that a picture is shown in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Need {
    pub width: f32,
    pub height: f32,
}

/// A box counts as at least this many pixels wide and high. A smaller picture saves little, and an element that opens from
/// nothing would have its picture read again at every doubling.
const LEAST: f32 = 256.0;

impl Need {
    /// The picture as it is in its file: a slice shows its corners pixel by pixel.
    pub const WHOLE: Need = Need { width: f32::INFINITY, height: f32::INFINITY };

    /// The larger of both, side by side.
    pub fn most(self, other: Need) -> Need {
        Need { width: self.width.max(other.width), height: self.height.max(other.height) }
    }

    /// Whether `size` pixels are enough for a picture that has `full` pixels in its file: no fewer than the box shows when
    /// the picture covers it. A picture that is as large as its file always is.
    pub fn is_met(self, full: (u32, u32), size: (u32, u32)) -> bool {
        let (fw, fh) = (full.0 as f32, full.1 as f32);
        let k = (self.width.max(LEAST) / fw).max(self.height.max(LEAST) / fh);
        // Half a pixel, since the sides of the mip levels are rounded down.
        size == full || (size.0 as f32 + 0.5 >= fw * k && size.1 as f32 + 0.5 >= fh * k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_enough_when_it_covers_the_box() {
        let need = Need { width: 480.0, height: 480.0 };
        // 3840 x 2160 covers 480 x 480 at 853.3 x 480.
        assert!(need.is_met((3840, 2160), (960, 540)));
        assert!(!need.is_met((3840, 2160), (480, 270)));
        assert!(need.is_met((100, 100), (100, 100)), "a small file is all there is");
        assert!(!Need::WHOLE.is_met((3840, 2160), (1920, 1080)));
        assert!(Need::WHOLE.is_met((3840, 2160), (3840, 2160)));
    }

    #[test]
    fn a_tiny_box_counts_as_256_pixels() {
        let need = Need { width: 0.0, height: 0.0 };
        assert!(need.is_met((3840, 2160), (480, 270)));
        assert!(!need.is_met((3840, 2160), (240, 135)));
    }
}
