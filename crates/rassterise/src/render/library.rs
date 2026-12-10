//! The libass library handle: fonts and log routing.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr::{self, NonNull},
};

use libass_sys as sys;
use log::Level;

use crate::{Error, Result};

/// A libass library instance.
///
/// It extracts fonts embedded in a script's `[Fonts]` section, and sends
/// libass's messages to the [`log`] crate under the `libass` target.
#[derive(Debug)]
pub struct Library {
    raw: NonNull<sys::ASS_Library>,
    /// libass keeps a pointer to this, so it lives in a box until after the
    /// library is freed.
    _sink: Box<sys::RassteriseLogSink>,
}

impl Library {
    /// Create a library.
    ///
    /// # Errors
    ///
    /// [`Error::LibassInit`] if libass can't allocate it.
    pub fn new() -> Result<Self> {
        // SAFETY: no preconditions; it returns null on allocation failure.
        let raw = NonNull::new(unsafe { sys::ass_library_init() })
            .ok_or(Error::LibassInit { what: "library" })?;
        let sink = Box::new(sys::RassteriseLogSink {
            callback: Some(forward_log),
            data: ptr::null_mut(),
        });
        // SAFETY: `raw` is a live library. The sink is boxed, so its address
        // stays the same, and the box is dropped only after `Drop` frees the
        // library.
        unsafe {
            sys::rassterise_set_log_sink(raw.as_ptr(), &raw const *sink);
            sys::ass_set_extract_fonts(raw.as_ptr(), 1);
        }
        Ok(Self { raw, _sink: sink })
    }

    /// Make a font available to renderers created afterwards, such as one
    /// attached to the Matroska file.
    ///
    /// `name` is only used in libass's messages; libass reads the family
    /// names from the font itself. Any NUL characters in it are dropped.
    ///
    /// # Errors
    ///
    /// [`Error::LibassInputTooLarge`] if the font is 2 GiB or more.
    pub fn add_font(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let name = CString::new(name.replace('\0', ""))
            .expect("NUL characters were removed");
        let size = c_len("font", data)?;
        // SAFETY: the library is live, `name` is NUL-terminated, and `data`
        // holds `size` bytes. libass copies both.
        unsafe {
            sys::ass_add_font(
                self.raw.as_ptr(),
                name.as_ptr(),
                data.as_ptr().cast(),
                size,
            );
        }
        Ok(())
    }

    /// The raw handle, for creating tracks and renderers.
    pub(super) fn as_ptr(&self) -> *mut sys::ASS_Library {
        self.raw.as_ptr()
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: the library is live, and the tracks and renderers made
        // from it borrow it, so they have already been freed.
        unsafe { sys::ass_library_done(self.raw.as_ptr()) }
    }
}

/// The length of `data` as the `int` libass takes.
pub(super) fn c_len(what: &'static str, data: &[u8]) -> Result<c_int> {
    c_int::try_from(data.len()).map_err(|_| Error::LibassInputTooLarge {
        what,
        len: data.len(),
    })
}

/// Receives each formatted libass message from the C shim.
///
/// libass levels run from 0 (fatal) to 7 (verbose debug). Errors and
/// warnings keep their meaning. Its informational level 4, which covers
/// startup banners and font selection, maps to debug: every library logs
/// it again, so it would repeat for each track converted in parallel.
///
/// # Safety
///
/// `message` must point to a NUL-terminated string.
unsafe extern "C" fn forward_log(
    level: c_int,
    message: *const c_char,
    _data: *mut c_void,
) {
    // SAFETY: the shim passes a formatted string that lives for this call.
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let level = match level {
        ..=1 => Level::Error,
        2..=3 => Level::Warn,
        4..=6 => Level::Debug,
        _ => Level::Trace,
    };
    log::log!(target: "libass", level, "{}", message.trim_end());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_font_accepts_odd_names() {
        let mut library = Library::new().unwrap();
        // libass rejects the data itself only when a renderer loads it.
        library.add_font("bad\0name.ttf", b"not a font").unwrap();
    }
}
