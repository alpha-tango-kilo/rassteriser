//! A subtitle track parsed by libass.

use std::{
    borrow::Cow,
    collections::BTreeSet,
    ffi::{CStr, c_char},
    marker::PhantomData,
    ptr::NonNull,
    slice,
};

use libass_sys as sys;
use pgs_encoder::ColorMatrix;

use super::{Library, library::c_len};
use crate::{Error, Result, fonts};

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
        // SAFETY: libass keeps `n_events` initialised events at `events`,
        // and `&self` stops them changing while the slice is alive.
        let events = unsafe { raw_slice(track.events, track.n_events) };
        events
            .iter()
            .map(|event| EventSpan {
                start_ms: event.Start,
                duration_ms: event.Duration,
            })
            .collect()
    }

    /// Every font the script asks for, by [`fonts::normalise`]d name: the
    /// font of each style, and each font an event's `\fn` tag switches to.
    ///
    /// This includes Arial, the font of the fallback style libass adds to
    /// every script for events whose style is missing. A font a script asks
    /// for may itself be missing, in which case libass picks another.
    #[must_use]
    pub fn font_names(&self) -> BTreeSet<String> {
        let track = self.raw();
        // SAFETY: libass keeps `n_styles` initialised styles at `styles`,
        // and `&self` stops them changing while the slice is alive.
        let styles = unsafe { raw_slice(track.styles, track.n_styles) };
        // SAFETY: as for the styles.
        let events = unsafe { raw_slice(track.events, track.n_events) };
        let style_fonts = styles.iter().filter_map(|style| {
            // SAFETY: libass keeps each style's font name null or a valid
            // string while the style lives.
            unsafe { c_string(style.FontName) }
        });
        let mut names: BTreeSet<_> =
            style_fonts.map(|name| fonts::normalise(&name)).collect();
        for event in events {
            // SAFETY: as for the style's font name.
            if let Some(text) = unsafe { c_string(event.Text) } {
                names.extend(
                    fonts::override_fonts(&text)
                        .into_iter()
                        .map(fonts::normalise),
                );
            }
        }
        names.retain(|name| !name.is_empty());
        names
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

/// The `count` items at `items`, or none if it is null.
///
/// # Safety
///
/// Unless `items` is null or `count` isn't positive, `items` must point to
/// `count` initialised items that stay unchanged for `'a`.
unsafe fn raw_slice<'a, T>(items: *const T, count: i32) -> &'a [T] {
    match usize::try_from(count) {
        Ok(count) if count > 0 && !items.is_null() => {
            // SAFETY: the caller guarantees `count` items at `items`.
            unsafe { slice::from_raw_parts(items, count) }
        },
        _ => &[],
    }
}

/// A string from libass, which is UTF-8 unless the script wasn't. `None`
/// if it is null.
///
/// # Safety
///
/// Unless null, `string` must point to a null-terminated string that stays
/// unchanged for `'a`.
unsafe fn c_string<'a>(string: *const c_char) -> Option<Cow<'a, str>> {
    // SAFETY: the caller guarantees a null-terminated string.
    (!string.is_null())
        .then(|| unsafe { CStr::from_ptr(string) }.to_string_lossy())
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
    fn font_names() {
        let library = Library::new().unwrap();
        let mut track = Track::new(&library).unwrap();
        // A vertical font, and spaces around a name.
        let styles = "Style: Sign,@MS \
                      Gothic,40,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,\
                      0,0,0,100,100,0,0,1,2,0,2,10,10,10,1\nStyle: Default, \
                      Open Sans ,";
        let header = HEADER
            .replace("{matrix}", "")
            .replace("Style: Default,sans-serif,", styles);
        track.process_codec_private(header.as_bytes()).unwrap();
        track
            .process_chunk(b"0,0,Default,,0,0,0,,{\\fnComic Sans\\b1}Hi", 0, 10)
            .unwrap();
        track
            .process_chunk(
                b"1,0,Sign,,0,0,0,,{\\fs20\\fn COMIC SANS}x{\\fn}y",
                0,
                10,
            )
            .unwrap();
        track
            .process_chunk(b"2,0,Default,,0,0,0,,\\fnNotATag", 0, 10)
            .unwrap();
        assert_eq!(
            track.font_names(),
            BTreeSet::from(
                ["arial", "comic sans", "ms gothic", "open sans"]
                    .map(String::from)
            )
        );
    }

    #[test]
    fn font_names_of_ssa() {
        let library = Library::new().unwrap();
        let mut track = Track::new(&library).unwrap();
        let header = "[Script Info]
ScriptType: v4.00

[V4 Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
                      TertiaryColour, BackColour, Bold, Italic, BorderStyle, \
                      Outline, Shadow, Alignment, MarginL, MarginR, MarginV, \
                      AlphaLevel, Encoding
Style: Default,Times New \
                      Roman,20,16777215,65535,65535,0,0,0,1,2,0,2,10,10,10,0,1

[Events]
Format: Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, \
                      Text
";
        track.process_codec_private(header.as_bytes()).unwrap();
        track
            .process_chunk(b"0,0,Default,,0,0,0,,{\\fnGaramond}Hi", 0, 10)
            .unwrap();
        assert_eq!(
            track.font_names(),
            BTreeSet::from(
                ["arial", "garamond", "times new roman"].map(String::from)
            )
        );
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
