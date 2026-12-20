//! Markdown seen as it reads: headings, bold, italic and code look like what they say, the
//! marks around them dimmed. One line at a time, so a fenced block is not known.
// shortcut: marks stay visible (dimmed) rather than hidden off the caret's line, as Obsidian
// does; hiding needs the text's offsets mapped to what is drawn.

use std::ops::Range;

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags of one run"
)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Look {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) code: bool,
    /// A mark (`**`, `#`, a backtick): drawn quietly.
    pub(crate) dim: bool,
    pub(crate) heading: bool,
}

/// The line cut into runs that cover all of it, each with its look.
pub(crate) fn looks(line: &str) -> Vec<(Range<usize>, Look)> {
    let mut out: Vec<(Range<usize>, Look)> = Vec::new();
    let mut base = Look::default();
    let mut from = 0;
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
        out.push((
            0..hashes + 1,
            Look {
                dim: true,
                heading: true,
                ..base
            },
        ));
        base = Look {
            bold: true,
            heading: true,
            ..base
        };
        from = hashes + 1;
    } else if line.starts_with("> ") {
        out.push((0..2, Look { dim: true, ..base }));
        base.italic = true;
        from = 2;
    } else if let Some(n) = list_mark(line) {
        out.push((0..n, Look { dim: true, ..base }));
        from = n;
    }
    let mut at = from;
    let mut plain = from;
    let flush = |out: &mut Vec<(Range<usize>, Look)>, to: usize, plain: usize| {
        if to > plain {
            out.push((plain..to, base));
        }
    };
    while at < line.len() {
        let rest = &line[at..];
        let found = [
            ("**", true, false, false),
            ("`", false, false, true),
            ("*", false, true, false),
        ]
        .into_iter()
        .find(|(mark, ..)| rest.starts_with(mark))
        .and_then(|(mark, bold, italic, code)| {
            let end = rest[mark.len()..].find(mark)? + mark.len();
            // Not an empty pair, nor one opening on a space (`2 * 3 * 4`).
            (end > mark.len() && !rest[mark.len()..].starts_with(' ')).then_some((
                mark.len(),
                end,
                bold,
                italic,
                code,
            ))
        });
        let Some((m, end, bold, italic, code)) = found else {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        flush(&mut out, at, plain);
        let dim = Look { dim: true, ..base };
        out.push((at..at + m, dim));
        let inner = Look {
            bold: base.bold || bold,
            italic: base.italic || italic,
            code,
            ..base
        };
        out.push((at + m..at + end, inner));
        out.push((at + end..at + end + m, dim));
        at += end + m;
        plain = at;
    }
    flush(&mut out, line.len(), plain);
    out
}

/// Length of a list marker (`- `, `* `, `+ `, `1. `) with its indent, if the line starts with one.
fn list_mark(line: &str) -> Option<usize> {
    let body = line.trim_start();
    let indent = line.len() - body.len();
    if body.starts_with(['-', '*', '+']) && body[1..].starts_with(' ') {
        return Some(indent + 2);
    }
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && body[digits..].starts_with(". ")).then_some(indent + digits + 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(line: &str) {
        let runs = looks(line);
        assert_eq!(
            runs.iter().map(|(r, _)| r.len()).sum::<usize>(),
            line.len(),
            "{line}"
        );
        assert!(runs.windows(2).all(|w| w[0].0.end == w[1].0.start));
    }

    #[test]
    fn runs_cover_the_line() {
        for line in [
            "",
            "# Título",
            "a **negrita** y *cursiva* y `código`",
            "2 * 3 * 4",
            "- uno",
            "1. dos",
            "> cita",
            "**sin cerrar",
            "ñ `a`",
        ] {
            cover(line);
        }
    }

    #[test]
    fn bold_is_bold_and_its_marks_are_dim() {
        let runs = looks("a **b** c");
        assert!(runs.iter().any(|(r, l)| *r == (4..5) && l.bold));
        assert!(runs.iter().any(|(r, l)| *r == (2..4) && l.dim));
    }
}
