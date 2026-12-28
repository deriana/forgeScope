//! Finds the texts in a file, such as messages and names of files.
//!
//! Nothing marks a text, so this is a guess: enough readable characters in a
//! row, outside of the code. Texts in other alphabets than the Latin one are not
//! found, as other data often looks like them.

use crate::{Binary, Section};

/// The fewest ASCII characters that make a text. Shorter ones are mostly chance.
const FEWEST: usize = 5;

/// The fewest letters and digits in it. Patterns of other data have fewer.
const FEWEST_LETTERS: usize = 3;

/// How far a text is read to show it next to code.
const MOST_READ: usize = 400;

/// Longer texts, in bytes, are usually many that follow each other without a
/// mark in between. Rust programs have them.
const LONG: usize = 200;

/// How much of a long text is shown before the interesting part, in bytes.
const BEFORE: usize = 40;

/// Where a text is. A file can have millions, so the text itself stays there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub rva: u64,
    /// In bytes.
    pub len: u32,
    /// UTF-16, which most functions of Windows use, instead of UTF-8.
    pub is_wide: bool,
}

/// A text that contains what somebody looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoundText {
    pub text: Text,
    /// How many bytes after the start of a long text it is. Zero for others.
    pub at: u32,
}

impl Text {
    pub(crate) fn is_long(&self) -> bool {
        self.len as usize > LONG
    }
}

impl Binary {
    /// All texts outside of the code, sorted by their position.
    pub fn texts(&self, data: &[u8]) -> Vec<Text> {
        let mut texts = Vec::new();
        for section in self.sections.iter().filter(|section| !section.execute) {
            let bytes = section.bytes(data);
            narrow(bytes, section.rva, &mut texts);
            wide(bytes, section.rva, &mut texts);
        }
        texts.sort_unstable_by_key(|text| text.rva);
        texts
    }

    /// The places in `texts` that contain `part`, with the same `data`. ASCII
    /// letters can be large or small. If `part` is empty, these are all texts.
    pub fn find_texts(
        &self,
        data: &[u8],
        texts: &[Text],
        part: &str,
    ) -> impl Iterator<Item = FoundText> {
        let narrow = part.as_bytes().to_vec();
        let wide: Vec<u8> = part.encode_utf16().flat_map(u16::to_le_bytes).collect();
        texts.iter().flat_map(move |text| {
            let (part, step) = if text.is_wide {
                (&wide, 2)
            } else {
                (&narrow, 1)
            };
            let found = |at: usize| FoundText {
                text: *text,
                at: if text.is_long() { at as u32 } else { 0 },
            };
            let Some(first) = part.first() else {
                return vec![found(0)];
            };
            let places = self.text_bytes(data, text).windows(part.len());
            let fits = |place: &[u8]| {
                place[0].eq_ignore_ascii_case(first) && place.eq_ignore_ascii_case(part)
            };
            let places = places.enumerate().step_by(step);
            let mut places = places.filter(|(_, place)| fits(place));
            if text.is_long() {
                places.map(|(at, _)| found(at)).collect()
            } else {
                places.next().map(|(at, _)| found(at)).into_iter().collect()
            }
        })
    }

    /// Reads a text, or the part around `at` if it is long.
    pub fn read_text(&self, data: &[u8], found: &FoundText) -> String {
        let bytes = self.text_bytes(data, &found.text);
        if !found.text.is_long() {
            return read(bytes, found.text.is_wide);
        }
        let start = (found.at as usize).saturating_sub(BEFORE).min(bytes.len());
        let end = (start + LONG).min(bytes.len());
        let text = read(&bytes[start..end], found.text.is_wide);
        // The ends can be in the middle of a character.
        let text = text.trim_matches('\u{fffd}');
        let before = if start > 0 { "…" } else { "" };
        let after = if end < bytes.len() { "…" } else { "" };
        format!("{before}{text}{after}")
    }
    /// The text that starts at `rva`, if there is one. Code often uses a text
    /// that has no end of its own, so more than that can follow.
    pub fn text_at(&self, data: &[u8], rva: u64) -> Option<String> {
        let section = self.section_at(rva).filter(|section| !section.execute)?;
        let start = usize::try_from(rva - section.rva).ok()?;
        let bytes = section.bytes(data).get(start..)?;
        let bytes = &bytes[..bytes.len().min(MOST_READ)];
        let mut texts = Vec::new();
        narrow(bytes, rva, &mut texts);
        wide(bytes, rva, &mut texts);
        let text = texts.iter().find(|text| text.rva == rva)?;
        Some(read(self.text_bytes(data, text), text.is_wide))
    }

    fn text_bytes<'a>(&self, data: &'a [u8], text: &Text) -> &'a [u8] {
        let bytes = self.offset_of(text.rva).and_then(|offset| {
            let start = usize::try_from(offset).ok()?;
            data.get(start..start.checked_add(text.len as usize)?)
        });
        bytes.unwrap_or_default()
    }
}

impl Section {
    /// What the file contains of it. Less than that if the file is damaged.
    pub(crate) fn bytes<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        let position = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
        let end = position(self.offset.saturating_add(self.file_size.min(self.size)));
        data.get(position(self.offset)..end.min(data.len()))
            .unwrap_or_default()
    }
}

fn read(bytes: &[u8], is_wide: bool) -> String {
    if is_wide {
        let units = bytes.as_chunks::<2>().0.iter();
        let units: Vec<u16> = units.map(|unit| u16::from_le_bytes(*unit)).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

pub fn is_readable(byte: u8) -> bool {
    matches!(byte, b' '..=b'~' | b'\t' | b'\n' | b'\r')
}

/// Finds UTF-8, where most characters are a single byte.
fn narrow(bytes: &[u8], rva: u64, texts: &mut Vec<Text>) {
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        let mut ascii = 0;
        while let Some(byte) = bytes.get(index) {
            if is_readable(*byte) {
                ascii += 1;
                index += 1;
            } else if let Some(len) = longer(&bytes[index..]) {
                index += len;
            } else {
                break;
            }
        }
        add(texts, rva, bytes, start..index, ascii, false);
        index += 1;
    }
}

/// The length of a character that has several bytes, unless it is a control
/// character or no character at all.
fn longer(bytes: &[u8]) -> Option<usize> {
    let len = match bytes.first()? {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let text = std::str::from_utf8(bytes.get(..len)?).ok()?;
    (!text.contains(char::is_control)).then_some(len)
}

/// Finds UTF-16, which is always at an even position.
fn wide(bytes: &[u8], rva: u64, texts: &mut Vec<Text>) {
    let units = bytes.as_chunks::<2>().0;
    let mut start = 0;
    let mut ascii = 0;
    for index in 0..=units.len() {
        match units.get(index).map(|unit| u16::from_le_bytes(*unit)) {
            Some(unit) if u8::try_from(unit).is_ok_and(is_readable) => ascii += 1,
            // Letters with accents, dashes and quotation marks.
            Some(0xa0..=0x17f | 0x2010..=0x2026) => {}
            _ => {
                add(texts, rva, bytes, start * 2..index * 2, ascii, true);
                start = index + 1;
                ascii = 0;
            }
        }
    }
}

fn add(
    texts: &mut Vec<Text>,
    rva: u64,
    bytes: &[u8],
    place: std::ops::Range<usize>,
    ascii: usize,
    is_wide: bool,
) {
    let letters = bytes[place.clone()].iter();
    if ascii >= FEWEST
        && letters.filter(|byte| byte.is_ascii_alphanumeric()).count() >= FEWEST_LETTERS
        && let Ok(len) = u32::try_from(place.len())
    {
        texts.push(Text {
            rva: rva + place.start as u64,
            len,
            is_wide,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file whose section `.data` starts with `content`.
    fn file(content: &[u8]) -> (Binary, Vec<u8>) {
        let binary = crate::tests::binary();
        let mut data = vec![0; 0x1600];
        data[0x1400..0x1400 + content.len()].copy_from_slice(content);
        (binary, data)
    }

    #[test]
    fn both_kinds_of_texts_are_found() {
        let mut content = b"\x01\x02Login failed\0abc\0      \0@@@@@@\0".to_vec();
        content.resize(48, 0);
        content.extend("Zugriff für dich".encode_utf16().flat_map(u16::to_le_bytes));
        content.extend([0, 0]);
        content.extend("caf\u{e9} is open\0".as_bytes());
        let (binary, data) = file(&content);
        let texts = binary.texts(&data);
        let found = binary.find_texts(&data, &texts, "");
        let all: Vec<String> = found.map(|text| binary.read_text(&data, &text)).collect();
        assert_eq!(all, ["Login failed", "Zugriff für dich", "café is open"]);
        assert_eq!((texts[0].rva, texts[0].is_wide), (0x3002, false));
        assert_eq!((texts[1].rva, texts[1].is_wide), (0x3030, true));

        let find = |part| binary.find_texts(&data, &texts, part).count();
        assert_eq!([find("LOGIN"), find("FÜR"), find("dich")], [1, 0, 1]);
        assert_eq!(
            [find("für"), find("fé"), find(""), find("nothing")],
            [1, 1, 3, 0]
        );
    }

    #[test]
    fn long_texts_are_shown_in_parts() {
        let content = format!("{}wrong key{}wrong name", "a ".repeat(60), "b ".repeat(60));
        let (binary, data) = file(content.as_bytes());
        let texts = binary.texts(&data);
        let found: Vec<FoundText> = binary.find_texts(&data, &texts, "wrong").collect();
        assert_eq!([found[0].at, found[1].at], [120, 249]);
        let shown = binary.read_text(&data, &found[1]);
        assert!(
            shown.starts_with("…b b") && shown.ends_with("wrong name"),
            "{shown}"
        );
        assert!(binary.read_text(&data, &found[0]).contains("wrong key"));
    }

    #[test]
    fn code_can_use_a_part_of_a_text() {
        let (binary, data) = file(b"first messagesecond message\0");
        let text = |rva| binary.text_at(&data, rva);
        assert_eq!(text(0x300d).unwrap(), "second message");
        assert_eq!(text(0x301b), None, "the end");
        assert_eq!(text(0x1000), None, "code");
        assert_eq!(text(0x9000), None, "nowhere");
        // This is only in memory.
        assert_eq!(text(0x3800), None);
    }
}
