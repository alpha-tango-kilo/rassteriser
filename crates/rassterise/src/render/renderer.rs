//! Drawing a track at a point in time.

use std::{ffi::c_int, marker::PhantomData, ptr::NonNull, slice};

use libass_sys as sys;

use super::{Library, Track};
use crate::{Error, Result};

/// How a [`Renderer`] lays out subtitles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RendererConfig {
    /// The video's stored width in pixels, which the subtitles are drawn at.
    pub width: u16,
    /// The video's stored height in pixels.
    pub height: u16,
    /// How much wider than tall each pixel is shown. 1.0, the default,
    /// draws as VSFilter did: into the stored frame, so anamorphic video
    /// stretches the subtitles along with the picture. mpv does the same by
    /// default for ASS. Pass the video's pixel aspect ratio instead to keep
    /// glyph shapes true on screen.
    pub pixel_aspect: f64,
}

impl RendererConfig {
    /// Draw at `width`×`height` with square pixels.
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            pixel_aspect: 1.0,
        }
    }
}

/// A libass renderer.
///
/// It uses complex text shaping, and finds fonts through the library's
/// added fonts first, then the system's font provider (fontconfig), falling
/// back to `sans-serif` for fonts it can't find.
#[derive(Debug)]
pub struct Renderer<'lib> {
    raw: NonNull<sys::ASS_Renderer>,
    _library: PhantomData<&'lib Library>,
}

impl<'lib> Renderer<'lib> {
    /// Create a renderer. Add fonts to `library` before this; renderers
    /// don't see fonts added later.
    ///
    /// # Errors
    ///
    /// [`Error::LibassInit`] if libass can't allocate it.
    pub fn new(
        library: &'lib Library,
        config: &RendererConfig,
    ) -> Result<Self> {
        // SAFETY: the library is live, and outlives the renderer via 'lib.
        let raw =
            NonNull::new(unsafe { sys::ass_renderer_init(library.as_ptr()) })
                .ok_or(Error::LibassInit { what: "renderer" })?;
        let width = c_int::from(config.width);
        let height = c_int::from(config.height);
        // SAFETY: the renderer is live. A null default font and config file
        // are allowed, and the family is a NUL-terminated literal.
        unsafe {
            sys::ass_set_frame_size(raw.as_ptr(), width, height);
            sys::ass_set_storage_size(raw.as_ptr(), width, height);
            sys::ass_set_pixel_aspect(raw.as_ptr(), config.pixel_aspect);
            sys::ass_set_shaper(
                raw.as_ptr(),
                sys::ASS_ShapingLevel::ASS_SHAPING_COMPLEX,
            );
            sys::ass_set_fonts(
                raw.as_ptr(),
                std::ptr::null(),
                c"sans-serif".as_ptr(),
                sys::ASS_DefaultFontProvider::ASS_FONTPROVIDER_AUTODETECT.0
                    as c_int,
                std::ptr::null(),
                1,
            );
        }
        Ok(Self {
            raw,
            _library: PhantomData,
        })
    }

    /// Draw `track` as it looks at `now_ms`.
    ///
    /// The frame borrows both, because libass frees its images on the next
    /// render.
    pub fn render<'a>(
        &'a mut self,
        track: &'a mut Track<'_>,
        now_ms: i64,
    ) -> Frame<'a> {
        let mut change = 0;
        // SAFETY: the renderer and track are live, and come from libraries
        // that outlive them. The returned images stay valid until the next
        // render, which the frame's borrow of `self` prevents.
        let head = unsafe {
            sys::ass_render_frame(
                self.raw.as_ptr(),
                track.as_ptr(),
                now_ms,
                &raw mut change,
            )
        };
        Frame {
            head,
            changed: change != 0,
            _borrow: PhantomData,
        }
    }
}

impl Drop for Renderer<'_> {
    fn drop(&mut self) {
        // SAFETY: the renderer is live and nothing else frees it. No frame
        // can outlive it.
        unsafe { sys::ass_renderer_done(self.raw.as_ptr()) }
    }
}

/// The images libass drew for one point in time.
#[derive(Debug)]
pub struct Frame<'a> {
    head: *const sys::ASS_Image,
    changed: bool,
    _borrow: PhantomData<&'a mut ()>,
}

impl<'a> Frame<'a> {
    /// Whether the picture may differ from the previous render. When this
    /// is `false` libass guarantees it is identical; when `true` it may
    /// still turn out the same.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// The images, bottom first.
    #[must_use]
    pub fn images(&self) -> Images<'a> {
        Images {
            next: self.head,
            _borrow: PhantomData,
        }
    }
}

/// An iterator over a [`Frame`]'s images.
#[derive(Clone, Debug)]
pub struct Images<'a> {
    next: *const sys::ASS_Image,
    _borrow: PhantomData<&'a ()>,
}

impl<'a> Iterator for Images<'a> {
    type Item = ImageRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        // SAFETY: the list belongs to a frame that keeps it alive for 'a,
        // and each node is either null or a valid image.
        let image = unsafe { self.next.as_ref::<'a>() }?;
        self.next = image.next;
        let width = usize::try_from(image.w).unwrap_or(0);
        let height = usize::try_from(image.h).unwrap_or(0);
        let stride = usize::try_from(image.stride).unwrap_or(0);
        let bitmap = if width == 0 || height == 0 || image.bitmap.is_null() {
            &[][..]
        } else {
            let len = stride * (height - 1) + width;
            // SAFETY: libass allocates `stride` bytes per row for `h` rows,
            // and the last row needs only `w` of them.
            unsafe { slice::from_raw_parts(image.bitmap, len) }
        };
        Some(ImageRef {
            x: image.dst_x,
            y: image.dst_y,
            width,
            height: if bitmap.is_empty() { 0 } else { height },
            stride,
            bitmap,
            color: image.color,
        })
    }
}

/// One libass image: a coverage mask filled with a single colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageRef<'a> {
    /// The left edge in the frame.
    pub x: i32,
    /// The top edge in the frame.
    pub y: i32,
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Bytes from one row of `bitmap` to the next.
    pub stride: usize,
    /// Coverage per pixel, 0 to 255.
    pub bitmap: &'a [u8],
    /// The colour as `0xRRGGBBTT`, where `TT` is transparency: 0 is opaque.
    pub color: u32,
}

#[cfg(test)]
mod tests {
    use super::{super::track::tests::track, *};

    #[test]
    fn renders_only_while_an_event_is_shown() {
        let library = Library::new().unwrap();
        let mut track = track(&library, "");
        track
            .process_chunk(b"0,0,Default,,0,0,0,,Hello", 1000, 2000)
            .unwrap();
        let mut renderer =
            Renderer::new(&library, &RendererConfig::new(640, 360)).unwrap();

        assert_eq!(renderer.render(&mut track, 999).images().count(), 0);

        let frame = renderer.render(&mut track, 1000);
        assert!(frame.changed());
        let images = frame.images().collect::<Vec<_>>();
        assert!(!images.is_empty());
        for image in &images {
            assert!(image.x >= 0 && image.y >= 0);
            assert!(image.x as usize + image.width <= 640);
            assert!(image.y as usize + image.height <= 360);
            assert!(image.bitmap.iter().any(|&coverage| coverage > 0));
        }
        // White text with a black outline: both colours appear.
        let colors = images.iter().map(|image| image.color).collect::<Vec<_>>();
        assert!(colors.contains(&0xFFFF_FF00), "{colors:x?}");
        assert!(colors.contains(&0x0000_0000), "{colors:x?}");

        assert!(!renderer.render(&mut track, 2000).changed());

        let frame = renderer.render(&mut track, 3000);
        assert!(frame.changed());
        assert_eq!(frame.images().count(), 0);
    }
}
