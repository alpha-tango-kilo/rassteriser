//! PGS segments and display sets, and their byte layout.
//!
//! Every segment starts with a 13-byte header: the magic `PG`, a 90 kHz
//! presentation timestamp, a decoding timestamp, the segment type and the
//! body length, all big-endian. The decoding timestamp is always written as
//! 0, which is what Matroska and software players expect.

use std::io::Write;

use crate::{Error, Result};

/// The largest segment body, limited by the 16-bit length field.
pub const MAX_BODY_LEN: usize = u16::MAX as usize;

/// Bytes of object data in an [`Object`] fragment before its RLE data: object
/// ID, version, sequence flags, data length, width and height.
const FIRST_FRAGMENT_HEADER: usize = 11;

/// Bytes of object data in later fragments: object ID, version and sequence
/// flags.
const NEXT_FRAGMENT_HEADER: usize = 4;

/// The type byte of each segment kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SegmentType {
    /// Palette definition segment.
    Palette = 0x14,
    /// Object definition segment.
    Object = 0x15,
    /// Presentation composition segment.
    Composition = 0x16,
    /// Window definition segment.
    Window = 0x17,
    /// End of display set.
    End = 0x80,
}

/// The video frame rates a composition can declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameRate {
    /// 24000/1001 frames per second.
    Fps23_976 = 0x10,
    /// 24 frames per second.
    Fps24 = 0x20,
    /// 25 frames per second.
    Fps25 = 0x30,
    /// 30000/1001 frames per second.
    Fps29_97 = 0x40,
    /// 50 frames per second.
    Fps50 = 0x60,
    /// 60000/1001 frames per second.
    Fps59_94 = 0x70,
}

impl FrameRate {
    const ALL: [(Self, f64); 6] = [
        (Self::Fps23_976, 24000.0 / 1001.0),
        (Self::Fps24, 24.0),
        (Self::Fps25, 25.0),
        (Self::Fps29_97, 30000.0 / 1001.0),
        (Self::Fps50, 50.0),
        (Self::Fps59_94, 60000.0 / 1001.0),
    ];

    /// The declarable rate closest to `fps`.
    #[must_use]
    pub fn nearest(fps: f64) -> Self {
        Self::ALL
            .into_iter()
            .min_by(|(_, a), (_, b)| {
                (a - fps).abs().total_cmp(&(b - fps).abs())
            })
            .map(|(rate, _)| rate)
            .expect("FrameRate::ALL is not empty")
    }

    /// The rate in frames per second.
    #[must_use]
    pub fn fps(self) -> f64 {
        Self::ALL
            .into_iter()
            .find(|&(rate, _)| rate == self)
            .map(|(_, fps)| fps)
            .expect("every FrameRate is in FrameRate::ALL")
    }
}

/// How a composition relates to the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CompositionState {
    /// An update within the current epoch, relying on earlier display sets.
    Normal = 0x00,
    /// A refresh that repeats everything needed to show the current state,
    /// so decoding can start here.
    AcquisitionPoint = 0x40,
    /// The start of a new epoch: the decoder discards everything it held.
    EpochStart = 0x80,
}

/// An object placed on screen by a [`Composition`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompositionObject {
    /// The object to show.
    pub object_id: u16,
    /// The window the object is shown in.
    pub window_id: u8,
    /// Horizontal position of the object's top-left corner.
    pub x: u16,
    /// Vertical position of the object's top-left corner.
    pub y: u16,
}

/// A presentation composition segment: what is on screen from this display
/// set's timestamp onwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Composition {
    /// Video width in pixels.
    pub width: u16,
    /// Video height in pixels.
    pub height: u16,
    /// Video frame rate.
    pub frame_rate: FrameRate,
    /// Incremented for every display set.
    pub number: u16,
    /// How this composition relates to earlier ones.
    pub state: CompositionState,
    /// Set when the display set only changes the palette.
    pub palette_update: bool,
    /// The palette the objects are drawn with.
    pub palette_id: u8,
    /// The objects on screen; empty to clear the screen. At most two.
    pub objects: Vec<CompositionObject>,
}

impl Composition {
    fn body(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(11 + 8 * self.objects.len());
        body.extend_from_slice(&self.width.to_be_bytes());
        body.extend_from_slice(&self.height.to_be_bytes());
        body.push(self.frame_rate as u8);
        body.extend_from_slice(&self.number.to_be_bytes());
        body.push(self.state as u8);
        body.push(if self.palette_update { 0x80 } else { 0 });
        body.push(self.palette_id);
        body.push(count_u8(self.objects.len()));
        for object in &self.objects {
            body.extend_from_slice(&object.object_id.to_be_bytes());
            body.push(object.window_id);
            // Not cropped.
            body.push(0);
            body.extend_from_slice(&object.x.to_be_bytes());
            body.extend_from_slice(&object.y.to_be_bytes());
        }
        body
    }
}

/// A screen region that objects are drawn into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    /// Window ID, referenced by [`CompositionObject::window_id`].
    pub id: u8,
    /// Horizontal position of the top-left corner.
    pub x: u16,
    /// Vertical position of the top-left corner.
    pub y: u16,
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
}

fn windows_body(windows: &[Window]) -> Vec<u8> {
    let mut body = Vec::with_capacity(1 + 9 * windows.len());
    body.push(count_u8(windows.len()));
    for window in windows {
        body.push(window.id);
        body.extend_from_slice(&window.x.to_be_bytes());
        body.extend_from_slice(&window.y.to_be_bytes());
        body.extend_from_slice(&window.width.to_be_bytes());
        body.extend_from_slice(&window.height.to_be_bytes());
    }
    body
}

/// One palette entry, in limited-range YCbCr with alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaletteEntry {
    /// Luma.
    pub y: u8,
    /// Red-difference chroma.
    pub cr: u8,
    /// Blue-difference chroma.
    pub cb: u8,
    /// Opacity: 0 is transparent, 255 opaque.
    pub alpha: u8,
}

/// A palette definition segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Palette ID, referenced by [`Composition::palette_id`].
    pub id: u8,
    /// Incremented each time this palette ID is redefined within an epoch.
    pub version: u8,
    /// The entries, defining indices `0..entries.len()`. At most 256.
    pub entries: Vec<PaletteEntry>,
}

impl Palette {
    fn body(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(2 + 5 * self.entries.len());
        body.push(self.id);
        body.push(self.version);
        for (index, entry) in (0..=u8::MAX).zip(&self.entries) {
            body.extend_from_slice(&[
                index,
                entry.y,
                entry.cr,
                entry.cb,
                entry.alpha,
            ]);
        }
        body
    }
}

/// A bitmap, run-length encoded with [`crate::rle::encode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    /// Object ID, referenced by [`CompositionObject::object_id`].
    pub id: u16,
    /// Incremented each time this object ID is redefined within an epoch.
    pub version: u8,
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
    /// Run-length encoded palette indices.
    pub rle: Vec<u8>,
}

impl Object {
    /// The bodies of the object definition segments carrying this object,
    /// split so none exceeds [`MAX_BODY_LEN`].
    fn bodies(&self) -> Result<Vec<Vec<u8>>> {
        // The length field counts the width and height too.
        let data_len = self.rle.len() + 4;
        if data_len > 0xFF_FFFF {
            return Err(Error::ObjectDataTooLong {
                len: self.rle.len(),
            });
        }

        let mut bodies = Vec::new();
        let mut rest = self.rle.as_slice();
        loop {
            let first = bodies.is_empty();
            let header = if first {
                FIRST_FRAGMENT_HEADER
            } else {
                NEXT_FRAGMENT_HEADER
            };
            let (chunk, after) =
                rest.split_at(rest.len().min(MAX_BODY_LEN - header));
            let last = after.is_empty();

            let mut body = Vec::with_capacity(header + chunk.len());
            body.extend_from_slice(&self.id.to_be_bytes());
            body.push(self.version);
            body.push(
                if first { 0x80 } else { 0 } | if last { 0x40 } else { 0 },
            );
            if first {
                body.extend_from_slice(&u32_be(data_len)[1..]);
                body.extend_from_slice(&self.width.to_be_bytes());
                body.extend_from_slice(&self.height.to_be_bytes());
            }
            body.extend_from_slice(chunk);
            bodies.push(body);

            if last {
                return Ok(bodies);
            }
            rest = after;
        }
    }
}

/// Everything shown from one presentation timestamp: a composition, its
/// windows, an optional palette and any new objects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplaySet {
    /// Presentation timestamp in 90 kHz ticks.
    pub pts: u32,
    /// What is on screen.
    pub composition: Composition,
    /// The windows of the current epoch.
    pub windows: Vec<Window>,
    /// A palette to define, if any.
    pub palette: Option<Palette>,
    /// Objects to define.
    pub objects: Vec<Object>,
}

impl DisplaySet {
    /// Write the display set's segments, ending with an END segment.
    ///
    /// # Errors
    ///
    /// [`Error::ObjectDataTooLong`] if an object can't be described, or
    /// [`Error::Io`] if writing fails.
    pub fn write_to(&self, out: &mut impl Write) -> Result<()> {
        let pts = self.pts;
        write_segment(
            out,
            pts,
            SegmentType::Composition,
            &self.composition.body(),
        )?;
        write_segment(
            out,
            pts,
            SegmentType::Window,
            &windows_body(&self.windows),
        )?;
        if let Some(palette) = &self.palette {
            write_segment(out, pts, SegmentType::Palette, &palette.body())?;
        }
        for object in &self.objects {
            for body in object.bodies()? {
                write_segment(out, pts, SegmentType::Object, &body)?;
            }
        }
        write_segment(out, pts, SegmentType::End, &[])
    }
}

/// Write one segment: the 13-byte header followed by `body`.
fn write_segment(
    out: &mut impl Write,
    pts: u32,
    kind: SegmentType,
    body: &[u8],
) -> Result<()> {
    let len = u16::try_from(body.len())
        .expect("segment bodies are split to fit the length field");
    let mut header = [0; 13];
    header[..2].copy_from_slice(b"PG");
    header[2..6].copy_from_slice(&pts.to_be_bytes());
    // header[6..10] is the decoding timestamp, left at 0.
    header[10] = kind as u8;
    header[11..].copy_from_slice(&len.to_be_bytes());
    out.write_all(&header)?;
    out.write_all(body)?;
    Ok(())
}

fn count_u8(count: usize) -> u8 {
    u8::try_from(count).expect("segment item counts fit in a byte")
}

fn u32_be(value: usize) -> [u8; 4] {
    u32::try_from(value)
        .expect("checked to fit in 24 bits")
        .to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rle;

    /// Split a stream into `(pts, type, body)` segments.
    fn segments(mut data: &[u8]) -> Vec<(u32, u8, Vec<u8>)> {
        let mut out = Vec::new();
        while !data.is_empty() {
            assert_eq!(&data[..2], b"PG");
            let pts = u32::from_be_bytes(data[2..6].try_into().unwrap());
            assert_eq!(&data[6..10], &[0; 4], "DTS should be 0");
            let len = usize::from(u16::from_be_bytes([data[11], data[12]]));
            out.push((pts, data[10], data[13..13 + len].to_vec()));
            data = &data[13 + len..];
        }
        out
    }

    fn sample(rle: Vec<u8>, width: u16, height: u16) -> DisplaySet {
        DisplaySet {
            pts: 90_000,
            composition: Composition {
                width: 1920,
                height: 1080,
                frame_rate: FrameRate::Fps23_976,
                number: 3,
                state: CompositionState::EpochStart,
                palette_update: false,
                palette_id: 0,
                objects: vec![CompositionObject {
                    object_id: 0,
                    window_id: 0,
                    x: 100,
                    y: 900,
                }],
            },
            windows: vec![Window {
                id: 0,
                x: 100,
                y: 900,
                width,
                height,
            }],
            palette: Some(Palette {
                id: 0,
                version: 0,
                entries: vec![PaletteEntry::default(), PaletteEntry {
                    y: 235,
                    cr: 128,
                    cb: 128,
                    alpha: 255,
                }],
            }),
            objects: vec![Object {
                id: 0,
                version: 0,
                width,
                height,
                rle,
            }],
        }
    }

    #[test]
    fn display_set_bytes() {
        let rle = rle::encode(&[0, 1], 2, 1).unwrap();
        let mut out = Vec::new();
        sample(rle.clone(), 2, 1).write_to(&mut out).unwrap();

        let segments = segments(&out);
        let kinds: Vec<u8> = segments.iter().map(|s| s.1).collect();
        assert_eq!(kinds, [0x16, 0x17, 0x14, 0x15, 0x80]);
        assert!(segments.iter().all(|s| s.0 == 90_000));

        #[rustfmt::skip]
        let expected_pcs = [
            0x07, 0x80, 0x04, 0x38, // 1920x1080
            0x10,                   // 23.976 fps
            0x00, 0x03,             // composition number
            0x80,                   // epoch start
            0x00, 0x00,             // no palette update, palette 0
            0x01,                   // one object
            0x00, 0x00, 0x00, 0x00, // object 0, window 0, not cropped
            0x00, 0x64, 0x03, 0x84, // at (100, 900)
        ];
        assert_eq!(segments[0].2, expected_pcs);
        assert_eq!(segments[1].2, [1, 0, 0, 100, 3, 132, 0, 2, 0, 1]);
        assert_eq!(segments[2].2, [0, 0, 0, 0, 0, 0, 0, 1, 235, 128, 128, 255]);

        #[rustfmt::skip]
        let expected_ods = [
            0x00, 0x00, 0x00, // object 0, version 0
            0xC0,             // first and last fragment
            0x00, 0x00, 0x09, // RLE length + 4
            0x00, 0x02, 0x00, 0x01, // 2x1
            0x00, 0x01, 0x01, 0x00, 0x00, // RLE: one 0, one 1, end of line
        ];
        assert_eq!(rle, expected_ods[11..]);
        assert_eq!(segments[3].2, expected_ods);
        assert!(segments[4].2.is_empty());
    }

    #[test]
    fn large_objects_are_fragmented() {
        let (width, height) = (1000, 400);
        let noise: Vec<u8> = (0..width * height)
            .map(|i: u32| (i.wrapping_mul(2_654_435_761) >> 25) as u8 | 1)
            .collect();
        let rle = rle::encode(&noise, width as usize, height as usize).unwrap();
        assert!(rle.len() > 2 * MAX_BODY_LEN);

        let mut out = Vec::new();
        sample(rle.clone(), width as u16, height as u16)
            .write_to(&mut out)
            .unwrap();
        let fragments: Vec<Vec<u8>> = segments(&out)
            .into_iter()
            .filter(|s| s.1 == SegmentType::Object as u8)
            .map(|s| s.2)
            .collect();
        assert!(fragments.len() >= 3);

        let flags: Vec<u8> = fragments.iter().map(|f| f[3]).collect();
        assert_eq!(flags[0], 0x80);
        assert!(flags[1..flags.len() - 1].iter().all(|&f| f == 0));
        assert_eq!(flags[flags.len() - 1], 0x40);
        assert!(fragments.iter().all(|f| f.len() <= MAX_BODY_LEN));

        let declared = u32::from_be_bytes([
            0,
            fragments[0][4],
            fragments[0][5],
            fragments[0][6],
        ]);
        assert_eq!(declared as usize, rle.len() + 4);

        let mut joined = fragments[0][FIRST_FRAGMENT_HEADER..].to_vec();
        for fragment in &fragments[1..] {
            joined.extend_from_slice(&fragment[NEXT_FRAGMENT_HEADER..]);
        }
        assert_eq!(joined, rle);
        let decoded = rle::tests::decode(&joined, height as usize);
        assert_eq!(decoded.concat(), noise);
    }

    #[test]
    fn nearest_frame_rate() {
        assert_eq!(FrameRate::nearest(23.976), FrameRate::Fps23_976);
        assert_eq!(FrameRate::nearest(24.0), FrameRate::Fps24);
        assert_eq!(FrameRate::nearest(29.97), FrameRate::Fps29_97);
        assert_eq!(FrameRate::nearest(30.0), FrameRate::Fps29_97);
        assert_eq!(FrameRate::nearest(60.0), FrameRate::Fps59_94);
        assert!((FrameRate::Fps25.fps() - 25.0).abs() < f64::EPSILON);
    }
}
