//! Font names: the ones a script asks for, and the ones a font file
//! answers to.
//!
//! libass picks a font by comparing the name a script asks for with the
//! names inside each font, ignoring case. Both sides go through
//! [`normalise`], so the sets can be compared directly.

use std::collections::{BTreeSet, HashSet};

use read_fonts::{FileRef, TableProvider, types::NameId};

use crate::mkv::Font;

/// The names in a font's `name` table that libass may match against.
const MATCHED_NAMES: [NameId; 4] = [
    NameId::FAMILY_NAME,
    NameId::TYPOGRAPHIC_FAMILY_NAME,
    NameId::FULL_NAME,
    NameId::POSTSCRIPT_NAME,
];

/// Every name a font file can be selected by, normalised. A collection
/// (`.ttc`/`.otc`) gives the names of all its fonts.
///
/// `None` if the file can't be parsed or holds no names, in which case
/// nothing can be said about which scripts use it.
#[must_use]
pub fn font_names(data: &[u8]) -> Option<BTreeSet<String>> {
    let file = FileRef::new(data).ok()?;
    let mut names = BTreeSet::new();
    for font in file.fonts() {
        let name = font.ok()?.name().ok()?;
        let strings = name.string_data();
        for record in name.name_record() {
            if !MATCHED_NAMES.contains(&record.name_id()) {
                continue;
            }
            // A single unreadable record doesn't make the others wrong.
            if let Ok(string) = record.string(strings) {
                let string = normalise(&string.to_string());
                if !string.is_empty() {
                    names.insert(string);
                }
            }
        }
    }
    (!names.is_empty()).then_some(names)
}

/// The attached fonts that none of the `used` names selects, where `used`
/// holds the [`normalise`]d names scripts ask for.
///
/// A font whose names can't be read is kept, in case it is used. Fonts with
/// the same file name and size can only be told apart by their content, and
/// are kept or dropped together: if one is kept, so are the others.
#[must_use]
pub fn unused_fonts<'a>(
    fonts: &'a [Font],
    used: &BTreeSet<String>,
) -> Vec<&'a Font> {
    let key = |font: &'a Font| (font.name.as_str(), font.data.len());
    let kept: HashSet<_> = fonts
        .iter()
        .filter(|font| {
            font_names(&font.data).is_none_or(|names| !names.is_disjoint(used))
        })
        .map(key)
        .collect();
    fonts
        .iter()
        .filter(|&font| !kept.contains(&key(font)))
        .collect()
}

/// The fonts that `\fn` override tags in an event's text switch to, not
/// yet normalised, read the way libass 0.17.3 reads them.
///
/// An override block runs from a `{` to the next `}`, and a `{` without one
/// is shown as text (`ass_render.c`, `parse_events`). `\fn0` and a bare
/// `\fn` go back to the style's font, which is counted already, so they are
/// left out.
pub(crate) fn override_fonts(text: &str) -> Vec<&str> {
    let mut fonts = Vec::new();
    let mut rest = text;
    while let Some((_, block)) = rest.split_once('{') {
        let Some((block, after)) = block.split_once('}') else {
            break;
        };
        parse_tags(block, &mut fonts);
        rest = after;
    }
    fonts
}

/// The spaces libass skips around tag names and arguments.
const SPACES: [char; 2] = [' ', '\t'];

/// Add the fonts of the `\fn` tags in an override block to `fonts`,
/// following `ass_parse_tags` in `ass_parse.c`.
fn parse_tags<'a>(mut block: &'a str, fonts: &mut Vec<&'a str>) {
    while let Some(start) = block.find('\\') {
        // A tag's name, with any argument not in brackets, runs to the next
        // bracket or backslash.
        let tag = block[start + 1..].trim_start_matches(SPACES);
        let (name, after) =
            tag.split_at(tag.find(['(', '\\']).unwrap_or(tag.len()));
        block = after;
        if name.is_empty() {
            continue;
        }
        // Arguments in brackets come first, even before the one after the
        // name, so `\fnA(B)` switches to B.
        let mut args = Vec::new();
        let mut has_backslash = false;
        if let Some(inner) = after.strip_prefix('(') {
            (block, has_backslash) = bracketed_args(inner, &mut args);
        }
        // libass tries each tag name as a prefix of this, in a fixed order.
        // None tried before `fn` or `t` starts with their letters.
        if let Some(arg) = name.strip_prefix("fn") {
            push_arg(&mut args, arg);
            if let Some(&font) = args.first()
                && font != "0"
            {
                fonts.push(font.trim_start_matches(SPACES));
            }
        } else if name.starts_with('t') {
            // `\t([t1, t2,] [accel,] tags)`: the tags are parsed as a block
            // of their own when there are 1 to 4 arguments and the last
            // holds a backslash.
            if (1..=4).contains(&args.len())
                && has_backslash
                && let Some(tags) = args.last()
            {
                parse_tags(tags, fonts);
            }
        }
    }
}

/// Split the arguments after a `(` at commas into `args`, up to the `)`.
/// From the first backslash on, commas no longer split, and the last
/// argument runs to the next `)`. Returns the text after the arguments,
/// and whether the last one holds a backslash.
fn bracketed_args<'a>(
    mut rest: &'a str,
    args: &mut Vec<&'a str>,
) -> (&'a str, bool) {
    loop {
        rest = rest.trim_start_matches(SPACES);
        let end = rest.find([',', '\\', ')']).unwrap_or(rest.len());
        match rest.as_bytes().get(end) {
            Some(b',') => {
                push_arg(args, &rest[..end]);
                rest = &rest[end + 1..];
            },
            Some(b'\\') => {
                let end = rest[end..]
                    .find(')')
                    .map_or(rest.len(), |close| end + close);
                push_arg(args, &rest[..end]);
                return (rest.get(end + 1..).unwrap_or(""), true);
            },
            // A missing `)` ends the arguments at the end of the block.
            _ => {
                push_arg(args, &rest[..end]);
                return (rest.get(end + 1..).unwrap_or(""), false);
            },
        }
    }
}

/// Add an argument without its trailing spaces, as `push_arg` does: empty
/// ones are dropped, and only the first 8 are kept.
fn push_arg<'a>(args: &mut Vec<&'a str>, arg: &'a str) {
    let arg = arg.trim_end_matches(SPACES);
    if args.len() < 8 && !arg.is_empty() {
        args.push(arg);
    }
}

/// A font name as libass compares it: without the `@` that asks for
/// vertical text, without surrounding spaces, and in lower case.
#[must_use]
pub fn normalise(name: &str) -> String {
    let name = name.trim();
    name.strip_prefix('@').unwrap_or(name).trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DejaVu Sans and Serif, cut down to the glyphs of "Hello World".
    static SANS: &[u8] = include_bytes!("../testdata/fonts/DejaVuSans.ttf");
    static SERIF: &[u8] = include_bytes!("../testdata/fonts/DejaVuSerif.ttf");

    /// A font collection holding `fonts`, which must be single fonts.
    fn collection(fonts: &[&[u8]]) -> Vec<u8> {
        let count = u32::try_from(fonts.len()).unwrap();
        let mut data = b"ttcf\0\x01\0\0".to_vec();
        data.extend(count.to_be_bytes());
        let mut offset = 12 + 4 * count;
        for font in fonts {
            data.extend(offset.to_be_bytes());
            offset += u32::try_from(font.len()).unwrap();
        }
        for font in fonts {
            // Table offsets count from the start of the file, which the
            // collection's header and earlier fonts move along.
            let shift = u32::try_from(data.len()).unwrap();
            let start = data.len();
            data.extend_from_slice(font);
            let tables = u16::from_be_bytes([font[4], font[5]]);
            for table in 0..usize::from(tables) {
                let field = start + 12 + 16 * table + 8;
                let bytes = &mut data[field..field + 4];
                let moved =
                    u32::from_be_bytes(bytes.try_into().unwrap()) + shift;
                bytes.copy_from_slice(&moved.to_be_bytes());
            }
        }
        data
    }

    #[test]
    fn override_fonts_in_blocks() {
        assert_eq!(override_fonts("{\\fnArial}Hi"), ["Arial"]);
        assert_eq!(override_fonts("{\\b1\\fn Comic Sans \\i1}Hi{\\ fnB}"), [
            "Comic Sans",
            "B"
        ]);
        assert_eq!(override_fonts("{\\fn@MS Gothic}縦"), ["@MS Gothic"]);
        // A `{` with no `}` after it is text.
        assert_eq!(override_fonts("{\\fnA}x{\\fnUnclosed"), ["A"]);
        // Outside a block, going back to the style's font, and tags that
        // only start with f.
        assert!(
            override_fonts("\\fnText {\\fn}{\\fn0\\fs20\\fade(1,2)\\fax0.1}")
                .is_empty()
        );
    }

    #[test]
    fn override_fonts_in_brackets() {
        assert_eq!(override_fonts("{\\fn(A)}"), ["A"]);
        // Bracketed arguments come before the one after the name.
        assert_eq!(override_fonts("{\\fnA(B)}"), ["B"]);
        assert_eq!(override_fonts("{\\fnA B (C)}"), ["C"]);
        assert_eq!(override_fonts("{\\fn(A, B)\\fnC}"), ["A", "C"]);
    }

    #[test]
    fn override_fonts_in_transforms() {
        assert_eq!(override_fonts("{\\t(\\fnA)\\fs20}x"), ["A"]);
        assert_eq!(override_fonts("{\\t(0,500,\\fnA\\fnB)\\fnC}"), [
            "A", "B", "C"
        ]);
        assert_eq!(override_fonts("{\\t(0, 500, 2, \\fs10\\fnA)}"), ["A"]);
        // The tags end at the first `)`, so the clip's. What follows is an
        // ordinary tag, whose argument runs to the end of the block.
        assert_eq!(override_fonts("{\\t(\\clip(1,2,3,4)\\fnA)}"), ["A)"]);
        // Too many arguments, and none with a backslash.
        assert!(override_fonts("{\\t(1,2,3,4,\\fnA)\\t(fnB)}").is_empty());
    }

    #[test]
    fn normalised_names() {
        assert_eq!(normalise("  Arial "), "arial");
        assert_eq!(normalise("@MS Gothic"), "ms gothic");
        assert_eq!(normalise("@ Ünïcode"), "ünïcode");
    }

    #[test]
    fn names_of_a_font() {
        let names = font_names(SANS).unwrap();
        assert!(names.contains("dejavu sans"), "{names:?}");
        assert!(names.contains("dejavusans"), "{names:?}");
    }

    #[test]
    fn names_of_a_collection() {
        let names = font_names(&collection(&[SANS, SERIF])).unwrap();
        assert!(names.contains("dejavu sans"), "{names:?}");
        assert!(names.contains("dejavu serif"), "{names:?}");
    }

    #[test]
    fn unused_attached_fonts() {
        let font = |name: &str, data: &[u8]| Font {
            name: name.to_owned(),
            data: data.to_vec(),
        };
        let fonts = [
            font("sans.ttf", SANS),
            font("serif.ttf", SERIF),
            // Unreadable, so kept.
            font("broken.ttf", b"not a font"),
            // The same name and size as the kept Sans.
            font("sans.ttf", &vec![0; SANS.len()]),
            // The same name as Serif, but another size.
            font("serif.ttf", b"short"),
        ];
        let used =
            BTreeSet::from(["arial".to_owned(), "dejavu SANS".to_owned()]);
        let names = |unused: Vec<&Font>| {
            unused
                .into_iter()
                .map(|font| (font.name.clone(), font.data.len()))
                .collect::<Vec<_>>()
        };
        assert_eq!(names(unused_fonts(&fonts, &used)), [(
            "serif.ttf".to_owned(),
            SERIF.len()
        )]);
        // Nothing used: both real fonts go.
        assert_eq!(names(unused_fonts(&fonts[..2], &BTreeSet::new())), [
            ("sans.ttf".to_owned(), SANS.len()),
            ("serif.ttf".to_owned(), SERIF.len()),
        ]);
    }

    #[test]
    fn unparseable_font() {
        assert_eq!(font_names(b"not a font"), None);
        assert_eq!(font_names(&[]), None);
    }
}
