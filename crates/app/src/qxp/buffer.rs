//! The editor's text: caret, selection, edits and undo. No UI, so it is tested on its own.
//! Also the file's round trip: what is opened is saved back byte for byte.

use std::borrow::Cow;
use std::ops::Range;

use arke_core::text::{TextEncoding, bom_len, decode_text};

const UNDO_LIMIT: usize = 200;
const INDENT: &str = "    ";
const PAIRS: [(char, char); 6] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

/// Windows-1252 from 0x80 to 0x9F; the rest of the bytes are their own code point.
const CP1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

// shortcut: only the Western code page; others show wrong letters but keep their bytes.
fn from_cp1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => CP1252[usize::from(b - 0x80)],
            _ => char::from(b),
        })
        .collect()
}

fn to_cp1252(text: &str) -> Option<Vec<u8>> {
    text.chars()
        .map(|c| {
            CP1252
                .iter()
                .position(|&x| x == c)
                .map(|i| 0x80 + i as u8)
                .or_else(|| u8::try_from(c).ok().filter(|b| !(0x80..=0x9F).contains(b)))
        })
        .collect()
}

/// Valid JSON laid out one value to a line. Only the space between tokens changes: the order
/// and the way values are written stay.
pub(crate) fn pretty_json(text: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let mut out = String::with_capacity(text.len() * 2);
    let mut chars = text
        .chars()
        .filter({
            let (mut in_string, mut escaped) = (false, false);
            move |&c| {
                if in_string {
                    in_string = escaped || c != '"';
                    escaped = !escaped && c == '\\';
                    true
                } else {
                    in_string = c == '"';
                    !c.is_ascii_whitespace()
                }
            }
        })
        .peekable();
    let (mut depth, mut in_string, mut escaped) = (0_usize, false, false);
    let new_line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
            continue;
        }
        match c {
            '{' | '[' => {
                out.push(c);
                // Empty ones stay on their line.
                if let Some(end) = chars.next_if(|&next| matches!(next, '}' | ']')) {
                    out.push(end);
                } else {
                    depth += 1;
                    new_line(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                new_line(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                new_line(&mut out, depth);
            }
            ':' => out.push_str(": "),
            _ => {
                out.push(c);
                in_string = c == '"';
            }
        }
    }
    if text.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

/// How the file was written on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Format {
    pub(crate) encoding: TextEncoding,
    bom: bool,
    crlf: bool,
}

impl Format {
    /// The format `text` can be written in: a code page file that got a letter its page lacks
    /// becomes UTF-8.
    pub(crate) fn fitting(self, text: &str) -> Self {
        if self.encoding == TextEncoding::Legacy && to_cp1252(text).is_none() {
            Self {
                encoding: TextEncoding::Utf8,
                ..self
            }
        } else {
            self
        }
    }

    pub(crate) fn encode(self, text: &str) -> Vec<u8> {
        let text = if self.crlf {
            text.replace('\n', "\r\n")
        } else {
            text.to_owned()
        };
        match self.encoding {
            TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
                let le = self.encoding == TextEncoding::Utf16Le;
                self.bom
                    .then_some(0xFEFF)
                    .into_iter()
                    .chain(text.encode_utf16())
                    .flat_map(|u| if le { u.to_le_bytes() } else { u.to_be_bytes() })
                    .collect()
            }
            TextEncoding::Legacy if to_cp1252(&text).is_some() => {
                to_cp1252(&text).unwrap_or_default()
            }
            _ => {
                let mut out = if self.bom {
                    vec![0xEF, 0xBB, 0xBF]
                } else {
                    Vec::new()
                };
                out.extend_from_slice(text.as_bytes());
                out
            }
        }
    }
}

/// The text of a file, only if saving it unchanged would give the same bytes: binary files and
/// encodings we can't write back are refused instead of damaged.
// shortcut: ANSI (code page) files are refused; add the Windows codec if they turn up.
pub(crate) fn open_bytes(bytes: &[u8]) -> Option<(String, Format)> {
    let (text, encoding) = decode_text(bytes, &from_cp1252)?;
    // A code page takes any byte: control characters tell binary files apart.
    if encoding == TextEncoding::Legacy
        && bytes
            .iter()
            .any(|&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0C))
    {
        return None;
    }
    let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text
    };
    let format = Format {
        encoding,
        bom: bom_len(bytes) > 0,
        crlf,
    };
    (format.encode(&text) == bytes).then_some((text, format))
}

pub(crate) struct Buffer {
    text: String,
    /// Where the selection started; equal to `caret` when nothing is selected.
    anchor: usize,
    caret: usize,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// The last edit was typing, so more typing joins its undo step.
    typing: bool,
    /// The first byte changed since [`Buffer::take_changed`].
    changed: Option<usize>,
}

impl Buffer {
    pub(crate) fn new(text: String) -> Self {
        Self {
            text,
            anchor: 0,
            caret: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            changed: None,
        }
    }

    fn touched(&mut self, at: usize) {
        self.changed = Some(self.changed.map_or(at, |c| c.min(at)));
    }

    pub(crate) fn take_changed(&mut self) -> Option<usize> {
        self.changed.take()
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) const fn caret(&self) -> usize {
        self.caret
    }

    pub(crate) fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub(crate) fn selected(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Byte range of each line, without its line break.
    pub(crate) fn lines(&self) -> Vec<Range<usize>> {
        let mut start = 0;
        self.text
            .split('\n')
            .map(|line| {
                let range = start..start + line.len();
                start = range.end + 1;
                range
            })
            .collect()
    }

    /// Puts the caret at `to`; `extend` keeps the selection's other end.
    pub(crate) fn move_to(&mut self, to: usize, extend: bool) {
        self.caret = self.text.floor_char_boundary(to.min(self.text.len()));
        if !extend {
            self.anchor = self.caret;
        }
        self.typing = false;
    }

    pub(crate) fn select(&mut self, range: Range<usize>) {
        self.move_to(range.start, false);
        self.move_to(range.end, true);
    }

    pub(crate) fn prev(&self, at: usize) -> usize {
        self.text[..at]
            .chars()
            .next_back()
            .map_or(0, |c| at - c.len_utf8())
    }

    pub(crate) fn next(&self, at: usize) -> usize {
        self.text[at..]
            .chars()
            .next()
            .map_or(at, |c| at + c.len_utf8())
    }

    /// The start of the word before `at`.
    pub(crate) fn word_left(&self, at: usize) -> usize {
        let head = self.text[..at].trim_end_matches(|c: char| !c.is_alphanumeric());
        head.trim_end_matches(char::is_alphanumeric).len()
    }

    /// The end of the word after `at`.
    pub(crate) fn word_right(&self, at: usize) -> usize {
        let tail = self.text[at..].trim_start_matches(|c: char| !c.is_alphanumeric());
        self.text.len() - tail.trim_start_matches(char::is_alphanumeric).len()
    }

    /// Replaces `range` with `new` and leaves the caret after it.
    pub(crate) fn replace(&mut self, range: Range<usize>, new: &str) {
        if range.is_empty() && new.is_empty() {
            return;
        }
        let typed = range.is_empty() && new.chars().count() == 1 && new != "\n";
        if !(typed && self.typing) {
            if self.undo.len() == UNDO_LIMIT {
                self.undo.remove(0);
            }
            // shortcut: whole-text undo steps; fine under the 2 MB the editor opens.
            self.undo.push((self.text.clone(), self.caret));
        }
        self.redo.clear();
        self.touched(range.start);
        self.text.replace_range(range.clone(), new);
        self.caret = range.start + new.len();
        self.anchor = self.caret;
        self.typing = typed;
    }

    pub(crate) fn insert(&mut self, new: &str) {
        self.replace(self.selection(), new);
    }

    /// Returns whether there was a step to take.
    pub(crate) fn undo(&mut self, redo: bool) -> bool {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some((text, caret)) = from.pop() else {
            return false;
        };
        to.push((std::mem::replace(&mut self.text, text), self.caret));
        self.caret = caret.min(self.text.len());
        self.anchor = self.caret;
        self.typing = false;
        self.touched(0);
        true
    }

    fn char_after(&self, at: usize) -> Option<char> {
        self.text[at..].chars().next()
    }

    fn char_before(&self, at: usize) -> Option<char> {
        self.text[..at].chars().next_back()
    }

    /// Typing in code: an opener brings its closer (or wraps the selection), and typing the
    /// closer that is already there steps over it. False: insert it as any text.
    pub(crate) fn type_pair(&mut self, typed: &str) -> bool {
        let mut chars = typed.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return false;
        };
        let range = self.selection();
        let next = self.char_after(range.end);
        if range.is_empty() && next == Some(c) && PAIRS.iter().any(|&(_, close)| close == c) {
            self.move_to(self.caret + c.len_utf8(), false);
            return true;
        }
        let Some(&(open, close)) = PAIRS.iter().find(|&&(open, _)| open == c) else {
            return false;
        };
        if range.is_empty() {
            // Not before a word, nor a quote after one (`don't`).
            let word_next = next.is_some_and(char::is_alphanumeric);
            let word_quote = open == close
                && self
                    .char_before(range.start)
                    .is_some_and(char::is_alphanumeric);
            if word_next || word_quote {
                return false;
            }
        }
        let inner = self.selected().to_owned();
        self.replace(range.clone(), &format!("{open}{inner}{close}"));
        let start = range.start + open.len_utf8();
        self.select(start..start + inner.len());
        true
    }

    /// Whether the caret sits between an opener and its closer, so Backspace takes both.
    pub(crate) fn between_pair(&self) -> bool {
        self.selection().is_empty()
            && PAIRS.iter().any(|&(open, close)| {
                self.char_before(self.caret) == Some(open)
                    && self.char_after(self.caret) == Some(close)
            })
    }

    /// Enter: the new line keeps the indent, one more after an opener.
    pub(crate) fn new_line(&mut self) {
        let start = self.text[..self.selection().start]
            .rfind('\n')
            .map_or(0, |i| i + 1);
        let head = &self.text[start..self.selection().start];
        let mut indent: String = head
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let opener = head.trim_end().chars().next_back();
        let closes = opener.is_some_and(|o| {
            PAIRS[..3].iter().any(|&(open, close)| {
                open == o && self.char_after(self.selection().end) == Some(close)
            })
        });
        if !matches!(opener, Some('(' | '[' | '{' | ':')) {
            self.insert(&format!("\n{indent}"));
            return;
        }
        let closing = indent.clone();
        indent.push_str(if closing.contains('\t') { "\t" } else { INDENT });
        self.insert(&format!("\n{indent}"));
        if closes {
            let at = self.caret;
            self.insert(&format!("\n{closing}"));
            self.move_to(at, false);
        }
    }

    /// The whole lines the selection touches.
    fn selected_lines(&self) -> Range<usize> {
        let range = self.selection();
        let start = self.text[..range.start].rfind('\n').map_or(0, |i| i + 1);
        // A selection ending at a line's start doesn't take that line.
        let end = if range.end > range.start && self.text[..range.end].ends_with('\n') {
            range.end - 1
        } else {
            range.end
        };
        let end = self.text[end..]
            .find('\n')
            .map_or(self.text.len(), |i| end + i);
        start..end
    }

    /// Rewrites the selected lines as one undo step and leaves them selected.
    fn map_lines(&mut self, map: impl Fn(&str) -> Cow<'_, str>) {
        let range = self.selected_lines();
        let old = &self.text[range.clone()];
        let new = old.split('\n').map(map).collect::<Vec<_>>().join("\n");
        if new == old {
            return;
        }
        let one_line = !old.contains('\n') && self.selection().is_empty();
        let from_end = range.end - self.caret.min(range.end);
        self.replace(range.clone(), &new);
        let end = range.start + new.len();
        if one_line {
            self.move_to(end.saturating_sub(from_end).max(range.start), false);
        } else {
            self.select(range.start..end);
        }
    }

    /// Tab with several lines selected, and Shift+Tab.
    pub(crate) fn indent(&mut self, out: bool) {
        self.map_lines(|line| {
            if out {
                let spaces = line.len() - line.trim_start_matches(' ').len();
                let cut = if line.starts_with('\t') {
                    1
                } else {
                    spaces.min(INDENT.len())
                };
                line[cut..].into()
            } else if line.is_empty() {
                line.into()
            } else {
                format!("{INDENT}{line}").into()
            }
        });
    }

    /// Ctrl+/: comments the selected lines, or uncomments them when all of them are.
    pub(crate) fn toggle_comment(&mut self, token: &str) {
        let lines = &self.text[self.selected_lines()];
        let commented = lines
            .split('\n')
            .filter(|l| !l.trim().is_empty())
            .all(|l| l.trim_start().starts_with(token));
        self.map_lines(|line| {
            let body = line.trim_start();
            let indent = &line[..line.len() - body.len()];
            if body.is_empty() {
                line.into()
            } else if commented {
                let rest = body.strip_prefix(token).unwrap_or(body);
                format!("{indent}{}", rest.strip_prefix(' ').unwrap_or(rest)).into()
            } else {
                format!("{indent}{token} {body}").into()
            }
        });
    }

    /// The bracket beside the caret and its partner.
    // shortcut: brackets inside strings and comments count too.
    pub(crate) fn matching_bracket(&self) -> Option<(usize, usize)> {
        let brackets = &PAIRS[..3];
        let is_bracket = |c: char| brackets.iter().any(|&(o, cl)| c == o || c == cl);
        let at = match (self.char_before(self.caret), self.char_after(self.caret)) {
            (_, Some(c)) if is_bracket(c) => self.caret,
            (Some(c), _) if is_bracket(c) => self.caret - 1,
            _ => return None,
        };
        let c = self.char_after(at)?;
        let &(open, close) = brackets.iter().find(|&&(o, cl)| c == o || c == cl)?;
        let mut depth = 0usize;
        let step = |(i, d): (usize, char)| {
            if d == c {
                depth += 1;
            } else if d == if c == open { close } else { open } {
                depth -= 1;
            }
            (depth == 0).then_some(i)
        };
        let other = if c == open {
            self.text[at..]
                .char_indices()
                .map(|(i, d)| (at + i, d))
                .find_map(step)
        } else {
            self.text[..=at].char_indices().rev().find_map(step)
        }?;
        Some((at, other))
    }

    /// The next match of `needle` from `from`, ignoring case, going round the end.
    pub(crate) fn find(&self, needle: &str, from: usize, back: bool) -> Option<Range<usize>> {
        let needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
        if needle.is_empty() {
            return None;
        }
        let matches = |start: usize| {
            let mut want = needle.iter();
            for (i, c) in self.text[start..].char_indices() {
                for low in c.to_lowercase() {
                    if want.next() != Some(&low) {
                        return None;
                    }
                }
                if want.len() == 0 {
                    return Some(start..start + i + c.len_utf8());
                }
            }
            None
        };
        let starts = || self.text.char_indices().map(|(i, _)| i);
        if back {
            starts()
                .rev()
                .filter(|&i| i < from)
                .chain(starts().rev().filter(|&i| i >= from))
                .find_map(matches)
        } else {
            starts()
                .filter(|&i| i >= from)
                .chain(starts().filter(|&i| i < from))
                .find_map(matches)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_back_the_same_bytes_or_refuses() {
        for bytes in [
            b"a\nb\n".as_slice(),
            b"\xEF\xBB\xBFuno\r\ndos\r\n",
            b"mezcla\r\ny\n",
            b"\xFF\xFEh\0\r\0\n\0",
            "ñandú".as_bytes(),
            b"",
        ] {
            let (text, format) = open_bytes(bytes).expect("editable");
            assert_eq!(format.encode(&text), bytes);
        }
        assert!(open_bytes(b"\x89PNG\0\0").is_none(), "binary");
        let (text, format) = open_bytes(b"caf\xE9 \x80 y mucho mas texto\r\n").expect("ANSI");
        assert_eq!(text, "café € y mucho mas texto\n");
        assert_eq!(format.encode(&text), b"caf\xE9 \x80 y mucho mas texto\r\n");
        assert_eq!(
            format.fitting("→").encode("→"),
            "→".as_bytes(),
            "becomes UTF-8"
        );
    }

    #[test]
    fn code_editing_aids() {
        let mut b = Buffer::new(String::new());
        assert!(b.type_pair("{"));
        assert!(b.between_pair());
        b.new_line();
        assert_eq!(b.text(), "{\n    \n}");
        b.insert("f");
        assert!(b.type_pair("("));
        assert!(b.type_pair(")"), "steps over");
        assert_eq!(b.text(), "{\n    f()\n}");
        assert_eq!(b.matching_bracket(), Some((8, 7)));
        b.select(0..b.text().len());
        b.indent(false);
        assert_eq!(b.text(), "    {\n        f()\n    }");
        b.indent(true);
        b.toggle_comment("//");
        assert_eq!(b.text(), "// {\n    // f()\n// }");
        b.toggle_comment("//");
        assert_eq!(b.text(), "{\n    f()\n}");
        assert_eq!(b.find("F(", 0, false), Some(6..8));
        assert_eq!(b.find("{", 1, false), Some(0..1), "round the end");
        assert_eq!(b.find("zz", 0, false), None);
    }

    #[test]
    fn edits_undo_and_redo() {
        let mut b = Buffer::new(String::new());
        for c in ["h", "o", "l", "a"] {
            b.insert(c);
        }
        b.insert("\n");
        b.insert("mundo");
        assert_eq!(b.text(), "hola\nmundo");
        assert_eq!(b.lines(), [0..4, 5..10]);
        assert!(b.undo(false) && b.undo(false));
        assert_eq!(b.text(), "hola");
        assert!(b.undo(false), "the typed word is one step");
        assert_eq!(b.text(), "");
        assert!(b.undo(true));
        assert_eq!(b.text(), "hola");
        b.select(0..4);
        b.insert("adiós");
        assert_eq!(b.text(), "adiós");
        assert_eq!(b.prev(b.caret()), 5);
        assert_eq!(b.word_left(b.caret()), 0);
        assert_eq!(b.word_right(0), b.text().len());
    }
}
