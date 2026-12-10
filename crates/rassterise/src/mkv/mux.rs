//! Muxing PGS streams into a copy of the Matroska file with mkvmerge.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde::Deserialize;

use super::{AssTrackInfo, Font, attachments::is_font};
use crate::{Error, Result};

/// A PGS stream to add, and the ASS track it was made from.
#[derive(Clone, Copy, Debug)]
pub struct MuxTrack<'a> {
    /// The source track, whose language, name and flags are copied.
    pub source: &'a AssTrackInfo,
    /// The `.sup` file.
    pub sup: &'a Path,
}

/// Where a muxed file goes by default: `<stem>.pgs.mkv` next to `input`.
#[must_use]
pub fn default_mux_output(input: &Path) -> PathBuf {
    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    input.with_file_name(format!("{stem}.pgs.mkv"))
}

/// Write `output`: a copy of `input` with `tracks` added after its own
/// tracks, in the order their sources appear in the file, whatever the
/// order of `tracks`. With `remove_sources`, the source ASS tracks are left
/// out.
///
/// Each PGS track gets its source's language, name and forced flag. It is
/// the default track only when it replaces a default source; added next to
/// its source, it never is, so the file keeps a single default.
///
/// The attachments of `unused_fonts` are left out. mkvmerge identifies
/// attachments only by number, so each font is matched by file name and
/// size.
///
/// # Errors
///
/// - [`Error::MkvmergeNotFound`] if mkvmerge isn't installed.
/// - [`Error::Mkvmerge`] if it fails, or [`Error::MkvmergeOutput`] if its track
///   list can't be read.
/// - [`Error::TrackNotFound`] if mkvmerge doesn't list a source track.
pub fn mux(
    input: &Path,
    output: &Path,
    tracks: &[MuxTrack<'_>],
    remove_sources: bool,
    unused_fonts: &[&Font],
) -> Result<()> {
    let identified = run(Command::new("mkvmerge").arg("-J").arg(input))?;
    let identification: Identification =
        serde_json::from_slice(&identified.stdout)
            .map_err(|source| Error::MkvmergeOutput { source })?;
    let arguments = arguments(
        input,
        output,
        &identification,
        tracks,
        remove_sources,
        unused_fonts,
    )?;
    let muxed = run(Command::new("mkvmerge").args(arguments))?;
    // Exit status 1 means warnings: the file was still written.
    if muxed.status.code() == Some(1) {
        log::warn!(
            "mkvmerge warned:\n{}",
            String::from_utf8_lossy(&muxed.stdout).trim_end()
        );
    }
    Ok(())
}

/// `mkvmerge -J` output, reduced to what's needed.
#[derive(Debug, Deserialize)]
struct Identification {
    tracks: Vec<IdentifiedTrack>,
    #[serde(default)]
    attachments: Vec<IdentifiedAttachment>,
}

#[derive(Debug, Deserialize)]
struct IdentifiedTrack {
    /// mkvmerge's 0-based track ID.
    id: u64,
    properties: TrackProperties,
}

#[derive(Debug, Deserialize)]
struct TrackProperties {
    uid: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct IdentifiedAttachment {
    /// mkvmerge's 1-based attachment ID.
    id: u64,
    file_name: String,
    #[serde(default)]
    content_type: String,
    size: u64,
}

impl IdentifiedAttachment {
    /// Whether this is one of `fonts`.
    fn is_one_of(&self, fonts: &[&Font]) -> bool {
        is_font(&self.file_name, &self.content_type)
            && fonts.iter().any(|font| {
                font.name == self.file_name
                    && u64::try_from(font.data.len()) == Ok(self.size)
            })
    }
}

/// The mkvmerge command line, minus the program. `OsString` because it
/// holds file paths, which need not be valid UTF-8.
fn arguments(
    input: &Path,
    output: &Path,
    identification: &Identification,
    tracks: &[MuxTrack<'_>],
    remove_sources: bool,
    unused_fonts: &[&Font],
) -> Result<Vec<OsString>> {
    // Each track with its source's mkvmerge ID, in file order.
    let mut tracks = tracks
        .iter()
        .map(|track| {
            identification
                .tracks
                .iter()
                .find(|t| t.properties.uid == Some(track.source.uid))
                .map(|t| (t.id, track))
                .ok_or(Error::TrackNotFound {
                    track: track.source.number,
                })
        })
        .collect::<Result<Vec<_>>>()?;
    tracks.sort_by_key(|&(id, _)| id);
    let source_ids = tracks.iter().map(|&(id, _)| id).collect::<Vec<_>>();

    let mut arguments: Vec<OsString> = vec!["--output".into(), output.into()];
    if remove_sources && !source_ids.is_empty() {
        let ids = source_ids.iter().map(u64::to_string).collect::<Vec<_>>();
        arguments.push("--subtitle-tracks".into());
        arguments.push(format!("!{}", ids.join(",")).into());
    }
    let unused_ids = identification
        .attachments
        .iter()
        .filter(|attachment| attachment.is_one_of(unused_fonts))
        .map(|attachment| attachment.id.to_string())
        .collect::<Vec<_>>();
    if !unused_ids.is_empty() {
        arguments.push("--attachments".into());
        arguments.push(format!("!{}", unused_ids.join(",")).into());
    }
    arguments.push(input.into());

    for (_, track) in &tracks {
        let source = track.source;
        let language =
            source.language_bcp47.as_deref().unwrap_or(&source.language);
        let flag = |set: bool| if set { "0:yes" } else { "0:no" };
        arguments.extend(
            [
                "--language",
                &format!("0:{language}"),
                "--default-track-flag",
                flag(remove_sources && source.default),
                "--forced-display-flag",
                flag(source.forced),
            ]
            .map(OsString::from),
        );
        if let Some(name) = &source.name {
            arguments.push("--track-name".into());
            arguments.push(format!("0:{name}").into());
        }
        arguments.push(track.sup.into());
    }

    // mkvmerge writes tracks in command-line order: the input's, then the
    // `.sup` files in the order of their sources.
    Ok(arguments)
}

/// Run mkvmerge, failing unless it succeeds or only warns.
fn run(command: &mut Command) -> Result<Output> {
    log::debug!("running {command:?}");
    let output = command.output().map_err(|source| match source.kind() {
        io::ErrorKind::NotFound => Error::MkvmergeNotFound,
        _ => Error::Mkvmerge {
            message: source.to_string(),
        },
    })?;
    match output.status.code() {
        Some(0 | 1) => Ok(output),
        _ => {
            // mkvmerge reports errors on stdout.
            let mut message =
                String::from_utf8_lossy(&output.stdout).trim().to_owned();
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() {
                message.push('\n');
                message.push_str(stderr.trim());
            }
            if message.is_empty() {
                message = output.status.to_string();
            }
            Err(Error::Mkvmerge { message })
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tracks with IDs from 0 and the given UIDs.
    fn identification(uids: &[u64]) -> Identification {
        Identification {
            tracks: uids
                .iter()
                .zip(0..)
                .map(|(&uid, id)| IdentifiedTrack {
                    id,
                    properties: TrackProperties { uid: Some(uid) },
                })
                .collect(),
            attachments: Vec::new(),
        }
    }

    fn strings(arguments: Vec<OsString>) -> Vec<String> {
        arguments
            .into_iter()
            .map(|argument| argument.into_string().unwrap())
            .collect()
    }

    #[test]
    fn default_output_name() {
        assert_eq!(
            default_mux_output(Path::new("/videos/Show - 01.mkv")),
            Path::new("/videos/Show - 01.pgs.mkv")
        );
    }

    #[test]
    fn appends_streams_in_file_order() {
        // Video, then ASS tracks with UIDs 20, 30 and 40.
        let ids = identification(&[10, 20, 30, 40]);
        let mut english = AssTrackInfo::for_test(
            3,
            "eng",
            Some("en-GB"),
            Some("Signs & Songs"),
            false,
            true,
        );
        let mut japanese =
            AssTrackInfo::for_test(5, "jpn", None, None, true, false);
        english.uid = 40;
        japanese.uid = 20;
        // Given out of file order: Japanese (ID 1) still comes first.
        let tracks = [
            MuxTrack {
                source: &english,
                sup: Path::new("en.sup"),
            },
            MuxTrack {
                source: &japanese,
                sup: Path::new("ja.sup"),
            },
        ];
        let added = arguments(
            Path::new("in.mkv"),
            Path::new("out.mkv"),
            &ids,
            &tracks,
            false,
            &[],
        )
        .unwrap();
        assert_eq!(strings(added), [
            "--output",
            "out.mkv",
            "in.mkv",
            "--language",
            "0:jpn",
            "--default-track-flag",
            "0:no",
            "--forced-display-flag",
            "0:no",
            "ja.sup",
            "--language",
            "0:en-GB",
            "--default-track-flag",
            "0:no",
            "--forced-display-flag",
            "0:yes",
            "--track-name",
            "0:Signs & Songs",
            "en.sup",
        ]);

        let replaced = arguments(
            Path::new("in.mkv"),
            Path::new("out.mkv"),
            &ids,
            &tracks,
            true,
            &[],
        )
        .unwrap();
        let replaced = strings(replaced);
        assert_eq!(replaced[2..5], ["--subtitle-tracks", "!1,3", "in.mkv"]);
        // Replacing the default Japanese track makes its PGS the default.
        let japanese = replaced.iter().position(|a| a == "0:jpn").unwrap();
        assert_eq!(replaced[japanese + 1..japanese + 3], [
            "--default-track-flag",
            "0:yes"
        ]);
    }

    #[test]
    fn unknown_source_track() {
        let track = AssTrackInfo::for_test(7, "eng", None, None, false, false);
        let tracks = [MuxTrack {
            source: &track,
            sup: Path::new("a.sup"),
        }];
        let error = arguments(
            Path::new("in.mkv"),
            Path::new("out.mkv"),
            &identification(&[1, 2]),
            &tracks,
            false,
            &[],
        )
        .unwrap_err();
        assert!(
            matches!(error, Error::TrackNotFound { track: 7 }),
            "{error:?}"
        );
    }

    #[test]
    fn drops_unused_fonts() {
        let mut ids = identification(&[10, 20]);
        let attachment = |id, file_name: &str, content_type: &str, size| {
            IdentifiedAttachment {
                id,
                file_name: file_name.to_owned(),
                content_type: content_type.to_owned(),
                size,
            }
        };
        ids.attachments = vec![
            attachment(1, "a.ttf", "font/ttf", 3),
            attachment(2, "b.ttf", "font/ttf", 3),
            // The same name as an unused font, but another size.
            attachment(3, "a.ttf", "font/ttf", 4),
            // The same name and size, but not a font.
            attachment(4, "cover", "image/jpeg", 3),
            // Two copies of an unused font.
            attachment(5, "c.otf", "application/vnd.ms-opentype", 2),
            attachment(6, "c.otf", "application/vnd.ms-opentype", 2),
        ];
        let font = |name: &str, size| Font {
            name: name.to_owned(),
            data: vec![0; size],
        };
        let unused = [font("a.ttf", 3), font("cover", 3), font("c.otf", 2)];
        let source = AssTrackInfo::for_test(1, "eng", None, None, false, false);
        let mut source = source;
        source.uid = 20;
        let tracks = [MuxTrack {
            source: &source,
            sup: Path::new("en.sup"),
        }];
        let arguments = arguments(
            Path::new("in.mkv"),
            Path::new("out.mkv"),
            &ids,
            &tracks,
            true,
            &unused.iter().collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(strings(arguments)[2..7], [
            "--subtitle-tracks",
            "!1",
            "--attachments",
            "!1,5,6",
            "in.mkv"
        ]);
    }
}
