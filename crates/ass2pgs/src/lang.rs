//! Track languages.

use crate::mkv::AssTrackInfo;

/// Whether the track is in English, including regional variants such as
/// `en-US` and Middle English (`enm`).
///
/// The BCP 47 tag decides when there is one, as Matroska specifies;
/// otherwise the ISO 639-2 code does.
#[must_use]
pub fn is_english(track: &AssTrackInfo) -> bool {
    is_english_language(&track.language, track.language_bcp47.as_deref())
}

fn is_english_language(iso_639_2: &str, bcp47: Option<&str>) -> bool {
    let is_one_of = |code: &str, english: &[&str]| {
        english
            .iter()
            .any(|candidate| code.eq_ignore_ascii_case(candidate))
    };
    match bcp47 {
        // `eng` isn't valid BCP 47, but is plainly meant as English.
        Some(tag) => {
            is_one_of(tag.split(['-', '_']).next().unwrap_or_default(), &[
                "en", "eng", "enm",
            ])
        },
        None => is_one_of(iso_639_2, &["eng", "enm"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_639_2() {
        for code in ["eng", "enm", "ENG"] {
            assert!(is_english_language(code, None), "{code}");
        }
        for code in ["jpn", "und", "en", ""] {
            assert!(!is_english_language(code, None), "{code}");
        }
    }

    #[test]
    fn bcp_47_takes_precedence() {
        for tag in ["en", "en-US", "en-GB", "EN-gb", "enm", "en-Latn-AU", "eng"]
        {
            assert!(is_english_language("jpn", Some(tag)), "{tag}");
        }
        for tag in ["ja", "und", "es-419", "ena", ""] {
            assert!(!is_english_language("eng", Some(tag)), "{tag}");
        }
    }
}
