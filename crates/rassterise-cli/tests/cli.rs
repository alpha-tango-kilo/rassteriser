//! End-to-end tests of the `rassterise` binary on a generated Matroska file.
//!
//! They need ffmpeg, built with libass, and mkvmerge, so they are ignored by
//! default: run them with `cargo test -- --include-ignored`.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// A 1080p script exercising fades, moves, transforms, colour overrides
/// and a sign at the top alongside dialogue at the bottom.
const DIALOGUE: &str = r"[Script Info]
ScriptType: v4.00+
PlayResX: 1920
PlayResY: 1080
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,DejaVu Sans,64,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,3,2,2,40,40,60,1
Style: Sign,DejaVu Sans,56,&H0000D7FF,&H000000FF,&H00402000,&H00000000,1,0,0,0,100,100,0,0,1,2,0,8,40,40,60,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:04.00,Default,,0,0,0,,{\fad(500,500)}Fading in and out
Dialogue: 0,0:00:02.00,0:00:06.00,Sign,,0,0,0,,A sign at the top
Dialogue: 0,0:00:05.00,0:00:08.00,Default,,0,0,0,,{\move(300,700,1600,700)\c&H3030FF&}Moving across
Dialogue: 0,0:00:08.50,0:00:09.50,Default,,0,0,0,,{\t(\fscx150\fscy150)}Growing
";

/// Builds `in.mkv` in `dir`: 10 s of 1080p video at 23.976 fps, then three
/// ASS tracks. Their Matroska track numbers are:
/// 2. English "Dialogue", the script above.
/// 3. English "Signs", forced.
/// 4. Japanese.
fn fixture(dir: &Path) -> PathBuf {
    let video = dir.join("video.mkv");
    run(Command::new("ffmpeg")
        .args(["-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("color=c=0x204060:s=1920x1080:r=24000/1001:d=10")
        .args(["-c:v", "ffv1"])
        .arg(&video));
    let dialogue = dir.join("dialogue.ass");
    fs::write(&dialogue, DIALOGUE).unwrap();
    let signs = dir.join("signs.ass");
    fs::write(&signs, DIALOGUE.replace("Fading in and out", "Sign track"))
        .unwrap();
    let japanese = dir.join("japanese.ass");
    fs::write(&japanese, DIALOGUE.replace("Fading in and out", "日本語"))
        .unwrap();

    let input = dir.join("in.mkv");
    run(Command::new("mkvmerge")
        .arg("--quiet")
        .arg("--output")
        .arg(&input)
        .arg(&video)
        .args(["--language", "0:en", "--track-name", "0:Dialogue"])
        .arg(&dialogue)
        .args(["--language", "0:en", "--track-name", "0:Signs"])
        .args(["--forced-display-flag", "0:yes", "--default-track-flag"])
        .arg("0:no")
        .arg(&signs)
        .args(["--language", "0:ja", "--default-track-flag", "0:no"])
        .arg(&japanese));
    for path in [video, dialogue, signs, japanese] {
        fs::remove_file(path).unwrap();
    }
    input
}

/// Run `command`, failing the test with its output if it fails.
fn run(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("couldn't run {command:?}: {error}"));
    assert!(
        output.status.success(),
        "{command:?} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn rassterise() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rassterise"))
}

/// The lines `rassterise` printed.
fn stdout_lines(output: &Output) -> Vec<String> {
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn file_name(path: &str) -> &str {
    Path::new(path).file_name().unwrap().to_str().unwrap()
}

/// (codec, BCP 47 language, forced) of each track in a Matroska file.
fn tracks(path: &Path) -> Vec<(String, String, bool)> {
    let output = run(Command::new("mkvmerge").arg("-J").arg(path));
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap();
    json["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|track| {
            let properties = &track["properties"];
            (
                track["codec"].as_str().unwrap().to_owned(),
                properties["language_ietf"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                properties["forced_track"].as_bool().unwrap(),
            )
        })
        .collect()
}

#[test]
#[ignore = "needs ffmpeg with libass and mkvmerge"]
fn convert_yes_writes_english_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path());
    let output = run(rassterise().arg("convert").arg(&input).arg("--yes"));
    let written = stdout_lines(&output);
    let names = written
        .iter()
        .map(|path| file_name(path))
        .collect::<Vec<_>>();
    assert_eq!(names, ["in.en.dialogue.sup", "in.en.signs.forced.sup"]);

    for path in &written {
        let probe = run(Command::new("ffprobe")
            .args(["-loglevel", "error", "-show_entries"])
            .args(["stream=codec_name", "-of", "default=nw=1:nk=1"])
            .arg(path));
        assert_eq!(
            String::from_utf8_lossy(&probe.stdout).trim(),
            "hdmv_pgs_subtitle"
        );
    }
}

#[test]
#[ignore = "needs ffmpeg with libass and mkvmerge"]
fn pgs_matches_libass_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path());
    let output = run(rassterise()
        .arg("convert")
        .arg(&input)
        .args(["--track", "2"]));
    let sup = stdout_lines(&output).remove(0);

    // Our PGS drawn over the video, against ffmpeg's own libass rendering
    // of the same track. -copyts stops ffmpeg moving the .sup's first
    // display set to time 0.
    let filter = format!(
        "[0:v]subtitles=f='{}':si=0[reference];[0:v][1:s]overlay[ours];\
         [ours][reference]psnr",
        input.display()
    );
    let comparison = run(Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-copyts", "-i"])
        .arg(&input)
        .arg("-i")
        .arg(&sup)
        .args(["-filter_complex", &filter, "-f", "null", "-"]));
    let log = String::from_utf8_lossy(&comparison.stderr);
    let value = |key: &str| -> f64 {
        let start = log.rfind(&format!("{key}:")).unwrap() + key.len() + 1;
        log[start..]
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let (average, min) = (value("average"), value("min"));
    // Calibrated at 55 dB on average and 46 dB at worst.
    assert!(average >= 50.0, "average PSNR {average} dB:\n{log}");
    assert!(min >= 40.0, "worst frame PSNR {min} dB:\n{log}");
}

#[test]
#[ignore = "needs ffmpeg with libass and mkvmerge"]
fn add_and_replace_write_new_matroska_files() {
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path());
    let video = ("V_FFV1".to_owned(), "und".to_owned(), false);
    let track = |codec: &str, language: &str, forced| {
        (codec.to_owned(), language.to_owned(), forced)
    };
    let (ass, pgs) = ("SubStationAlpha", "HDMV PGS");

    let output = run(rassterise()
        .arg("convert")
        .arg(&input)
        .args(["--mode", "replace", "--track", "4", "--track", "2"]));
    let written = stdout_lines(&output);
    assert_eq!(file_name(&written[0]), "in.pgs.mkv");
    assert_eq!(tracks(Path::new(&written[0])), [
        video.clone(),
        track(ass, "en", true),
        track(pgs, "en", false),
        track(pgs, "ja", false),
    ]);

    let custom = dir.path().join("custom.mkv");
    run(rassterise()
        .arg("convert")
        .arg(&input)
        .args(["--mode", "add", "--all", "--output"])
        .arg(&custom));
    assert_eq!(tracks(&custom), [
        video,
        track(ass, "en", false),
        track(ass, "en", true),
        track(ass, "ja", false),
        track(pgs, "en", false),
        track(pgs, "en", true),
        track(pgs, "ja", false),
    ]);
}

#[test]
#[ignore = "needs ffmpeg with libass and mkvmerge"]
fn render_writes_a_png_per_change() {
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path());
    let out = dir.path().join("renders");
    let output = run(rassterise()
        .arg("render")
        .arg(&input)
        .args([
            "--track",
            "2",
            "--from",
            "1.5",
            "--to",
            "2.5",
            "--quantized",
        ])
        .arg("--out")
        .arg(&out));
    // The fade has finished by 1.5 s; the sign appears at 2 s. Frame 36 is
    // at 1501.499988 ms, as the frame duration is whole nanoseconds.
    assert_eq!(stdout_lines(&output), [format!(
        "2 pictures and 0 clears written to {}",
        out.display()
    )]);
    let mut files = fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    files.sort();
    assert_eq!(files, [
        "0001_00-00-01.501_f36.png",
        "0001_00-00-01.501_f36_pgs.png",
        "0002_00-00-02.002_f48.png",
        "0002_00-00-02.002_f48_pgs.png",
        "index.tsv",
    ]);
}
