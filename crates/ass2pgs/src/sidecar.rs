//! Naming standalone `.sup` files so media servers pick them up.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use crate::mkv::AssTrackInfo;

/// The sidecar file for each of `tracks`, next to the video at `input`:
/// `<stem>.<language>[.<name>][.default][.forced].sup`.
///
/// This is the naming Jellyfin, Plex and Kodi recognise. The language is
/// the BCP 47 tag's primary language when there is one, such as `en` for
/// `en-GB`, and the ISO 639-2 code otherwise. The track name is turned into
/// a lowercase slug. Tracks that would share a file name get
/// `.track<number>` added before the flags.
#[must_use]
pub fn sidecar_paths(input: &Path, tracks: &[&AssTrackInfo]) -> Vec<PathBuf> {
    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    let bases = tracks
        .iter()
        .map(|track| {
            let mut base = format!("{stem}.{}", language(track));
            if let Some(name) = track.name.as_deref().map(slug)
                && !name.is_empty()
            {
                base.push('.');
                base.push_str(&name);
            }
            base
        })
        .collect::<Vec<_>>();

    let mut counts = HashMap::<_, usize>::new();
    for (base, track) in bases.iter().zip(tracks) {
        *counts.entry((base, flags(track))).or_default() += 1;
    }
    bases
        .iter()
        .zip(tracks)
        .map(|(base, track)| {
            let flags = flags(track);
            let mut name = base.clone();
            if counts[&(base, flags)] > 1 {
                name.push_str(&format!(".track{}", track.number));
            }
            name.push_str(flags);
            name.push_str(".sup");
            input.with_file_name(name)
        })
        .collect()
}

/// The language part of the file name.
fn language(track: &AssTrackInfo) -> String {
    let code = match &track.language_bcp47 {
        Some(tag) => tag.split(['-', '_']).next().unwrap_or_default(),
        None => &track.language,
    };
    match code {
        "" => "und".to_owned(),
        code => code.to_ascii_lowercase(),
    }
}

/// The flag suffix, which players read as track flags.
fn flags(track: &AssTrackInfo) -> &'static str {
    match (track.default, track.forced) {
        (false, false) => "",
        (true, false) => ".default",
        (false, true) => ".forced",
        (true, true) => ".default.forced",
    }
}

/// Lowercase words joined by `-`: "Signs & Songs" becomes `signs-songs`.
fn slug(name: &str) -> String {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(
        number: u64,
        language: &str,
        bcp47: Option<&str>,
        name: Option<&str>,
        (default, forced): (bool, bool),
    ) -> AssTrackInfo {
        AssTrackInfo::for_test(number, language, bcp47, name, default, forced)
    }

    fn names(tracks: &[AssTrackInfo]) -> Vec<String> {
        let tracks = tracks.iter().collect::<Vec<_>>();
        sidecar_paths(Path::new("/videos/Show - 01.mkv"), &tracks)
            .into_iter()
            .map(|path| {
                assert_eq!(path.parent(), Some(Path::new("/videos")));
                path.file_name().unwrap().to_string_lossy().into_owned()
            })
            .collect()
    }

    #[test]
    fn readme_example() {
        let signs =
            track(3, "eng", Some("en"), Some("Signs & Songs"), (false, true));
        assert_eq!(names(&[signs]), ["Show - 01.en.signs-songs.forced.sup"]);
    }

    #[test]
    fn languages_names_and_flags() {
        let tracks = [
            track(2, "eng", Some("en-GB"), None, (true, false)),
            track(3, "jpn", None, Some("  "), (false, false)),
            track(
                4,
                "ger",
                Some("de"),
                Some("Deutsch (Übersetzt)"),
                (true, true),
            ),
            track(5, "", None, None, (false, false)),
        ];
        assert_eq!(names(&tracks), [
            "Show - 01.en.default.sup",
            "Show - 01.jpn.sup",
            "Show - 01.de.deutsch-übersetzt.default.forced.sup",
            "Show - 01.und.sup",
        ]);
    }

    #[test]
    fn collisions_get_track_numbers() {
        let tracks = [
            track(2, "eng", Some("en-US"), Some("Full"), (false, false)),
            track(3, "eng", Some("en-GB"), Some("Full"), (false, false)),
            // Same base name, but the flag tells it apart.
            track(4, "eng", Some("en"), Some("Full"), (false, true)),
            track(5, "eng", Some("en"), Some("Signs"), (false, false)),
        ];
        assert_eq!(names(&tracks), [
            "Show - 01.en.full.track2.sup",
            "Show - 01.en.full.track3.sup",
            "Show - 01.en.full.forced.sup",
            "Show - 01.en.signs.sup",
        ]);
    }
}
