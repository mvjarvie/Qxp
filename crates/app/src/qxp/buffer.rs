//! The editor's text: caret, selection, edits and undo. No UI, so it is tested on its own.
//! Also the file's round trip: what is opened is saved back byte for byte.

use std::borrow::Cow;
use std::ops::Range;

use arke_core::text::{TextEncoding, bom_len, decode_text};

const UNDO_LIMIT: usize = 200;
/// Undo steps are whole texts: the oldest go when they add up to more than this.
const UNDO_BYTES: usize = 64 << 20;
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

/// The text of a JSON without the space between its tokens.
fn bare_json(text: &str) -> impl Iterator<Item = char> + '_ {
    let (mut in_string, mut escaped) = (false, false);
    text.chars().filter(move |&c| {
        if in_string {
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
            true
        } else {
            in_string = c == '"';
            !c.is_ascii_whitespace()
        }
    })
}

/// Valid JSON in one line.
pub(crate) fn compact_json(text: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    Some(bare_json(text).collect())
}

/// Valid JSON laid out one value to a line. Only the space between tokens changes: the order
/// and the way values are written stay.
pub(crate) fn pretty_json(text: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let mut out = String::with_capacity(text.len() * 2);
    let mut chars = bare_json(text).peekable();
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
    pub(crate) bom: bool,
    crlf: bool,
}

impl Format {
    pub(crate) const UTF8: Self = Self {
        encoding: TextEncoding::Utf8,
        bom: false,
        crlf: false,
    };

    /// UTF-8, with the mark at its start that says so or without it.
    pub(crate) const fn utf8(self, bom: bool) -> Self {
        Self {
            encoding: TextEncoding::Utf8,
            bom,
            crlf: self.crlf,
        }
    }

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
    /// Goes up with every change of the text.
    rev: u64,
    /// The other carets (anchor, caret) while there is more than one.
    extra: Vec<(usize, usize)>,
    /// An edit by every caret is one undo step: `Some(true)` once it was taken.
    group: Option<bool>,
    /// What one level of indentation is in this file.
    unit: String,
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
            rev: 0,
            extra: Vec::new(),
            group: None,
            unit: INDENT.to_owned(),
        }
    }

    pub(crate) const fn rev(&self) -> u64 {
        self.rev
    }

    /// Takes the indentation the text already has: the tab, or its shortest run of spaces.
    /// Returns its width in columns.
    pub(crate) fn detect_indent(&mut self) -> usize {
        let mut least = usize::MAX;
        for line in self.text.lines().take(500) {
            if line.starts_with('\t') {
                "\t".clone_into(&mut self.unit);
                return INDENT.len();
            }
            let spaces = line.len() - line.trim_start_matches(' ').len();
            // One space is a comment's continuation, not a level.
            if spaces > 1 && spaces < line.len() {
                least = least.min(spaces);
            }
        }
        if least > 8 {
            // Nothing to go by: what Tab writes is a tab.
            "\t".clone_into(&mut self.unit);
            return INDENT.len();
        }
        self.unit = " ".repeat(least);
        least
    }

    /// More text at the end (a program's output, a log that grew): not an edit, nothing to undo.
    pub(crate) fn append(&mut self, more: &str) {
        self.touched(self.text.len());
        self.text.push_str(more);
    }

    /// The text as it is on disk now, the caret where it was.
    pub(crate) fn reload(&mut self, text: String) {
        let (caret, unit, rev) = (self.caret, std::mem::take(&mut self.unit), self.rev);
        *self = Self::new(text);
        self.unit = unit;
        self.rev = rev;
        self.touched(0);
        self.move_to(caret, false);
    }

    fn touched(&mut self, at: usize) {
        self.changed = Some(self.changed.map_or(at, |c| c.min(at)));
        self.rev += 1;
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
        if !(typed && self.typing || self.group == Some(true)) {
            self.group = self.group.map(|_| true);
            let mut bytes: usize = self.undo.iter().map(|(t, _)| t.len()).sum();
            while self.undo.len() == UNDO_LIMIT || (bytes > UNDO_BYTES && !self.undo.is_empty()) {
                bytes -= self.undo.remove(0).0.len();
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
        self.extra.clear();
        self.typing = false;
        self.touched(0);
        true
    }

    /// The selection of every caret, the main one's last.
    pub(crate) fn selections(&self) -> Vec<(Range<usize>, usize)> {
        self.extra
            .iter()
            .copied()
            .chain([(self.anchor, self.caret)])
            .map(|(a, c)| (a.min(c)..a.max(c), c))
            .collect()
    }

    pub(crate) fn many(&self) -> bool {
        !self.extra.is_empty()
    }

    /// Back to the main caret. False: it was the only one.
    pub(crate) fn one_caret(&mut self) -> bool {
        let many = self.many();
        self.extra.clear();
        many
    }

    /// One more caret, the main one from now on.
    pub(crate) fn add_caret(&mut self, range: Range<usize>) {
        let old = (self.anchor, self.caret);
        self.select(range);
        self.extra.push(old);
        self.merge();
    }

    /// Carets that came to the same place are one.
    fn merge(&mut self) {
        let main = self.selection();
        let mut kept: Vec<Range<usize>> = vec![main];
        self.extra.retain(|&(a, c)| {
            let range = a.min(c)..a.max(c);
            let apart = kept
                .iter()
                .all(|k| *k != range && (range.end <= k.start || range.start >= k.end));
            if apart {
                kept.push(range);
            }
            apart
        });
    }

    /// Each caret to its place in `to`, in the order of [`Buffer::selections`]; `extend` keeps
    /// the selections' other ends.
    pub(crate) fn move_all(&mut self, to: &[usize], extend: bool) {
        let Some((&main, rest)) = to.split_last() else {
            return;
        };
        for (pair, &at) in self.extra.iter_mut().zip(rest) {
            pair.1 = self.text.floor_char_boundary(at.min(self.text.len()));
            if !extend {
                pair.0 = pair.1;
            }
        }
        self.move_to(main, extend);
        self.merge();
    }

    /// The word at `at`, or the one that ends there.
    pub(crate) fn word_around(&self, at: usize) -> Range<usize> {
        let part = |c: char| c.is_alphanumeric() || c == '_';
        let start = self.text[..at].trim_end_matches(part).len();
        let tail = &self.text[at..];
        let end = self.text.len() - tail.trim_start_matches(part).len();
        if start < end {
            start..end
        } else {
            at..self.next(at)
        }
    }

    /// Tab: to the next level, with what the file is indented with.
    pub(crate) fn insert_indent(&mut self) {
        let unit = self.unit.clone();
        self.insert(&unit);
    }

    /// Does `edit` as each caret in turn, all in one undo step.
    pub(crate) fn each(&mut self, mut edit: impl FnMut(&mut Self)) {
        if self.extra.is_empty() {
            edit(self);
            return;
        }
        let main = (self.anchor, self.caret);
        let mut all = std::mem::take(&mut self.extra);
        all.push(main);
        all.sort_by_key(|&(a, c)| a.min(c));
        let at = all.iter().position(|&s| s == main).unwrap_or(0);
        self.group = Some(false);
        // How much the carets before moved the text of the ones after.
        let mut moved = 0_isize;
        let typing = self.typing;
        let mut typed = typing;
        for (anchor, caret) in &mut all {
            self.anchor = anchor.saturating_add_signed(moved);
            self.caret = caret.saturating_add_signed(moved);
            self.typing = typing;
            let before = self.text.len();
            edit(self);
            moved += self.text.len().cast_signed() - before.cast_signed();
            typed = self.typing;
            (*anchor, *caret) = (self.anchor, self.caret);
        }
        self.group = None;
        self.typing = typed;
        (self.anchor, self.caret) = all.remove(at);
        self.extra = all;
        self.merge();
    }

    /// Ctrl+D: the word at the caret, then the next place with the same text as one more caret.
    pub(crate) fn add_next(&mut self) {
        if self.selection().is_empty() {
            let word = self.word_around(self.caret);
            if self.text[word.clone()].trim() != "" {
                self.select(word);
            }
            return;
        }
        let needle = self.selected().to_owned();
        let Some(found) = self.find(&needle, self.selection().end, false) else {
            return;
        };
        if self.selections().iter().all(|(r, _)| *r != found) {
            self.add_caret(found);
        }
    }

    /// Alt+Up/Down: the selected lines trade places with the one above or below.
    pub(crate) fn move_lines(&mut self, up: bool) {
        let lines = self.selected_lines();
        let (from, to) = (self.anchor - lines.start, self.caret - lines.start);
        let block = self.text[lines.clone()].to_owned();
        let start = if up {
            let Some(above) = lines.start.checked_sub(1) else {
                return;
            };
            let first = self.text[..above].rfind('\n').map_or(0, |i| i + 1);
            let other = self.text[first..above].to_owned();
            self.replace(first..lines.end, &format!("{block}\n{other}"));
            first
        } else {
            if lines.end == self.text.len() {
                return;
            }
            let next = lines.end + 1;
            let last = self.text[next..]
                .find('\n')
                .map_or(self.text.len(), |i| next + i);
            let other = self.text[next..last].to_owned();
            self.replace(lines.start..last, &format!("{other}\n{block}"));
            lines.start + other.len() + 1
        };
        self.move_to(start + from, false);
        self.move_to(start + to, true);
    }

    /// Shift+Alt+Up/Down: the selected lines again, the caret in the copy above or below.
    pub(crate) fn duplicate_lines(&mut self, up: bool) {
        let lines = self.selected_lines();
        let (from, to) = (self.anchor, self.caret);
        let block = self.text[lines.clone()].to_owned();
        self.replace(lines.end..lines.end, &format!("\n{block}"));
        let by = if up { 0 } else { block.len() + 1 };
        self.move_to(from + by, false);
        self.move_to(to + by, true);
    }

    /// Ctrl+Shift+K.
    pub(crate) fn delete_lines(&mut self) {
        let lines = self.selected_lines();
        let range = if lines.end < self.text.len() {
            lines.start..lines.end + 1
        } else {
            lines.start.saturating_sub(1)..lines.end
        };
        self.replace(range, "");
    }

    /// Every match of `needle` within `range`.
    pub(crate) fn matches(&self, needle: &str, range: Range<usize>) -> Vec<Range<usize>> {
        let needle = fold_case(needle);
        let mut out = Vec::new();
        let mut at = range.start;
        while !needle.is_empty() && at < range.end {
            match self.match_at(&needle, at) {
                Some(found) if found.end <= range.end => {
                    at = found.end;
                    out.push(found);
                }
                _ => at = self.next(at),
            }
        }
        out
    }

    /// Returns how many there were.
    pub(crate) fn replace_all(&mut self, needle: &str, new: &str) -> usize {
        let found = self.matches(needle, 0..self.text.len());
        if found.is_empty() {
            return 0;
        }
        let mut out = String::with_capacity(self.text.len());
        let mut at = 0;
        for range in &found {
            out.push_str(&self.text[at..range.start]);
            out.push_str(new);
            at = range.end;
        }
        out.push_str(&self.text[at..]);
        let caret = self.caret;
        self.extra.clear();
        self.replace(0..self.text.len(), &out);
        self.move_to(caret, false);
        found.len()
    }

    /// Enter in prose: a list goes on (`- `, `3. `, `- [ ] `, `> `), and ends on an empty item.
    pub(crate) fn new_line_prose(&mut self, lists: bool) {
        let at = self.selection().start;
        let start = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let head = &self.text[start..at];
        let Some((mark, next)) = lists.then(|| list_prefix(head)).flatten() else {
            self.insert("\n");
            return;
        };
        if head.len() == mark && self.selection().is_empty() {
            self.replace(start..at, "");
        } else {
            self.insert(&format!("\n{next}"));
        }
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
        indent.push_str(&self.unit);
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
        let unit = self.unit.clone();
        self.map_lines(|line| {
            if out {
                let spaces = line.len() - line.trim_start_matches(' ').len();
                let level = if unit == "\t" {
                    INDENT.len()
                } else {
                    unit.len()
                };
                let cut = if line.starts_with('\t') {
                    1
                } else {
                    spaces.min(level)
                };
                line[cut..].into()
            } else if line.is_empty() {
                line.into()
            } else {
                format!("{unit}{line}").into()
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

    fn match_at(&self, needle: &[char], start: usize) -> Option<Range<usize>> {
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
    }

    /// The next match of `needle` from `from`, ignoring case, going round the end.
    pub(crate) fn find(&self, needle: &str, from: usize, back: bool) -> Option<Range<usize>> {
        let needle = fold_case(needle);
        if needle.is_empty() {
            return None;
        }
        let matches = |start: usize| self.match_at(&needle, start);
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

fn fold_case(needle: &str) -> Vec<char> {
    needle.chars().flat_map(char::to_lowercase).collect()
}

/// How long the list mark a line starts with is (its indent included), and what the next item
/// starts with.
fn list_prefix(line: &str) -> Option<(usize, String)> {
    let body = line.trim_start();
    let indent = &line[..line.len() - body.len()];
    for mark in ["- [ ] ", "- [x] ", "- [X] "] {
        if body.starts_with(mark) {
            return Some((indent.len() + mark.len(), format!("{indent}- [ ] ")));
        }
    }
    for mark in ["- ", "* ", "+ ", "> "] {
        if body.starts_with(mark) {
            return Some((indent.len() + mark.len(), format!("{indent}{mark}")));
        }
    }
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let number: u64 = body[..digits].parse().ok()?;
    body[digits..].starts_with(". ").then(|| {
        (
            indent.len() + digits + 2,
            format!("{indent}{}. ", number.saturating_add(1)),
        )
    })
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
    fn several_carets_edit_as_one() {
        let mut b = Buffer::new("uno dos uno dos uno".to_owned());
        b.select(0..3);
        b.add_next();
        b.add_next();
        b.add_next();
        assert_eq!(b.selections().len(), 3, "each match once");
        b.each(|b| b.insert("x"));
        b.each(|b| b.insert("y"));
        assert_eq!(b.text(), "xy dos xy dos xy");
        b.each(|b| {
            let at = b.caret();
            b.replace(b.prev(at)..at, "");
        });
        assert_eq!(b.text(), "x dos x dos x");
        assert!(b.undo(false) && b.undo(false));
        assert!(b.undo(false), "one step for all the carets");
        assert_eq!(b.text(), "uno dos uno dos uno");
        assert!(!b.many());
    }

    #[test]
    fn lines_move_double_and_go() {
        let mut b = Buffer::new("a\nb\nc".to_owned());
        b.move_to(2, false);
        b.move_lines(true);
        assert_eq!((b.text(), b.caret()), ("b\na\nc", 0));
        b.move_lines(true);
        assert_eq!(b.text(), "b\na\nc", "nothing above the first");
        b.move_lines(false);
        b.move_lines(false);
        assert_eq!((b.text(), b.caret()), ("a\nc\nb", 4));
        b.duplicate_lines(false);
        assert_eq!((b.text(), b.caret()), ("a\nc\nb\nb", 6));
        b.delete_lines();
        b.move_to(0, false);
        b.delete_lines();
        assert_eq!(b.text(), "c\nb");
    }

    #[test]
    fn replaces_all_and_finds_the_indent() {
        let mut b = Buffer::new("Aa áÁ aa".to_owned());
        assert_eq!(b.replace_all("a", "ñ"), 4);
        assert_eq!(b.text(), "ññ áÁ ññ");
        assert_eq!(b.replace_all("zz", ""), 0);
        let mut b = Buffer::new("a:\n  b: 1\n".to_owned());
        assert_eq!(b.detect_indent(), 2);
        b.move_to(2, false);
        b.new_line();
        assert_eq!(b.text(), "a:\n  \n  b: 1\n");
    }

    #[test]
    fn a_list_goes_on() {
        let mut b = Buffer::new("  9. nueve".to_owned());
        b.move_to(99, false);
        b.new_line_prose(true);
        assert_eq!(b.text(), "  9. nueve\n  10. ");
        b.new_line_prose(true);
        assert_eq!(b.text(), "  9. nueve\n", "an empty item ends it");
        let mut b = Buffer::new("- [x] hecho".to_owned());
        b.move_to(99, false);
        b.new_line_prose(true);
        assert!(b.text().ends_with("\n- [ ] "));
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
