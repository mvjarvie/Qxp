//! One line of the file as it is drawn: some of its text left out (Markdown's marks), changed
//! (a secret's dots, a tab's spaces) or added, with the way between both.

use std::ops::Range;

use super::highlight::Kind;

/// Columns from one tab stop to the next.
const TAB: usize = 4;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Ink {
    #[default]
    Plain,
    /// A mark: drawn quietly.
    Dim,
    Muted,
    Accent,
    Code(Kind),
    Bad,
    Warn,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags of one run"
)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Look {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) strike: bool,
    pub(crate) underline: bool,
    /// The fixed width letter inside prose.
    pub(crate) mono: bool,
    /// A faint background (`code`, ==marked==).
    pub(crate) wash: bool,
    pub(crate) ink: Ink,
}

/// What a click on a piece does.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Act {
    #[default]
    None,
    /// Ticks or unticks the task.
    Check,
    /// Opens the folded block.
    Unfold,
}

#[derive(Clone, Debug)]
pub(crate) struct Seg {
    /// Bytes of the line in the file.
    pub(crate) src: Range<usize>,
    /// Bytes of it as drawn.
    pub(crate) disp: Range<usize>,
    /// Drawn as it is in the file.
    same: bool,
    pub(crate) look: Look,
    pub(crate) act: Act,
}

/// What is drawn behind the whole row.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Block {
    #[default]
    Plain,
    Code,
    Quote,
    /// A line across, with nothing written.
    Rule,
    /// A table's first row.
    Head,
    Table,
}

#[derive(Clone, Debug)]
pub(crate) struct Line {
    pub(crate) text: String,
    pub(crate) segs: Vec<Seg>,
    /// Letter size, against the normal one.
    pub(crate) scale: f32,
    pub(crate) block: Block,
    /// Bytes of `text` a wrapped line's next rows start under.
    pub(crate) hang: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            text: String::new(),
            segs: Vec::new(),
            scale: 1.,
            block: Block::Plain,
            hang: 0,
        }
    }
}

impl Line {
    pub(crate) fn plain(source: &str) -> Self {
        let mut line = Self::default();
        line.push(source, 0..source.len(), Look::default());
        line
    }

    /// `src` of the line `source` as it is; a tab goes to its next stop.
    pub(crate) fn push(&mut self, source: &str, src: Range<usize>, look: Look) {
        let mut at = src.start;
        for (i, c) in source[src.clone()].char_indices() {
            if c != '\t' && c != '\r' {
                continue;
            }
            let i = src.start + i;
            self.copy(source, at..i, look);
            if c == '\t' {
                let column = self.text.chars().count();
                self.put(i..i + 1, &" ".repeat(TAB - column % TAB), look, Act::None);
            } else {
                self.put(i..i + 1, "", look, Act::None);
            }
            at = i + 1;
        }
        self.copy(source, at..src.end, look);
    }

    fn copy(&mut self, source: &str, src: Range<usize>, look: Look) {
        if src.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(&source[src.clone()]);
        self.segs.push(Seg {
            src,
            disp: start..self.text.len(),
            same: true,
            look,
            act: Act::None,
        });
    }

    /// `shown` instead of `src` (nothing at all with `""`).
    pub(crate) fn put(&mut self, src: Range<usize>, shown: &str, look: Look, act: Act) {
        let start = self.text.len();
        self.text.push_str(shown);
        self.segs.push(Seg {
            src,
            disp: start..self.text.len(),
            same: false,
            look,
            act,
        });
    }

    /// Where the file's byte `at` is drawn.
    pub(crate) fn to_disp(&self, at: usize) -> usize {
        for seg in &self.segs {
            if at < seg.src.end {
                return if seg.same {
                    seg.disp.start + at.saturating_sub(seg.src.start)
                } else {
                    seg.disp.start
                };
            }
        }
        // After the last piece that is in the file (a folded block's dots are not).
        self.segs
            .iter()
            .rev()
            .find(|s| !s.src.is_empty())
            .map_or(0, |s| s.disp.end)
    }

    /// The file's byte drawn at `at`.
    pub(crate) fn to_src(&self, at: usize) -> usize {
        for seg in &self.segs {
            if at < seg.disp.end {
                return if seg.same {
                    seg.src.start + at.saturating_sub(seg.disp.start)
                } else if at - seg.disp.start <= seg.disp.len() / 2 {
                    seg.src.start
                } else {
                    seg.src.end
                };
            }
        }
        self.segs.last().map_or(0, |s| s.src.end)
    }

    pub(crate) fn seg_at(&self, at: usize) -> Option<&Seg> {
        self.segs.iter().find(|s| s.disp.contains(&at))
    }
}

/// The level a log's line says it is of.
pub(crate) fn log_ink(line: &str) -> Ink {
    let has = |words: &[&str]| {
        line.split(|c: char| !c.is_ascii_alphanumeric())
            .take(16)
            .any(|word| words.iter().any(|w| word.eq_ignore_ascii_case(w)))
    };
    if has(&["error", "fatal", "critical", "panic", "err", "severe"]) {
        Ink::Bad
    } else if has(&["warn", "warning"]) {
        Ink::Warn
    } else if has(&["debug", "trace", "verbose"]) {
        Ink::Muted
    } else {
        Ink::Plain
    }
}

/// `NAME=value` with the value as dots, however long it is. A comment stays.
pub(crate) fn masked(source: &str) -> Line {
    let mut line = Line::default();
    let equals = source
        .find('=')
        .filter(|_| !source.trim_start().starts_with('#'))
        .map(|i| i + 1)
        .filter(|&i| !source[i..].trim().is_empty());
    let Some(at) = equals else {
        return Line::plain(source);
    };
    line.push(source, 0..at, Look::default());
    let dim = Look {
        ink: Ink::Muted,
        ..Look::default()
    };
    line.put(at..source.len(), &"\u{2022}".repeat(8), dim, Act::None);
    line
}

/// The web addresses of a line.
pub(crate) fn web_addresses(line: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = line[from..].find("http") {
        let start = from + i;
        let rest = &line[start..];
        if !rest.starts_with("http://") && !rest.starts_with("https://") {
            from = start + 4;
            continue;
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '|'))
            .unwrap_or(rest.len());
        // The full stop or bracket after an address is the sentence's.
        let mut found = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*']);
        if !found.contains('(') {
            found = found.split(')').next().unwrap_or(found);
        }
        out.push(start..start + found.len());
        from = start + found.len().max(4);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_both_ways() {
        let mut line = Line::default();
        let source = "a**bé**\tc";
        let look = Look::default();
        line.push(source, 0..1, look);
        line.put(1..3, "", look, Act::None);
        line.push(source, 3..6, look);
        line.put(6..8, "", look, Act::None);
        line.push(source, 8..10, look);
        assert_eq!(line.text, "abé c");
        assert_eq!(line.to_disp(0), 0);
        assert_eq!(line.to_disp(2), 1, "inside a hidden mark");
        assert_eq!(line.to_disp(4), 2);
        assert_eq!(line.to_disp(10), line.text.len());
        assert_eq!(line.to_src(1), 3, "after the hidden mark");
        assert_eq!(line.to_src(line.text.len()), 10);
        assert_eq!(Line::default().to_src(0), 0);
        assert_eq!(Line::plain("\tx").text, "    x");
    }

    #[test]
    fn secrets_levels_and_addresses() {
        let line = masked("CLAVE=abc");
        assert_eq!(
            line.text,
            "CLAVE=\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}"
        );
        assert_eq!(line.to_src(line.text.len()), 9);
        assert_eq!(masked("# a=b").text, "# a=b");
        assert_eq!(log_ink("2026-01-01 [ERROR] x"), Ink::Bad);
        assert_eq!(log_ink("sin errores"), Ink::Plain);
        let text = "ver (https://a.b/c). http://x.y, httpfoo";
        let found: Vec<_> = web_addresses(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(found, ["https://a.b/c", "http://x.y"]);
    }
}
