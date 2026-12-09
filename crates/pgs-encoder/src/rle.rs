//! The run-length encoding used for PGS object bitmaps.
//!
//! Pixels are palette indices. Each line is a sequence of codes, ended by
//! `00 00`:
//!
//! | Bytes | Meaning |
//! |---|---|
//! | `CC` | One pixel of colour `CC` (not 0) |
//! | `00 0L` | `L` (1–63) pixels of colour 0 |
//! | `00 01LL LL` | `L` (64–16383) pixels of colour 0 |
//! | `00 10LL CC` | `L` (3–63) pixels of colour `CC` |
//! | `00 11LL LL CC` | `L` (64–16383) pixels of colour `CC` |
//!
//! Colour 0 has the cheapest codes, so encoders should give it to the most
//! common colour, normally full transparency.

use crate::{Error, Result};

/// The longest run a single code can describe.
const MAX_RUN: usize = 0x3FFF;

/// The largest width or height PGS allows for an object.
pub const MAX_DIMENSION: usize = 4096;

/// Run-length encode a `width`×`height` bitmap of palette indices, stored row
/// by row.
///
/// # Errors
///
/// [`Error::ObjectSize`] if either dimension is 0 or above
/// [`MAX_DIMENSION`].
///
/// # Panics
///
/// If `pixels.len()` is not `width * height`.
pub fn encode(pixels: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    if !(1..=MAX_DIMENSION).contains(&width)
        || !(1..=MAX_DIMENSION).contains(&height)
    {
        return Err(Error::ObjectSize { width, height });
    }
    assert_eq!(
        pixels.len(),
        width * height,
        "bitmap length does not match its dimensions"
    );

    let mut out = Vec::with_capacity(pixels.len() / 4);
    for line in pixels.chunks_exact(width) {
        let mut rest = line;
        while let Some(&colour) = rest.first() {
            let run = rest
                .iter()
                .take(MAX_RUN)
                .take_while(|&&pixel| pixel == colour)
                .count();
            push_run(&mut out, colour, run);
            rest = &rest[run..];
        }
        out.extend_from_slice(&[0, 0]);
    }
    Ok(out)
}

/// Append the code for `run` (1–[`MAX_RUN`]) pixels of `colour`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "run is at most MAX_RUN, so it fits in 14 bits"
)]
fn push_run(out: &mut Vec<u8>, colour: u8, run: usize) {
    debug_assert!((1..=MAX_RUN).contains(&run));
    let high = (run >> 8) as u8;
    let low = run as u8;
    match (colour, run) {
        (0, 1..=63) => out.extend_from_slice(&[0, low]),
        (0, _) => out.extend_from_slice(&[0, 0x40 | high, low]),
        (_, 1) => out.push(colour),
        (_, 2) => out.extend_from_slice(&[colour, colour]),
        (_, 3..=63) => out.extend_from_slice(&[0, 0x80 | low, colour]),
        (..) => out.extend_from_slice(&[0, 0xC0 | high, low, colour]),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Decode PGS RLE data back into `height` lines of palette indices.
    pub(crate) fn decode(data: &[u8], height: usize) -> Vec<Vec<u8>> {
        let mut lines = vec![Vec::new()];
        let mut bytes = data.iter().copied();
        while let Some(byte) = bytes.next() {
            if byte != 0 {
                lines.last_mut().unwrap().push(byte);
                continue;
            }
            let flags = bytes.next().unwrap();
            if flags == 0 {
                lines.push(Vec::new());
                continue;
            }
            let mut run = usize::from(flags & 0x3F);
            if flags & 0x40 != 0 {
                run = run << 8 | usize::from(bytes.next().unwrap());
            }
            let colour = if flags & 0x80 != 0 {
                bytes.next().unwrap()
            } else {
                0
            };
            lines
                .last_mut()
                .unwrap()
                .extend(std::iter::repeat_n(colour, run));
        }
        assert_eq!(lines.pop(), Some(Vec::new()), "missing end of line");
        assert_eq!(lines.len(), height);
        lines
    }

    fn round_trip(pixels: &[u8], width: usize, height: usize) {
        let encoded = encode(pixels, width, height).unwrap();
        let decoded = decode(&encoded, height);
        let expected: Vec<Vec<u8>> =
            pixels.chunks_exact(width).map(<[u8]>::to_vec).collect();
        assert_eq!(decoded, expected);
    }

    #[test]
    fn codes_for_each_run_kind() {
        let cases: &[(&[u8], &[u8])] = &[
            (&[7], &[7, 0, 0]),
            (&[7, 7], &[7, 7, 0, 0]),
            (&[7; 3], &[0, 0x83, 7, 0, 0]),
            (&[7; 63], &[0, 0xBF, 7, 0, 0]),
            (&[7; 64], &[0, 0xC0, 64, 7, 0, 0]),
            (&[0], &[0, 1, 0, 0]),
            (&[0; 63], &[0, 63, 0, 0]),
            (&[0; 64], &[0, 0x40, 64, 0, 0]),
            (&[0, 0, 5], &[0, 2, 5, 0, 0]),
        ];
        for &(pixels, expected) in cases {
            let encoded = encode(pixels, pixels.len(), 1).unwrap();
            assert_eq!(encoded, expected, "pixels {pixels:?}");
        }
    }

    #[test]
    fn longest_single_code() {
        let width = MAX_DIMENSION;
        let encoded = encode(&vec![9; width], width, 1).unwrap();
        assert_eq!(encoded, [0, 0xD0, 0x00, 9, 0, 0]);
    }

    #[test]
    fn round_trips() {
        round_trip(&[1], 1, 1);
        round_trip(&[0, 1, 2, 3], 1, 4);
        round_trip(&[0, 0, 1, 1, 1, 2, 0, 0, 0, 3], 5, 2);

        let mut pixels = vec![0; 4096 * 3];
        pixels[4096..4096 + 300].fill(4);
        pixels[3 * 4096 - 1] = 200;
        round_trip(&pixels, 4096, 3);

        let noise: Vec<u8> = (0..97 * 13)
            .map(|i: u32| (i.wrapping_mul(2_654_435_761) >> 29) as u8)
            .collect();
        round_trip(&noise, 97, 13);
    }

    #[test]
    fn rejects_bad_dimensions() {
        assert!(matches!(encode(&[], 0, 0), Err(Error::ObjectSize { .. })));
        assert!(matches!(
            encode(&vec![0; 4097], 4097, 1),
            Err(Error::ObjectSize { .. })
        ));
    }
}
