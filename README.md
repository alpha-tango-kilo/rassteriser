# rassterise

Convert ASS/SSA subtitle tracks in Matroska (MKV) files into PGS (HDMV
Presentation Graphic Stream, `.sup`) bitmap subtitles.

PGS is the image-based subtitle format used on Blu-ray. Many players and
streaming clients can show PGS without transcoding but can't render ASS
typesetting faithfully, or at all, and fall back to burning it into the video.
rassterise renders every distinct ASS picture once with
[libass](https://github.com/libass/libass), the renderer used by mpv, ffmpeg
and VLC, so styling, fonts, positioning and animation look the same as in a
good ASS player. It then encodes the pictures as PGS.

## Status

Everything described here is implemented and covered by tests on generated
files, but has had little use on real-world releases yet. Please report
subtitles that render differently from a good ASS player.

## Prerequisites

- **libass ≥ 0.17** with development headers (`sudo apt install libass-dev` on
  Debian/Ubuntu).
- **libclang**, used by `bindgen` at build time to generate the libass
  bindings.
- **mkvtoolnix** (`mkvmerge`), only needed by the `add` and `replace` output
  modes.
- A recent stable Rust toolchain. Formatting uses nightly rustfmt:
  `cargo +nightly fmt`.

Tests that build Matroska files need ffmpeg or mkvmerge, so they are ignored
by default. Run everything with `cargo test -- --include-ignored`.

## Installing

```sh
cargo install --path crates/rassterise-cli
```

## Usage

### `rassterise convert`

```text
rassterise convert INPUT [--mode sidecar|add|replace] [-o OUTPUT]
                         [--track N]... [--all] [-y/--yes] [--force]
                         [--fps FPS] [--dither LEVEL] [-v]
```

Converts the selected ASS tracks of `INPUT` to PGS.

| Mode | Result |
|---|---|
| `sidecar` (default) | Writes one standalone `.sup` file per track, named after the video, next to `INPUT`. |
| `add` | Writes a new MKV with the PGS tracks added after the existing tracks, in the same order as their ASS tracks. |
| `replace` | Like `add`, but the converted ASS tracks are removed, along with any attached fonts that no remaining ASS track uses. |

For `add` and `replace`, `-o` sets the output file. It defaults to
`<stem>.pgs.mkv` next to the input. The original file is never modified. Each
PGS track copies its source track's language, name and forced flag. It is
marked default only in `replace` mode, when it takes the place of a default
track; an added track or a sidecar file is never the default.

#### Sidecar naming

Sidecar files follow the naming that Jellyfin (and most other media servers)
pick up automatically:

```text
<video stem>.<language>[.<track name>][.forced].sup
```

For example, track 3 of `Show - 01.mkv`, in English, named "Signs & Songs" and
flagged forced, becomes `Show - 01.en.signs-songs.forced.sup`. If two tracks
would get the same name, the track number is added. Existing files are not
overwritten unless `--force` is given.

Players differ in how they support external PGS. jellyfin-web and Jellyfin
Media Player play them, but some clients (for example Jellyfin for Android TV)
only play PGS that is embedded in the MKV. Use `add` or `replace` for those.

#### Track selection

- With a single ASS track, that track is converted without asking.
- With several, an interactive picker lists them with English tracks
  preselected. English means BCP 47 language `en` (including regional variants
  such as `en-US` and `en-GB`) or `enm` (Middle English), or ISO 639-2 `eng` or
  `enm`.
- `--track N` (repeatable) picks tracks by track number and `--all` picks every
  ASS track. `--yes` accepts the English preselection without prompting. Without
  a terminal, the English preselection is used, and it is an error if there is
  none.

#### Other options

- `--fps FPS`: overrides the frame rate. Normally it comes from the video
  track's default duration, falling back to 23.976 with a warning.
- `--dither LEVEL` (0.0–1.0, default 0): dithering applied when reducing each
  picture to a 255-colour palette. Dithering can smooth gradients but makes the
  stream larger.
- Ctrl-C stops cleanly, removing any partly written output; press it twice to
  quit at once instead.
- `-v` / `-vv`: more logging. Warnings, such as libass falling back to another
  font, are always shown; `-v` adds details and `-vv` debugging output,
  including which font libass picked for each style.

### `rassterise render` (debugging)

```text
rassterise render INPUT [--track N] [--from TS] [--to TS] [--out DIR]
                        [--quantized] [--background COLOUR] [--force]
                        [--fps FPS] [-v]
```

Writes the libass renderings of one track as PNG files, so you can inspect what
goes into the PGS encoder. One image is written for each distinct picture: a
new image appears only when the rendered result changes, exactly where the
encoder would emit a new PGS display set.

- `--track N` picks the track. Without it, a single track is used directly;
  otherwise a picker opens on the first English track, which is also used
  when there is no terminal.
- `--from` / `--to` limit the time range; `--to` is exclusive. `TS` is
  `[[HH:]MM:]SS[.fff]`, for example `1:23.5` or `00:01:23.500`. The first
  image shows whatever is on screen at `--from`.
- `--out` defaults to `./<stem>.renders/`. Files are named
  `<sequence>_<HH-MM-SS.mmm>_f<frame>.png`. An `index.tsv` lists every change,
  including the points where the screen clears.
  The directory must be empty unless `--force` is given.
- `--quantized` also writes `<…>_pgs.png`, showing each picture after palette
  reduction, as it will look in the PGS stream.
- `--background COLOUR` draws the pictures over `black`, `white` or a hex colour
  such as `1e1e2e`, instead of leaving them `transparent` (the default). It
  applies to both kinds of image; palette reduction for `--quantized` still
  works on the transparent picture, so it matches the encoder.
- `--fps` works as for `convert`.

## How it works

1. **Read the MKV.** The ASS header (CodecPrivate), the subtitle blocks and the
   font attachments are read in-process. Zlib-compressed and header-stripped
   tracks are supported.
2. **Render.** The blocks are fed to libass the way mpv and ffmpeg do. Attached
   fonts are registered, and system fonts are used as a fallback through
   fontconfig. The canvas is the video's resolution.
3. **Sample.** The track is rendered at every video frame time on which
   subtitles are visible. A picture is emitted only when it actually changes,
   so static lines cost one picture while fades, moves, `\t` transforms and
   karaoke are frame-accurate.
4. **Encode.** Each picture is cropped to up to two regions (for example a sign
   at the top and dialogue at the bottom) and reduced to a 255-colour palette
   with [libimagequant](https://pngquant.org/lib/). It is then converted to
   YCbCr (BT.709 for HD, BT.601 for SD, following the script's `YCbCr Matrix`
   header when it has one) and written as a PGS display set. The screen is
   cleared when the subtitles end.
5. **Output.** The `.sup` files are written as sidecars or muxed with
   `mkvmerge`.

## Library use

The workspace is split so each part can be used on its own:

| Crate | Purpose |
|---|---|
| `rassterise` | The library: probing MKV files, choosing tracks, rendering timelines, and conversion and muxing pipelines. |
| `pgs-encoder` | A standalone PGS (`.sup`) writer. It takes timestamped RGBA images and has no libass dependency. |
| `libass-sys` | Raw FFI bindings to the system libass. |
| `rassterise-cli` | The `rassterise` command-line tool. |

## Licence

GPL-3.0-or-later, see [LICENSE](LICENSE). The project uses libimagequant,
which is GPL-licensed.
