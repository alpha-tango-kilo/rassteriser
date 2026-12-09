//! Reduction of RGBA images to the 255-colour palettes PGS objects use,
//! with [libimagequant](https://pngquant.org/lib/).

use std::collections::HashMap;

use crate::{
    Result,
    image::{IndexedImage, Rgba, RgbaImage},
};

/// Most colours in a palette. PGS allows 256, but some decoders treat index
/// 255 specially, so it is left unused, as other encoders do.
pub const MAX_COLORS: usize = 255;

/// Settings for [`quantize`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuantizeOptions {
    /// Floyd–Steinberg dithering level, from 0 (none) to 1 (full).
    /// Dithering smooths gradients but breaks up runs, so the RLE data gets
    /// larger.
    pub dithering: f32,
}

impl Default for QuantizeOptions {
    fn default() -> Self {
        Self { dithering: 0.0 }
    }
}

/// Reduce `image` to at most [`MAX_COLORS`] colours.
///
/// An image that already has few enough colours is converted exactly.
/// Otherwise libimagequant picks the palette. Either way, fully transparent
/// pixels share one entry, and the palette is ordered so that entry is index
/// 0: transparency is usually the most common colour and index 0 has the
/// cheapest RLE codes.
///
/// # Errors
///
/// [`Error::Quantize`](crate::Error::Quantize) if libimagequant fails.
pub fn quantize(
    image: &RgbaImage,
    options: QuantizeOptions,
) -> Result<IndexedImage> {
    let pixels: Vec<Rgba> = image.pixels.iter().map(normalise).collect();
    let mut indexed = exact(&pixels, image.width, image.height)
        .map_or_else(|| approximate(pixels, image, options), Ok)?;
    move_to_front(&mut indexed);
    Ok(indexed)
}

/// Make every fully transparent pixel the same colour.
fn normalise(pixel: &Rgba) -> Rgba {
    if pixel.a == 0 {
        Rgba::new(0, 0, 0, 0)
    } else {
        *pixel
    }
}

/// Index an image with at most [`MAX_COLORS`] distinct colours losslessly,
/// or return `None` if it has more.
fn exact(pixels: &[Rgba], width: usize, height: usize) -> Option<IndexedImage> {
    let mut lookup: HashMap<Rgba, u8> = HashMap::new();
    let mut palette = Vec::new();
    let mut indices = Vec::with_capacity(pixels.len());
    for &pixel in pixels {
        let index = match lookup.get(&pixel) {
            Some(&index) => index,
            None => {
                let index = u8::try_from(palette.len())
                    .ok()
                    .filter(|_| palette.len() < MAX_COLORS)?;
                palette.push(pixel);
                lookup.insert(pixel, index);
                index
            },
        };
        indices.push(index);
    }
    Some(IndexedImage {
        width,
        height,
        palette,
        indices,
    })
}

fn approximate(
    pixels: Vec<Rgba>,
    image: &RgbaImage,
    options: QuantizeOptions,
) -> Result<IndexedImage> {
    let mut attributes = imagequant::new();
    attributes.set_max_colors(
        u32::try_from(MAX_COLORS).expect("MAX_COLORS fits in u32"),
    )?;
    let mut liq_image =
        attributes.new_image(pixels, image.width, image.height, 0.0)?;
    let mut result = attributes.quantize(&mut liq_image)?;
    result.set_dithering_level(options.dithering)?;
    let (palette, indices) = result.remapped(&mut liq_image)?;
    Ok(IndexedImage {
        width: image.width,
        height: image.height,
        palette: palette.into_iter().map(|c| normalise(&c)).collect(),
        indices,
    })
}

/// Swap the palette entry that should be index 0 into place: the fully
/// transparent entry if there is one, otherwise the most used.
fn move_to_front(image: &mut IndexedImage) {
    let front = image
        .palette
        .iter()
        .position(|colour| colour.a == 0)
        .unwrap_or_else(|| most_used(image));
    let Ok(front) = u8::try_from(front) else {
        return;
    };
    if front == 0 {
        return;
    }
    image.palette.swap(0, usize::from(front));
    for index in &mut image.indices {
        if *index == 0 {
            *index = front;
        } else if *index == front {
            *index = 0;
        }
    }
}

fn most_used(image: &IndexedImage) -> usize {
    let mut counts = [0_usize; 256];
    for &index in &image.indices {
        counts[usize::from(index)] += 1;
    }
    (0..image.palette.len())
        .max_by_key(|&index| counts[index])
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: usize, height: usize, pixels: Vec<Rgba>) -> RgbaImage {
        RgbaImage {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn few_colours_are_exact_with_transparency_first() {
        let white = Rgba::new(255, 255, 255, 255);
        let pixels =
            vec![white, Rgba::new(9, 9, 9, 0), Rgba::new(200, 0, 0, 0), white];
        let indexed =
            quantize(&image(2, 2, pixels), QuantizeOptions::default()).unwrap();

        assert_eq!(indexed.palette, [Rgba::new(0, 0, 0, 0), white]);
        assert_eq!(indexed.indices, [1, 0, 0, 1]);
    }

    #[test]
    fn opaque_images_put_the_most_used_colour_first() {
        let (a, b) = (Rgba::new(1, 2, 3, 255), Rgba::new(4, 5, 6, 255));
        let indexed =
            quantize(&image(3, 1, vec![a, b, b]), QuantizeOptions::default())
                .unwrap();
        assert_eq!(indexed.palette[0], b);
        assert_eq!(indexed.to_rgba().pixels, [a, b, b]);
    }

    #[test]
    #[expect(clippy::cast_possible_truncation, reason = "test pattern")]
    fn many_colours_are_approximated() {
        // A 64×64 gradient with alpha: 4096 distinct colours, plus a
        // transparent border.
        let (width, height) = (66, 66);
        let pixels = (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                if x == 0 || y == 0 || x == width - 1 || y == height - 1 {
                    Rgba::new(0, 0, 0, 0)
                } else {
                    Rgba::new((x * 4) as u8, (y * 4) as u8, 128, (x + y) as u8)
                }
            })
            .collect();
        let source = image(width, height, pixels);
        let indexed = quantize(&source, QuantizeOptions::default()).unwrap();

        assert!(indexed.palette.len() <= MAX_COLORS);
        assert_eq!(indexed.palette[0], Rgba::new(0, 0, 0, 0));
        assert_eq!(indexed.indices[0], 0);

        // Compare what would be composited on screen: colour times alpha.
        let premultiplied = |p: &Rgba| {
            [p.r, p.g, p.b].map(|c| u32::from(c) * u32::from(p.a) / 255)
        };
        let round_trip = indexed.to_rgba();
        let worst = source
            .pixels
            .iter()
            .zip(&round_trip.pixels)
            .flat_map(|(a, b)| {
                let colour = premultiplied(a)
                    .into_iter()
                    .zip(premultiplied(b))
                    .map(|(x, y)| x.abs_diff(y));
                colour.chain([u32::from(a.a.abs_diff(b.a))])
            })
            .max()
            .unwrap();
        // 4096 colours, each with its own alpha, squeezed into 255 entries.
        assert!(worst <= 12, "worst premultiplied error {worst}");
    }
}
