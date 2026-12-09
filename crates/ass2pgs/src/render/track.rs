//! A subtitle track parsed by libass.

use std::{marker::PhantomData, ptr::NonNull, slice};

use libass_sys as sys;
use pgs_encoder::ColorMatrix;

use super::{Library, library::c_len};
use crate::{Error, Result};

/// An ASS script, fed in the pieces Matroska stores it in.
#[derive(Debug)]
pub struct Track<'lib> {
    raw: NonNull<sys::ASS_Track>,
    _library: PhantomData<&'lib Library>,
}

/// When an event is on screen: from `start_ms` until just before
/// `start_ms + duration_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventSpan {
    /// The start, in milliseconds.
    pub start_ms: i64,
    /// How long it lasts, in milliseconds.
    pub duration_ms: i64,
}

impl<'lib> Track<'lib> {
    /// Create an empty track.
    ///
    /// # Errors
    ///
    /// [`Error::LibassInit`] if libass can't allocate it.
    pub fn new(library: &'lib Library) -> Result<Self> {
        // SAFETY: the library is live, and outlives the track via 'lib.
        let raw = NonNull::new(unsafe { sys::ass_new_track(library.as_ptr()) })
            .ok_or(Error::LibassInit { what: "track" })?;
        Ok(Self {
            raw,
            _library: PhantomData,
        })
    }

    /// Parse the script header: the Matroska track's CodecPrivate.
    ///
    /// # Errors
    ///
    /// [`Error::LibassInputTooLarge`] if it is 2 GiB or more.
    pub fn process_codec_private(&mut self, header: &[u8]) -> Result<()> {
        let size = c_len("script header", header)?;
        // SAFETY: the track is live and `header` holds `size` bytes, which
        // libass only reads.
        unsafe {
            sys::ass_process_codec_private(
                self.raw.as_ptr(),
                header.as_ptr().cast(),
                size,
            );
        }
        Ok(())
    }

    /// Add one event from a Matroska block. The block holds the event line
    /// without its timing: `ReadOrder, Layer, Style, Name, MarginL, MarginR,
    /// MarginV, Effect, Text`. libass drops a block whose ReadOrder it has
    /// already seen.
    ///
    /// # Errors
    ///
    /// [`Error::LibassInputTooLarge`] if it is 2 GiB or more.
    pub fn process_chunk(
        &mut self,
        data: &[u8],
        start_ms: i64,
        duration_ms: i64,
    ) -> Result<()> {
        let size = c_len("subtitle block", data)?;
        // SAFETY: the track is live and `data` holds `size` bytes, which
        // libass only reads.
        unsafe {
            sys::ass_process_chunk(
                self.raw.as_ptr(),
                data.as_ptr().cast(),
                size,
                start_ms,
                duration_ms,
            );
        }
        Ok(())
    }

    /// When each event is shown, in the order they were added.
    #[must_use]
    pub fn events(&self) -> Vec<EventSpan> {
        let track = self.raw();
        let count = usize::try_from(track.n_events).unwrap_or(0);
        if count == 0 || track.events.is_null() {
            return Vec::new();
        }
        // SAFETY: libass keeps `n_events` initialised events at `events`,
        // and `&self` stops them changing while the slice is alive.
        let events = unsafe { slice::from_raw_parts(track.events, count) };
        events
            .iter()
            .map(|event| EventSpan {
                start_ms: event.Start,
                duration_ms: event.Duration,
            })
            .collect()
    }

    /// The matrix named by the script's `YCbCr Matrix` header.
    ///
    /// VSFilter converted subtitle colours to YCbCr with this matrix,
    /// whatever the video used, and scripts are authored to look right that
    /// way. `None` when the header is missing, says `None`, or names a
    /// matrix PGS players don't use. Full-range (`PC.*`) values map to the
    /// same matrix, since PGS palettes are always limited range.
    #[must_use]
    pub fn color_matrix(&self) -> Option<ColorMatrix> {
        match self.raw().YCbCrMatrix {
            sys::ASS_YCbCrMatrix::YCBCR_BT601_TV
            | sys::ASS_YCbCrMatrix::YCBCR_BT601_PC => Some(ColorMatrix::Bt601),
            sys::ASS_YCbCrMatrix::YCBCR_BT709_TV
            | sys::ASS_YCbCrMatrix::YCBCR_BT709_PC => Some(ColorMatrix::Bt709),
            _ => None,
        }
    }

    /// The raw handle, for rendering.
    pub(super) fn as_ptr(&mut self) -> *mut sys::ASS_Track {
        self.raw.as_ptr()
    }

    fn raw(&self) -> &sys::ASS_Track {
        // SAFETY: the track is live, and libass only changes it through
        // calls that take `&mut self`.
        unsafe { self.raw.as_ref() }
    }
}

impl Drop for Track<'_> {
    fn drop(&mut self) {
        // SAFETY: the track is live and nothing else frees it.
        unsafe { sys::ass_free_track(self.raw.as_ptr()) }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const HEADER: &str = "[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360
{matrix}
[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
                          OutlineColour, BackColour, Bold, Italic, Underline, \
                          StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
                          BorderStyle, Outline, Shadow, Alignment, MarginL, \
                          MarginR, MarginV, Encoding
Style: Default,sans-serif,40,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,\
                          0,100,100,0,0,1,2,0,2,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
";

    /// A track parsed from [`HEADER`] with `matrix` as its matrix line.
    pub(in crate::render) fn track<'lib>(
        library: &'lib Library,
        matrix: &str,
    ) -> Track<'lib> {
        let mut track = Track::new(library).unwrap();
        track
            .process_codec_private(
                HEADER.replace("{matrix}", matrix).as_bytes(),
            )
            .unwrap();
        track
    }

    #[test]
    fn events() {
        let library = Library::new().unwrap();
        let mut track = track(&library, "");
        assert!(track.events().is_empty());
        track
            .process_chunk(b"0,0,Default,,0,0,0,,Hello", 1000, 2000)
            .unwrap();
        track
            .process_chunk(b"1,0,Default,,0,0,0,,World", 500, 250)
            .unwrap();
        // The same ReadOrder again, as after a seek: ignored.
        track
            .process_chunk(b"0,0,Default,,0,0,0,,Hello", 1000, 2000)
            .unwrap();
        assert_eq!(track.events(), [
            EventSpan {
                start_ms: 1000,
                duration_ms: 2000
            },
            EventSpan {
                start_ms: 500,
                duration_ms: 250
            },
        ]);
    }

    #[test]
    fn color_matrix() {
        let library = Library::new().unwrap();
        let cases = [
            ("", None),
            ("YCbCr Matrix: None", None),
            ("YCbCr Matrix: TV.601", Some(ColorMatrix::Bt601)),
            ("YCbCr Matrix: PC.601", Some(ColorMatrix::Bt601)),
            ("YCbCr Matrix: TV.709", Some(ColorMatrix::Bt709)),
            ("YCbCr Matrix: TV.FCC", None),
        ];
        for (line, expected) in cases {
            assert_eq!(
                track(&library, line).color_matrix(),
                expected,
                "{line}"
            );
        }
    }
}
