//! Image types passed into and out of the encoder.

pub use imagequant::RGBA as Rgba;

/// A straight (not premultiplied) RGBA bitmap, stored row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaImage {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// `width * height` pixels.
    pub pixels: Vec<Rgba>,
}

impl RgbaImage {
    /// A fully transparent image.
    #[must_use]
    pub fn transparent(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![Rgba::new(0, 0, 0, 0); width * height],
        }
    }

    /// Whether every pixel is fully transparent.
    #[must_use]
    pub fn is_transparent(&self) -> bool {
        self.pixels.iter().all(|pixel| pixel.a == 0)
    }
}

/// A palettised bitmap: up to 255 colours and one index per pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedImage {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Straight RGBA colours. Index 0 is the most useful colour to make
    /// cheap in RLE: full transparency when present.
    pub palette: Vec<Rgba>,
    /// `width * height` indices into `palette`.
    pub indices: Vec<u8>,
}

impl IndexedImage {
    /// Expand back to RGBA, for inspecting the result of quantisation.
    #[must_use]
    pub fn to_rgba(&self) -> RgbaImage {
        RgbaImage {
            width: self.width,
            height: self.height,
            pixels: self
                .indices
                .iter()
                .map(|&index| self.palette[usize::from(index)])
                .collect(),
        }
    }
}
