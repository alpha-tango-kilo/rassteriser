//! Finding every video frame where the rendered subtitles change.

use std::{ops::Range, time::Duration};

use pgs_encoder::RgbaImage;

use crate::render::{Renderer, Track, composite};

/// The subtitle picture from one video frame until the next [`Raster`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    /// The video frame it first appears on, counting from 0 at time 0.
    pub frame: u64,
    /// The time it was rendered at: the frame's time, rounded to the
    /// nearest millisecond as Matroska stores video timestamps.
    pub time_ms: u64,
    /// The full-frame picture, or `None` once nothing is shown.
    pub image: Option<RgbaImage>,
}

impl Raster {
    /// The presentation time in 90 kHz ticks: exactly the video frame's
    /// own timestamp, so the picture shows on that frame and not one late.
    #[must_use]
    pub fn pts(&self) -> u64 {
        self.time_ms * 90
    }
}

/// An iterator over the [`Raster`]s of a track, in order.
///
/// It renders only the frames during events, plus the frame each run of
/// events ends on, so animations such as `\fad`, `\move` and karaoke come
/// out frame-accurate. Frames where libass reports no change, or whose
/// picture matches the last raster, are skipped.
///
/// The frame grid starts at time 0, which is where Matroska video normally
/// starts.
#[derive(Debug)]
pub struct Timeline<'a, 'lib> {
    renderer: &'a mut Renderer<'lib>,
    track: &'a mut Track<'lib>,
    width: usize,
    height: usize,
    frame_duration_ns: u128,
    /// Runs of frames to render, in order and not overlapping.
    runs: std::vec::IntoIter<Range<u64>>,
    current: Range<u64>,
    /// The last picture emitted; the screen starts empty.
    last: Option<RgbaImage>,
}

impl<'a, 'lib> Timeline<'a, 'lib> {
    /// Walk `track`'s events, as drawn by `renderer` at `width`×`height`,
    /// one frame every `frame_duration`.
    ///
    /// With `range_ms`, only frames whose time falls within it are
    /// rendered. The first raster then shows whatever is on screen at its
    /// start.
    ///
    /// # Panics
    ///
    /// If `frame_duration` is zero.
    pub fn new(
        renderer: &'a mut Renderer<'lib>,
        track: &'a mut Track<'lib>,
        width: usize,
        height: usize,
        frame_duration: Duration,
        range_ms: Option<Range<u64>>,
    ) -> Self {
        let frame_duration_ns = frame_duration.as_nanos();
        assert!(frame_duration_ns > 0, "the frame duration must not be zero");
        let first_frame = |ms: i64| first_frame_at(ms, frame_duration_ns);

        // Each event's frames, plus the one it ends on to clear it.
        let mut spans = track
            .events()
            .into_iter()
            .filter(|event| event.duration_ms > 0)
            .map(|event| {
                let end = event.start_ms.saturating_add(event.duration_ms);
                first_frame(event.start_ms)..first_frame(end).saturating_add(1)
            })
            .collect::<Vec<_>>();
        spans.sort_by_key(|span| span.start);

        let limit = range_ms.map(|range| {
            let ms = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX);
            first_frame(ms(range.start))..first_frame(ms(range.end))
        });
        let mut runs: Vec<Range<u64>> = Vec::new();
        for mut span in spans {
            if let Some(limit) = &limit {
                span.start = span.start.max(limit.start);
                span.end = span.end.min(limit.end);
            }
            if span.is_empty() {
                continue;
            }
            match runs.last_mut() {
                Some(run) if span.start <= run.end => {
                    run.end = run.end.max(span.end);
                },
                _ => runs.push(span),
            }
        }

        Self {
            renderer,
            track,
            width,
            height,
            frame_duration_ns,
            runs: runs.into_iter(),
            current: 0..0,
            last: None,
        }
    }

    /// The frame's time, rounded to the nearest millisecond.
    fn time_ms(&self, frame: u64) -> u64 {
        let ns = u128::from(frame) * self.frame_duration_ns;
        let ms = (ns + 500_000) / 1_000_000;
        u64::try_from(ms).unwrap_or(u64::MAX)
    }
}

impl Iterator for Timeline<'_, '_> {
    type Item = Raster;

    fn next(&mut self) -> Option<Raster> {
        loop {
            let frame = match self.current.next() {
                Some(frame) => frame,
                None => {
                    self.current = self.runs.next()?;
                    continue;
                },
            };
            let time_ms = self.time_ms(frame);
            let now = i64::try_from(time_ms).unwrap_or(i64::MAX);
            let rendered = self.renderer.render(self.track, now);
            if !rendered.changed() {
                continue;
            }
            let image = composite(rendered.images(), self.width, self.height);
            if image == self.last {
                continue;
            }
            self.last.clone_from(&image);
            return Some(Raster {
                frame,
                time_ms,
                image,
            });
        }
    }
}

/// The first frame whose time, rounded to the nearest millisecond, is at
/// least `ms`. Players show an event from its start until just before its
/// end, comparing against those rounded times.
fn first_frame_at(ms: i64, frame_duration_ns: u128) -> u64 {
    let Ok(ms) = u128::try_from(ms) else {
        return 0;
    };
    // A time rounds to at least `ms` once it reaches `ms` - 0.5.
    let ns = (ms * 1_000_000).saturating_sub(500_000);
    let frame = ns.div_ceil(frame_duration_ns);
    u64::try_from(frame).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{Library, RendererConfig};

    const HEADER: &str = "[Script Info]
ScriptType: v4.00+
PlayResX: 320
PlayResY: 180

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
                          OutlineColour, BackColour, Bold, Italic, Underline, \
                          StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
                          BorderStyle, Outline, Shadow, Alignment, MarginL, \
                          MarginR, MarginV, Encoding
Style: Default,sans-serif,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,\
                          0,100,100,0,0,1,1,0,2,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
";

    /// 25 fps: frame k is at k * 40 ms.
    const FRAME: Duration = Duration::from_millis(40);

    /// The (frame, shown) pairs of a track made of `events`, each
    /// `(start_ms, duration_ms, text)`.
    fn rasters(
        events: &[(i64, i64, &str)],
        range_ms: Option<Range<u64>>,
    ) -> Vec<(u64, bool)> {
        let library = Library::new().unwrap();
        let mut track = Track::new(&library).unwrap();
        track.process_codec_private(HEADER.as_bytes()).unwrap();
        for (order, (start, duration, text)) in events.iter().enumerate() {
            let chunk = format!("{order},0,Default,,0,0,0,,{text}");
            track
                .process_chunk(chunk.as_bytes(), *start, *duration)
                .unwrap();
        }
        let mut renderer =
            Renderer::new(&library, &RendererConfig::new(320, 180)).unwrap();
        Timeline::new(&mut renderer, &mut track, 320, 180, FRAME, range_ms)
            .map(|raster| {
                assert_eq!(raster.time_ms, raster.frame * 40);
                assert_eq!(raster.pts(), raster.frame * 40 * 90);
                (raster.frame, raster.image.is_some())
            })
            .collect()
    }

    #[test]
    fn first_frame_rounds_up_to_the_grid() {
        let ntsc = 1_001_000_000 / 24;
        assert_eq!(first_frame_at(-5, 40_000_000), 0);
        assert_eq!(first_frame_at(0, 40_000_000), 0);
        assert_eq!(first_frame_at(40, 40_000_000), 1);
        assert_eq!(first_frame_at(41, 40_000_000), 2);
        // A whole number of nanoseconds per frame puts frame 24 at
        // 1000.99999 ms, stored as 1001 ms, and frame 23 at 959.29 ms.
        assert_eq!(first_frame_at(1000, ntsc), 24);
        assert_eq!(first_frame_at(1001, ntsc), 24);
        assert_eq!(first_frame_at(1002, ntsc), 25);
    }

    #[test]
    fn static_events_show_and_clear_once() {
        // Shown on frames 25..50; frame 50, at 2000 ms, clears it.
        assert_eq!(rasters(&[(1000, 1000, "Hello")], None), [
            (25, true),
            (50, false)
        ]);
        // Starting mid-frame: frame 26 (1040 ms) is the first at or after
        // 1001 ms.
        assert_eq!(rasters(&[(1001, 999, "Hello")], None), [
            (26, true),
            (50, false)
        ]);
    }

    #[test]
    fn back_to_back_events_change_without_a_gap() {
        let events = [(1000, 1000, "One"), (2000, 1000, "Two")];
        assert_eq!(rasters(&events, None), [
            (25, true),
            (50, true),
            (75, false)
        ]);
    }

    #[test]
    fn identical_consecutive_events_merge() {
        let events = [(1000, 1000, "Same"), (2000, 1000, "Same")];
        assert_eq!(rasters(&events, None), [(25, true), (75, false)]);
    }

    #[test]
    fn invisible_and_empty_events_produce_nothing() {
        let events = [(1000, 1000, ""), (3000, 0, "Zero length")];
        assert_eq!(rasters(&events, None), []);
    }

    #[test]
    fn fades_change_every_frame() {
        // 200 ms fade in and out over a 1 s event: frames 26..=29 and
        // 46..=49 differ, with a still picture between. Frame 25 is the
        // fade's fully transparent start, so nothing shows until 26.
        let rasters = rasters(&[(1000, 1000, r"{\fad(200,200)}Fade")], None);
        let frames =
            rasters.iter().map(|(frame, _)| *frame).collect::<Vec<_>>();
        assert_eq!(frames.first(), Some(&26));
        assert_eq!(rasters.last(), Some(&(50, false)));
        assert!(frames.contains(&26) && frames.contains(&49), "{frames:?}");
        assert!(!frames.contains(&35), "{frames:?}");
    }

    #[test]
    fn range_limits_the_frames() {
        let events = [(1000, 1000, "One"), (3000, 1000, "Two")];
        // Mid-way through the first event, until before the second ends.
        assert_eq!(rasters(&events, Some(1500..3500)), [
            (38, true),
            (50, false),
            (75, true)
        ]);
        assert_eq!(rasters(&events, Some(2100..2900)), []);
    }
}
