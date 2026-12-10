//! Blending libass's images into one RGBA picture.

use pgs_encoder::{Rgba, RgbaImage};

use super::ImageRef;

/// Blend `images`, bottom first, into a transparent `width`×`height`
/// canvas, as a player would draw them over the video.
///
/// Parts of images outside the canvas are clipped. Returns `None` when
/// nothing visible is drawn.
#[must_use]
pub fn composite<'a>(
    images: impl IntoIterator<Item = ImageRef<'a>>,
    width: usize,
    height: usize,
) -> Option<RgbaImage> {
    let clipped = images
        .into_iter()
        .filter_map(|image| Clipped::new(image, width, height))
        .collect::<Vec<_>>();
    let left = clipped.iter().map(|image| image.left).min()?;
    let top = clipped.iter().map(|image| image.top).min()?;
    let right = clipped.iter().map(|image| image.right).max()?;
    let bottom = clipped.iter().map(|image| image.bottom).max()?;

    // Premultiplied RGBA in 0..=1, covering only the drawn area.
    let area_width = right - left;
    let mut area = vec![[0.0f32; 4]; area_width * (bottom - top)];
    for image in &clipped {
        let [red, green, blue, opacity] = image.color;
        let source = &image.source;
        for y in image.top..image.bottom {
            let row_start = (y - image.top + image.skip_rows) * source.stride
                + image.skip_columns;
            let row = &source.bitmap[row_start..];
            let pixels = &mut area[(y - top) * area_width..];
            for x in image.left..image.right {
                let coverage = row[x - image.left];
                if coverage == 0 {
                    continue;
                }
                let alpha = f32::from(coverage) / 255.0 * opacity;
                let keep = 1.0 - alpha;
                let pixel = &mut pixels[x - left];
                pixel[0] = red * alpha + pixel[0] * keep;
                pixel[1] = green * alpha + pixel[1] * keep;
                pixel[2] = blue * alpha + pixel[2] * keep;
                pixel[3] = alpha + pixel[3] * keep;
            }
        }
    }

    let mut canvas = RgbaImage::transparent(width, height);
    let mut visible = false;
    for (index, &[red, green, blue, alpha]) in area.iter().enumerate() {
        let a = to_u8(alpha);
        if a == 0 {
            continue;
        }
        visible = true;
        let x = left + index % area_width;
        let y = top + index / area_width;
        canvas.pixels[y * width + x] = Rgba::new(
            to_u8(red / alpha),
            to_u8(green / alpha),
            to_u8(blue / alpha),
            a,
        );
    }
    visible.then_some(canvas)
}

/// An image with the part inside the canvas worked out.
struct Clipped<'a> {
    source: ImageRef<'a>,
    /// Source columns and rows cut off by the canvas's left and top edges.
    skip_columns: usize,
    skip_rows: usize,
    /// The visible part, in canvas coordinates.
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
    /// Straight RGB and opacity, each in 0..=1.
    color: [f32; 4],
}

impl<'a> Clipped<'a> {
    fn new(source: ImageRef<'a>, width: usize, height: usize) -> Option<Self> {
        let source_left = isize::try_from(source.x).ok()?;
        let source_top = isize::try_from(source.y).ok()?;
        let clamp = |value: isize, max: usize| {
            usize::try_from(value).unwrap_or(0).min(max)
        };
        let left = clamp(source_left, width);
        let top = clamp(source_top, height);
        let right =
            clamp(source_left.checked_add_unsigned(source.width)?, width);
        let bottom =
            clamp(source_top.checked_add_unsigned(source.height)?, height);
        let [red, green, blue, transparency] = source.color.to_be_bytes();
        let opacity = f32::from(255 - transparency) / 255.0;
        (left < right && top < bottom && opacity > 0.0).then(|| Self {
            source,
            skip_columns: source_left.min(0).unsigned_abs(),
            skip_rows: source_top.min(0).unsigned_abs(),
            left,
            top,
            right,
            bottom,
            color: [
                f32::from(red) / 255.0,
                f32::from(green) / 255.0,
                f32::from(blue) / 255.0,
                opacity,
            ],
        })
    }
}

/// Scale 0..=1 to 0..=255, rounding.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn to_u8(value: f32) -> u8 {
    debug_assert!((0.0..=1.0).contains(&value), "{value} is outside 0..=1");
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(x: i32, y: i32, bitmap: &[u8], color: u32) -> ImageRef<'_> {
        ImageRef {
            x,
            y,
            width: 2,
            height: bitmap.len() / 2,
            stride: 2,
            bitmap,
            color,
        }
    }

    fn pixel(canvas: &RgbaImage, x: usize, y: usize) -> Rgba {
        canvas.pixels[y * canvas.width + x]
    }

    #[test]
    fn nothing_drawn() {
        assert_eq!(composite([], 4, 4), None);
        // Zero coverage, fully transparent colour, or entirely off canvas.
        let images = [
            image(0, 0, &[0, 0, 0, 0], 0xFFFF_FF00),
            image(0, 0, &[255; 4], 0xFFFF_FFFF),
            image(-2, 0, &[255; 4], 0xFFFF_FF00),
            image(4, 4, &[255; 4], 0xFFFF_FF00),
        ];
        assert_eq!(composite(images, 4, 4), None);
    }

    #[test]
    fn places_and_scales_coverage() {
        let canvas =
            composite([image(1, 2, &[255, 0, 128, 255], 0x1020_3000)], 4, 4)
                .unwrap();
        assert_eq!(canvas.width, 4);
        assert_eq!(canvas.height, 4);
        assert_eq!(pixel(&canvas, 1, 2), Rgba::new(0x10, 0x20, 0x30, 255));
        assert_eq!(pixel(&canvas, 2, 2), Rgba::new(0, 0, 0, 0));
        assert_eq!(pixel(&canvas, 1, 3), Rgba::new(0x10, 0x20, 0x30, 128));
        let drawn = canvas.pixels.iter().filter(|pixel| pixel.a > 0).count();
        assert_eq!(drawn, 3);
    }

    #[test]
    fn colour_transparency() {
        let canvas =
            composite([image(0, 0, &[255; 2], 0xFFFF_FF80)], 2, 1).unwrap();
        assert_eq!(pixel(&canvas, 0, 0), Rgba::new(255, 255, 255, 127));
    }

    #[test]
    fn later_images_go_on_top() {
        let images = [
            image(0, 0, &[255; 2], 0xFF00_0000),
            image(1, 0, &[255; 2], 0x0000_FF80),
        ];
        let canvas = composite(images, 3, 1).unwrap();
        assert_eq!(pixel(&canvas, 0, 0), Rgba::new(255, 0, 0, 255));
        // Half-transparent blue over opaque red.
        assert_eq!(pixel(&canvas, 1, 0), Rgba::new(128, 0, 127, 255));
        // Half-transparent blue alone keeps its colour.
        assert_eq!(pixel(&canvas, 2, 0), Rgba::new(0, 0, 255, 127));
    }

    #[test]
    fn clips_to_the_canvas() {
        let bitmap = [10, 20, 30, 40];
        let canvas =
            composite([image(-1, -1, &bitmap, 0xFFFF_FF00)], 2, 2).unwrap();
        // Only the bottom-right source pixel lands on the canvas.
        assert_eq!(pixel(&canvas, 0, 0), Rgba::new(255, 255, 255, 40));
        assert_eq!(canvas.pixels.iter().filter(|pixel| pixel.a > 0).count(), 1);

        let canvas =
            composite([image(1, 1, &bitmap, 0xFFFF_FF00)], 2, 2).unwrap();
        assert_eq!(pixel(&canvas, 1, 1), Rgba::new(255, 255, 255, 10));
        assert_eq!(canvas.pixels.iter().filter(|pixel| pixel.a > 0).count(), 1);
    }

    #[test]
    fn respects_stride() {
        let bitmap = [255, 99, 99, 0, 255];
        let padded = ImageRef {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
            stride: 3,
            bitmap: &bitmap,
            color: 0xFFFF_FF00,
        };
        let canvas = composite([padded], 2, 2).unwrap();
        let alphas = canvas
            .pixels
            .iter()
            .map(|pixel| pixel.a)
            .collect::<Vec<_>>();
        assert_eq!(alphas, [255, 99, 0, 255]);
    }
}
