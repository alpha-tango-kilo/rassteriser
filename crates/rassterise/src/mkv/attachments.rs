use std::{fs::File, io::BufReader, path::Path};

use crate::{Error, Result};

/// A font attached to a Matroska file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Font {
    /// The attachment's file name.
    pub name: String,
    /// The font file.
    pub data: Vec<u8>,
}

/// Read the fonts attached to the Matroska file at `path`.
///
/// Attachments count as fonts by MIME type or, since muxers disagree on the
/// type, by file extension. Attachments are found through the file's seek
/// head, which mkvmerge and ffmpeg always write; a file without one listing
/// its attachments yields no fonts.
///
/// # Errors
///
/// [`Error::Open`] or [`Error::Attachments`] if the file can't be read.
pub fn read_fonts(path: &Path) -> Result<Vec<Font>> {
    let file = File::open(path).map_err(|source| Error::Open {
        path: path.to_owned(),
        source,
    })?;
    let attachments =
        matroska::get::<_, matroska::Attachment>(BufReader::new(file))
            .map_err(|source| Error::Attachments {
                path: path.to_owned(),
                source,
            })?
            .unwrap_or_default();
    Ok(attachments
        .into_iter()
        .filter(|a| is_font(&a.name, &a.mime_type))
        .map(|a| Font {
            name: a.name,
            data: a.data,
        })
        .collect())
}

/// Whether an attachment is a font, by MIME type or file extension.
pub(crate) fn is_font(name: &str, mime_type: &str) -> bool {
    const FONT_TYPES: [&str; 5] = [
        "application/x-truetype-font",
        "application/x-font-ttf",
        "application/x-font-otf",
        "application/vnd.ms-opentype",
        "application/font-sfnt",
    ];
    const FONT_EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

    let mime_type = mime_type.to_ascii_lowercase();
    mime_type.starts_with("font/")
        || FONT_TYPES.contains(&mime_type.as_str())
        || Path::new(name).extension().is_some_and(|extension| {
            FONT_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_fonts() {
        assert!(is_font("a.bin", "font/ttf"));
        assert!(is_font("a.bin", "Font/OTF"));
        assert!(is_font("a.bin", "application/x-truetype-font"));
        assert!(is_font("a.bin", "application/vnd.ms-opentype"));
        assert!(is_font("Arial.TTF", "application/octet-stream"));
        assert!(is_font("collection.ttc", ""));
        assert!(!is_font("cover.jpg", "image/jpeg"));
        assert!(!is_font("notes.txt", "text/plain"));
    }
}
