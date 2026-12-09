//! Choosing the screen regions (windows) a picture is encoded in.
//!
//! PGS shows at most two objects at once, each in its own window, and
//! windows may not overlap. Cropping to the visible content keeps the stream
//! small. When the content is two separate blocks stacked vertically, such as
//! a sign at the top and dialogue at the bottom, two windows avoid encoding
//! the empty space between them.

use crate::image::RgbaImage;

/// The smallest width or height of a window. Smaller objects are not
/// reliably displayed by hardware decoders.
pub const MIN_SIZE: usize = 8;

/// Split into two windows only if that saves at least this fraction of the
/// single window's area.
const SPLIT_SAVING: f64 = 0.25;

/// A rectangle on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    /// Left edge.
    pub x: usize,
    /// Top edge.
    pub y: usize,
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
}

impl Rect {
    fn area(self) -> usize {
        self.width * self.height
    }

    fn bottom(self) -> usize {
        self.y + self.height
    }

    /// Grow to at least [`MIN_SIZE`] in each direction, staying inside a
    /// `canvas_width`×`canvas_height` canvas.
    fn at_least_min_size(
        self,
        canvas_width: usize,
        canvas_height: usize,
    ) -> Self {
        let (x, width) = grow(self.x, self.width, canvas_width);
        let (y, height) = grow(self.y, self.height, canvas_height);
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Grow the span `start..start + len` to [`MIN_SIZE`] around its centre,
/// shifted to stay within `0..limit`.
fn grow(start: usize, len: usize, limit: usize) -> (usize, usize) {
    let target = MIN_SIZE.min(limit);
    if len >= target {
        return (start, len);
    }
    let start = start.saturating_sub((target - len) / 2).min(limit - target);
    (start, target)
}

/// The windows to encode `image` in: none if it is fully transparent,
/// otherwise one or two non-overlapping rectangles covering every visible
/// pixel.
#[must_use]
pub fn regions(image: &RgbaImage) -> Vec<Rect> {
    let rows = row_extents(image);
    let Some(first) = rows.iter().position(Option::is_some) else {
        return Vec::new();
    };
    let last = rows.iter().rposition(Option::is_some).unwrap_or(first);
    let rows = &rows[first..=last];

    let whole = bounding(rows, first);
    let mut chosen = vec![whole];
    let mut best_area = whole.area() as f64 * (1.0 - SPLIT_SAVING);

    // Prefix and suffix column extents, so each split point is O(1).
    let prefix = running_extents(rows.iter());
    let mut suffix = running_extents(rows.iter().rev());
    suffix.reverse();

    for gap_start in 1..rows.len() {
        // Only split at the first empty row after content.
        if rows[gap_start].is_some() || rows[gap_start - 1].is_none() {
            continue;
        }
        let gap_end = (gap_start..rows.len())
            .find(|&row| rows[row].is_some())
            .expect("the last row has content");
        let top = rect(first, first + gap_start, prefix[gap_start - 1]);
        let bottom = rect(first + gap_end, first + rows.len(), suffix[gap_end]);
        let area = (top.area() + bottom.area()) as f64;
        if area <= best_area {
            best_area = area;
            chosen = vec![top, bottom];
        }
    }

    let grown: Vec<Rect> = chosen
        .iter()
        .map(|r| r.at_least_min_size(image.width, image.height))
        .collect();
    match grown.as_slice() {
        [top, bottom] if top.bottom() > bottom.y => {
            vec![whole.at_least_min_size(image.width, image.height)]
        },
        _ => grown,
    }
}

/// The leftmost and rightmost visible column of each row, if any.
fn row_extents(image: &RgbaImage) -> Vec<Option<(usize, usize)>> {
    if image.width == 0 {
        return Vec::new();
    }
    image
        .pixels
        .chunks_exact(image.width)
        .map(|row| {
            let left = row.iter().position(|p| p.a != 0)?;
            let right = row.iter().rposition(|p| p.a != 0)?;
            Some((left, right))
        })
        .collect()
}

/// For each position, the combined column extent of every row up to it.
fn running_extents<'a>(
    rows: impl Iterator<Item = &'a Option<(usize, usize)>>,
) -> Vec<Option<(usize, usize)>> {
    rows.scan(None, |acc: &mut Option<(usize, usize)>, row| {
        *acc = merge(*acc, *row);
        Some(*acc)
    })
    .collect()
}

fn merge(
    a: Option<(usize, usize)>,
    b: Option<(usize, usize)>,
) -> Option<(usize, usize)> {
    match (a, b) {
        (Some((l1, r1)), Some((l2, r2))) => Some((l1.min(l2), r1.max(r2))),
        (a, b) => a.or(b),
    }
}

fn bounding(rows: &[Option<(usize, usize)>], first: usize) -> Rect {
    let columns = rows.iter().copied().reduce(merge).flatten();
    rect(first, first + rows.len(), columns)
}

fn rect(top: usize, bottom: usize, columns: Option<(usize, usize)>) -> Rect {
    let (left, right) = columns.expect("rectangles are built around content");
    Rect {
        x: left,
        y: top,
        width: right - left + 1,
        height: bottom - top,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Rgba;

    fn canvas(width: usize, height: usize, boxes: &[Rect]) -> RgbaImage {
        let mut image = RgbaImage::transparent(width, height);
        for b in boxes {
            for y in b.y..b.bottom() {
                for x in b.x..b.x + b.width {
                    image.pixels[y * width + x] = Rgba::new(255, 255, 255, 255);
                }
            }
        }
        image
    }

    fn r(x: usize, y: usize, width: usize, height: usize) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn empty_image_has_no_regions() {
        assert!(regions(&canvas(64, 64, &[])).is_empty());
    }

    #[test]
    fn single_block_is_cropped() {
        let block = r(10, 20, 30, 12);
        assert_eq!(regions(&canvas(100, 100, &[block])), [block]);
    }

    #[test]
    fn top_and_bottom_blocks_are_split() {
        let top = r(40, 5, 20, 10);
        let bottom = r(10, 80, 80, 15);
        assert_eq!(regions(&canvas(100, 100, &[top, bottom])), [top, bottom]);
    }

    #[test]
    fn close_blocks_stay_together() {
        // The gap saves too little area to be worth a second window.
        let a = r(10, 10, 80, 10);
        let b = r(10, 22, 80, 10);
        assert_eq!(regions(&canvas(100, 100, &[a, b])), [r(10, 10, 80, 22)]);
    }

    #[test]
    fn best_of_several_gaps_is_chosen() {
        let a = r(0, 0, 100, 10);
        let b = r(0, 14, 100, 10);
        let c = r(45, 90, 10, 10);
        assert_eq!(regions(&canvas(100, 100, &[a, b, c])), [
            r(0, 0, 100, 24),
            c
        ]);
    }

    #[test]
    fn tiny_content_is_grown_within_the_canvas() {
        assert_eq!(regions(&canvas(100, 100, &[r(50, 50, 2, 1)])), [r(
            47, 47, 8, 8
        )]);
        assert_eq!(regions(&canvas(100, 100, &[r(99, 99, 1, 1)])), [r(
            92, 92, 8, 8
        )]);
    }

    #[test]
    fn grown_regions_never_overlap() {
        // Two thin lines 3 rows apart: growing both to 8 rows would overlap,
        // so they share one window.
        let a = r(0, 10, 100, 1);
        let b = r(0, 14, 100, 1);
        assert_eq!(regions(&canvas(100, 100, &[a, b])), [r(0, 9, 100, 8)]);
    }
}
