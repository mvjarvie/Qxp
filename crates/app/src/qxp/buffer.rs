//! The editor's text: caret, selection, edits and undo. No UI, so it is tested on its own.
//! Also the file's round trip: what is opened is saved back byte for byte.

use std::ops::Range;

use arke_core::text::{TextEncoding, bom_len, decode_text};

const UNDO_LIMIT: usize = 200;

/// How the file was written on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Format {
    pub(crate) encoding: TextEncoding,
    bom: bool,
    crlf: bool,
}

impl Format {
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
    let (text, encoding) = decode_text(bytes, &|_| String::new())?;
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
        }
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
        true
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
        assert!(open_bytes(b"caf\xE9").is_none(), "ANSI");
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
