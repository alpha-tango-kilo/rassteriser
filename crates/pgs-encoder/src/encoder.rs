//! Turning a sequence of timestamped pictures into a PGS stream.

use std::io::Write;

use crate::{
    Error, Result,
    color::ColorMatrix,
    image::{Rgba, RgbaImage},
    layout::{self, Rect},
    quantize::{QuantizeOptions, quantize},
    rle,
    segment::{
        Composition, CompositionObject, CompositionState, DisplaySet,
        FrameRate, Object, Palette, Window,
    },
};

/// Settings for an [`Encoder`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EncoderConfig {
    /// Video width in pixels; every picture must be this wide.
    pub width: u16,
    /// Video height in pixels; every picture must be this tall.
    pub height: u16,
    /// Video frame rate.
    pub frame_rate: FrameRate,
    /// The matrix palette colours are converted to YCbCr with.
    pub color_matrix: ColorMatrix,
    /// How pictures are reduced to a palette.
    pub quantize: QuantizeOptions,
}

/// Writes a PGS stream from full-screen pictures.
///
/// Each call to [`push`](Self::push) says what the screen shows from a
/// timestamp onwards. A picture starts a new epoch containing its cropped
/// regions, palette and objects, so every display set that shows something
/// can be decoded on its own. A blank screen after a picture becomes a
/// display set that clears it.
#[derive(Debug)]
pub struct Encoder<W: Write> {
    config: EncoderConfig,
    out: W,
    composition_number: u16,
    /// The windows on screen, empty when nothing is shown.
    windows: Vec<Window>,
    last_pts: Option<u64>,
}

impl<W: Write> Encoder<W> {
    /// An encoder writing to `out`.
    pub fn new(config: EncoderConfig, out: W) -> Self {
        Self {
            config,
            out,
            composition_number: 0,
            windows: Vec::new(),
            last_pts: None,
        }
    }

    /// Show `picture` from `pts` (in 90 kHz ticks) onwards, or clear the
    /// screen if it is `None` or fully transparent.
    ///
    /// # Errors
    ///
    /// - [`Error::CanvasSize`] if the picture isn't the video's size.
    /// - [`Error::Timestamp`] if `pts` is before the previous one or past the
    ///   32-bit range of PGS timestamps (about 13¼ hours).
    /// - Errors from quantising, encoding or writing.
    pub fn push(
        &mut self,
        pts: u64,
        picture: Option<&RgbaImage>,
    ) -> Result<()> {
        let pts32 = u32::try_from(pts).map_err(|_| Error::Timestamp { pts })?;
        if self.last_pts.is_some_and(|last| pts < last) {
            return Err(Error::Timestamp { pts });
        }
        if let Some(picture) = picture {
            self.check_size(picture)?;
        }
        self.last_pts = Some(pts);

        let picture = picture.filter(|p| !p.is_transparent());
        let display_set = match picture {
            Some(picture) => self.show(pts32, picture)?,
            None if self.windows.is_empty() => return Ok(()),
            None => self.clear(pts32),
        };
        display_set.write_to(&mut self.out)?;
        self.composition_number = self.composition_number.wrapping_add(1);
        Ok(())
    }

    /// Flush and return the writer. Whatever was last pushed stays on screen
    /// until the end of the stream.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] if flushing fails.
    pub fn finish(mut self) -> Result<W> {
        self.out.flush()?;
        Ok(self.out)
    }

    fn composition(
        &self,
        state: CompositionState,
        objects: Vec<CompositionObject>,
    ) -> Composition {
        Composition {
            width: self.config.width,
            height: self.config.height,
            frame_rate: self.config.frame_rate,
            number: self.composition_number,
            state,
            palette_update: false,
            palette_id: 0,
            objects,
        }
    }

    fn check_size(&self, picture: &RgbaImage) -> Result<()> {
        let (width, height) = (
            usize::from(self.config.width),
            usize::from(self.config.height),
        );
        if (picture.width, picture.height) != (width, height) {
            return Err(Error::CanvasSize {
                expected: (width, height),
                actual: (picture.width, picture.height),
            });
        }
        Ok(())
    }

    fn show(&mut self, pts: u32, picture: &RgbaImage) -> Result<DisplaySet> {
        let regions = layout::regions(picture);
        let crops: Vec<RgbaImage> =
            regions.iter().map(|&r| crop(picture, r)).collect();

        // Both objects share one palette, so quantise them together.
        let combined = stack(&crops);
        let indexed = quantize(&combined, self.config.quantize)?;
        let palette = Palette {
            id: 0,
            version: 0,
            entries: indexed
                .palette
                .iter()
                .map(|&c| self.config.color_matrix.to_entry(c))
                .collect(),
        };

        let mut windows = Vec::new();
        let mut placements = Vec::new();
        let mut objects = Vec::new();
        let mut row = 0;
        for (id, (region, crop)) in (0_u8..).zip(regions.iter().zip(&crops)) {
            let rows = &indexed.indices
                [row * combined.width..(row + crop.height) * combined.width];
            row += crop.height;
            let pixels: Vec<u8> = rows
                .chunks_exact(combined.width)
                .flat_map(|line| &line[..crop.width])
                .copied()
                .collect();

            // Regions lie within the picture, which check_size confirmed is
            // the video's u16 dimensions.
            let window = Window {
                id,
                x: u16::try_from(region.x)
                    .expect("region x is within the video width"),
                y: u16::try_from(region.y)
                    .expect("region y is within the video height"),
                width: u16::try_from(region.width)
                    .expect("region width is at most the video width"),
                height: u16::try_from(region.height)
                    .expect("region height is at most the video height"),
            };
            windows.push(window);
            placements.push(CompositionObject {
                object_id: id.into(),
                window_id: id,
                x: window.x,
                y: window.y,
            });
            objects.push(Object {
                id: id.into(),
                version: 0,
                width: window.width,
                height: window.height,
                rle: rle::encode(&pixels, crop.width, crop.height)?,
            });
        }

        self.windows.clone_from(&windows);
        Ok(DisplaySet {
            pts,
            composition: self
                .composition(CompositionState::EpochStart, placements),
            windows,
            palette: Some(palette),
            objects,
        })
    }

    fn clear(&mut self, pts: u32) -> DisplaySet {
        DisplaySet {
            pts,
            composition: self.composition(CompositionState::Normal, Vec::new()),
            windows: std::mem::take(&mut self.windows),
            palette: None,
            objects: Vec::new(),
        }
    }
}

fn crop(image: &RgbaImage, region: Rect) -> RgbaImage {
    let pixels = image
        .pixels
        .chunks_exact(image.width)
        .skip(region.y)
        .take(region.height)
        .flat_map(|line| &line[region.x..region.x + region.width])
        .copied()
        .collect();
    RgbaImage {
        width: region.width,
        height: region.height,
        pixels,
    }
}

/// Stack images vertically, padding narrower ones on the right with
/// transparency.
fn stack(images: &[RgbaImage]) -> RgbaImage {
    let width = images.iter().map(|i| i.width).max().unwrap_or(0);
    let height = images.iter().map(|i| i.height).sum();
    let mut pixels = Vec::with_capacity(width * height);
    for image in images {
        for line in image.pixels.chunks_exact(image.width) {
            pixels.extend_from_slice(line);
            pixels.resize(
                pixels.len() + width - image.width,
                Rgba::new(0, 0, 0, 0),
            );
        }
    }
    RgbaImage {
        width,
        height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segment::SegmentType;

    const WIDTH: u16 = 320;
    const HEIGHT: u16 = 180;

    fn encoder() -> Encoder<Vec<u8>> {
        Encoder::new(
            EncoderConfig {
                width: WIDTH,
                height: HEIGHT,
                frame_rate: FrameRate::Fps23_976,
                color_matrix: ColorMatrix::Bt709,
                quantize: QuantizeOptions::default(),
            },
            Vec::new(),
        )
    }

    fn picture(boxes: &[(usize, usize, usize, usize, Rgba)]) -> RgbaImage {
        let width = usize::from(WIDTH);
        let mut image = RgbaImage::transparent(width, usize::from(HEIGHT));
        for &(x, y, w, h, colour) in boxes {
            for row in y..y + h {
                image.pixels[row * width + x..row * width + x + w].fill(colour);
            }
        }
        image
    }

    /// A display set as decoded from the stream: PTS, PCS body, WDS body and
    /// the types of every segment.
    #[derive(Debug)]
    struct Parsed {
        pts: u32,
        pcs: Vec<u8>,
        wds: Vec<u8>,
        objects: Vec<Vec<u8>>,
        kinds: Vec<u8>,
    }

    fn parse(mut data: &[u8]) -> Vec<Parsed> {
        let mut sets = Vec::new();
        let mut current: Option<Parsed> = None;
        while !data.is_empty() {
            let pts = u32::from_be_bytes(data[2..6].try_into().unwrap());
            let kind = data[10];
            let len = usize::from(u16::from_be_bytes([data[11], data[12]]));
            let body = data[13..13 + len].to_vec();
            data = &data[13 + len..];

            let set = current.get_or_insert_with(|| Parsed {
                pts,
                pcs: Vec::new(),
                wds: Vec::new(),
                objects: Vec::new(),
                kinds: Vec::new(),
            });
            assert_eq!(set.pts, pts);
            set.kinds.push(kind);
            match kind {
                0x16 => set.pcs = body,
                0x17 => set.wds = body,
                0x15 => set.objects.push(body),
                0x80 => sets.push(current.take().unwrap()),
                _ => {},
            }
        }
        assert!(current.is_none(), "stream ends mid display set");
        sets
    }

    #[test]
    fn show_then_clear() {
        let white = Rgba::new(255, 255, 255, 255);
        let mut encoder = encoder();
        encoder.push(0, None).unwrap();
        encoder
            .push(9000, Some(&picture(&[(100, 150, 120, 20, white)])))
            .unwrap();
        encoder.push(18000, None).unwrap();
        encoder.push(27000, None).unwrap();
        let sets = parse(&encoder.finish().unwrap());

        // Blank before anything is shown, and repeated blanks, write nothing.
        assert_eq!(sets.len(), 2);

        let shown = &sets[0];
        assert_eq!(shown.pts, 9000);
        assert_eq!(shown.kinds, [0x16, 0x17, 0x14, 0x15, 0x80]);
        assert_eq!(&shown.pcs[5..7], [0, 0], "composition number");
        assert_eq!(shown.pcs[7], CompositionState::EpochStart as u8);
        assert_eq!(shown.pcs[10], 1, "one object");
        assert_eq!(&shown.pcs[15..19], [0, 100, 0, 150], "at (100, 150)");
        assert_eq!(shown.wds, [1, 0, 0, 100, 0, 150, 0, 120, 0, 20]);

        let cleared = &sets[1];
        assert_eq!(cleared.pts, 18000);
        assert_eq!(cleared.kinds, [
            SegmentType::Composition as u8,
            SegmentType::Window as u8,
            SegmentType::End as u8
        ]);
        assert_eq!(&cleared.pcs[5..7], [0, 1], "composition number");
        assert_eq!(cleared.pcs[7], CompositionState::Normal as u8);
        assert_eq!(cleared.pcs[10], 0, "no objects");
        assert_eq!(cleared.wds, shown.wds, "clears the same window");
    }

    #[test]
    fn top_and_bottom_get_two_objects_sharing_a_palette() {
        let yellow = Rgba::new(255, 255, 0, 255);
        let white = Rgba::new(255, 255, 255, 255);
        let mut encoder = encoder();
        let image =
            picture(&[(50, 10, 40, 16, yellow), (20, 140, 200, 30, white)]);
        encoder.push(0, Some(&image)).unwrap();
        let sets = parse(&encoder.finish().unwrap());

        let set = &sets[0];
        assert_eq!(set.kinds, [0x16, 0x17, 0x14, 0x15, 0x15, 0x80]);
        assert_eq!(set.pcs[10], 2, "two objects");
        assert_eq!(set.wds[0], 2, "two windows");
        // Objects are their windows' size: 40x16 and 200x30.
        assert_eq!(&set.objects[0][7..11], [0, 40, 0, 16]);
        assert_eq!(&set.objects[1][7..11], [0, 200, 0, 30]);
        // Object IDs 0 and 1.
        assert_eq!(&set.objects[1][..2], [0, 1]);
    }

    #[test]
    fn transparent_picture_clears() {
        let white = Rgba::new(255, 255, 255, 255);
        let mut encoder = encoder();
        encoder
            .push(0, Some(&picture(&[(0, 0, 10, 10, white)])))
            .unwrap();
        encoder.push(10, Some(&picture(&[]))).unwrap();
        let sets = parse(&encoder.finish().unwrap());
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[1].pcs[10], 0);
    }

    #[test]
    fn rejects_bad_input() {
        let mut encoder = encoder();
        let small = RgbaImage::transparent(10, 10);
        assert!(matches!(
            encoder.push(0, Some(&small)),
            Err(Error::CanvasSize { .. })
        ));
        encoder.push(100, None).unwrap();
        assert!(matches!(
            encoder.push(99, None),
            Err(Error::Timestamp { pts: 99 })
        ));
        assert!(matches!(
            encoder.push(1 << 32, None),
            Err(Error::Timestamp { .. })
        ));
    }
}
