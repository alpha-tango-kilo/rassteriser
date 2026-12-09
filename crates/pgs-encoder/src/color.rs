//! Conversion of palette colours to the limited-range YCbCr that PGS stores.

use crate::{image::Rgba, segment::PaletteEntry};

/// The RGB to YCbCr matrix a palette is converted with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorMatrix {
    /// ITU-R BT.601, for standard-definition video.
    Bt601,
    /// ITU-R BT.709, for high-definition video.
    #[default]
    Bt709,
}

impl ColorMatrix {
    /// The matrix players conventionally assume for a video of this height:
    /// BT.709 above 576 lines, BT.601 otherwise.
    #[must_use]
    pub fn for_height(height: usize) -> Self {
        if height > 576 {
            Self::Bt709
        } else {
            Self::Bt601
        }
    }

    /// The red and blue luma weights, K<sub>R</sub> and K<sub>B</sub>.
    fn weights(self) -> (f64, f64) {
        match self {
            Self::Bt601 => (0.299, 0.114),
            Self::Bt709 => (0.2126, 0.0722),
        }
    }

    /// Convert a straight RGBA colour to a limited-range YCbCr palette entry.
    #[must_use]
    pub fn to_entry(self, colour: Rgba) -> PaletteEntry {
        let (kr, kb) = self.weights();
        let kg = 1.0 - kr - kb;
        let [r, g, b] =
            [colour.r, colour.g, colour.b].map(|c| f64::from(c) / 255.0);
        let luma = kr * r + kg * g + kb * b;
        let cb = (b - luma) / (2.0 * (1.0 - kb));
        let cr = (r - luma) / (2.0 * (1.0 - kr));
        PaletteEntry {
            y: to_byte(16.0 + 219.0 * luma),
            cr: to_byte(128.0 + 224.0 * cr),
            cb: to_byte(128.0 + 224.0 * cb),
            alpha: colour.a,
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the byte range first"
)]
fn to_byte(value: f64) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(matrix: ColorMatrix, r: u8, g: u8, b: u8) -> [u8; 3] {
        let e = matrix.to_entry(Rgba::new(r, g, b, 255));
        [e.y, e.cb, e.cr]
    }

    #[test]
    fn reference_values() {
        for matrix in [ColorMatrix::Bt601, ColorMatrix::Bt709] {
            assert_eq!(entry(matrix, 0, 0, 0), [16, 128, 128]);
            assert_eq!(entry(matrix, 255, 255, 255), [235, 128, 128]);
        }
        // Y, Cb, Cr of the primaries, from the standards' 8-bit tables.
        assert_eq!(entry(ColorMatrix::Bt601, 255, 0, 0), [81, 90, 240]);
        assert_eq!(entry(ColorMatrix::Bt601, 0, 255, 0), [145, 54, 34]);
        assert_eq!(entry(ColorMatrix::Bt601, 0, 0, 255), [41, 240, 110]);
        assert_eq!(entry(ColorMatrix::Bt709, 255, 0, 0), [63, 102, 240]);
        assert_eq!(entry(ColorMatrix::Bt709, 0, 255, 0), [173, 42, 26]);
        assert_eq!(entry(ColorMatrix::Bt709, 0, 0, 255), [32, 240, 118]);
    }

    #[test]
    fn alpha_passes_through() {
        let e = ColorMatrix::Bt709.to_entry(Rgba::new(10, 20, 30, 77));
        assert_eq!(e.alpha, 77);
    }

    #[test]
    fn matrix_for_height() {
        assert_eq!(ColorMatrix::for_height(480), ColorMatrix::Bt601);
        assert_eq!(ColorMatrix::for_height(576), ColorMatrix::Bt601);
        assert_eq!(ColorMatrix::for_height(720), ColorMatrix::Bt709);
    }
}
