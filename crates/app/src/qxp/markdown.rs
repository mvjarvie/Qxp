//! Markdown seen as it reads: big headings, bold that is bold, boxes to tick, tables in columns.
//! The marks that say so are hidden except on the line the caret is on, where they are dimmed.

use std::ops::Range;
use std::rc::Rc;

use super::display::{Act, Block, Ink, Line, Look, web_addresses};
use super::highlight::Kind;

/// What a line is part of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Plain,
    /// The ``` around a block of code, or the --- around a file's first block.
    Fence,
    Code,
    /// A table's line and the width of its columns, in characters.
    Table(Row, Rc<[usize]>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Head,
    Rule,
    Body,
}

pub(crate) struct Heading {
    pub(crate) line: usize,
    pub(crate) level: usize,
    pub(crate) text: String,
}

/// What each line of the document is part of.
pub(crate) fn parts(text: &str, lines: &[Range<usize>]) -> Vec<Part> {
    let mut out = Vec::with_capacity(lines.len());
    let get = |i: usize| lines.get(i).map(|r| &text[r.clone()]);
    let mut at = 0;
    if get(0).is_some_and(|l| l.trim_end() == "---")
        && let Some(end) =
            (1..lines.len().min(100)).find(|&i| text[lines[i].clone()].trim_end() == "---")
    {
        out.push(Part::Fence);
        out.extend((1..end).map(|_| Part::Code));
        out.push(Part::Fence);
        at = end + 1;
    }
    while let Some(line) = get(at) {
        let body = line.trim_start();
        if let Some(mark) = ["```", "~~~"].into_iter().find(|m| body.starts_with(m)) {
            let end = (at + 1..lines.len())
                .find(|&i| text[lines[i].clone()].trim_start().starts_with(mark))
                .unwrap_or(lines.len());
            out.push(Part::Fence);
            out.extend((at + 1..end).map(|_| Part::Code));
            if end < lines.len() {
                out.push(Part::Fence);
            }
            at = end + 1;
        } else if line.contains('|') && get(at + 1).is_some_and(is_delimiter) {
            let end = (at + 2..lines.len())
                .find(|&i| !text[lines[i].clone()].contains('|'))
                .unwrap_or(lines.len());
            let mut widths: Vec<usize> = Vec::new();
            for row in (at..end).filter(|&row| row != at + 1) {
                let source = &text[lines[row].clone()];
                for (column, cell) in cells(source).into_iter().enumerate() {
                    let wide = columns(&cell_line(source, &cell, false).text);
                    if column == widths.len() {
                        widths.push(0);
                    }
                    widths[column] = widths[column].max(wide);
                }
            }
            let widths: Rc<[usize]> = widths.into();
            out.push(Part::Table(Row::Head, Rc::clone(&widths)));
            out.push(Part::Table(Row::Rule, Rc::clone(&widths)));
            out.extend((at + 2..end).map(|_| Part::Table(Row::Body, Rc::clone(&widths))));
            at = end;
        } else {
            out.push(Part::Plain);
            at += 1;
        }
    }
    out
}

pub(crate) fn headings(text: &str, lines: &[Range<usize>], parts: &[Part]) -> Vec<Heading> {
    lines
        .iter()
        .zip(parts)
        .enumerate()
        .filter(|(_, (_, part))| **part == Part::Plain)
        .filter_map(|(line, (range, _))| {
            let source = &text[range.clone()];
            let level = heading(source)?;
            Some(Heading {
                line,
                level,
                text: inline_line(source, level + 1..source.len()).text,
            })
        })
        .collect()
}

fn inline_line(source: &str, range: Range<usize>) -> Line {
    let mut line = Line::default();
    inline(&mut line, source, range, Look::default(), false);
    line
}

fn heading(line: &str) -> Option<usize> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    ((1..=6).contains(&hashes) && line[hashes..].starts_with(' ')).then_some(hashes)
}

fn is_delimiter(line: &str) -> bool {
    line.contains('-')
        && line.contains('|')
        && line
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t' | '\r'))
}

/// Each cell of a table's line, without the space around its text.
fn cells(line: &str) -> Vec<Range<usize>> {
    let mut bars: Vec<usize> = Vec::new();
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if c == '|' && !escaped {
            bars.push(i);
        }
        escaped = c == '\\' && !escaped;
    }
    let mut edges = vec![];
    if bars.first().is_none_or(|&b| !line[..b].trim().is_empty()) {
        edges.push(0..bars.first().copied().unwrap_or(line.len()));
    }
    for (i, &bar) in bars.iter().enumerate() {
        let end = bars.get(i + 1).copied().unwrap_or(line.len());
        if i + 1 < bars.len() || !line[bar + 1..].trim().is_empty() {
            edges.push(bar + 1..end);
        }
    }
    edges
        .into_iter()
        .map(|r| {
            let text = &line[r.clone()];
            let start = r.start + text.len() - text.trim_start().len();
            start..start + text.trim().len()
        })
        .collect()
}

fn cell_line(source: &str, cell: &Range<usize>, head: bool) -> Line {
    let mut line = Line::default();
    let look = Look {
        bold: head,
        mono: true,
        ..Look::default()
    };
    inline(&mut line, source, cell.clone(), look, false);
    line
}

/// How many fixed width columns the text takes: letters of Chinese, Japanese and Korean take two.
pub(crate) fn columns(text: &str) -> usize {
    text.chars()
        .map(|c| {
            let wide = matches!(u32::from(c),
                0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
                | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF);
            1 + usize::from(wide)
        })
        .sum()
}

/// The line as it is drawn. `reveal`: with its marks, as the caret is on it.
#[expect(
    clippy::too_many_lines,
    reason = "one short piece for each kind of line"
)]
pub(crate) fn line(source: &str, part: &Part, reveal: bool) -> Line {
    let mono = Look {
        mono: true,
        ..Look::default()
    };
    let mut out = Line::default();
    match part {
        Part::Code => {
            out.block = Block::Code;
            out.push(source, 0..source.len(), mono);
            return out;
        }
        Part::Fence => {
            out.block = Block::Code;
            let dim = Look {
                ink: Ink::Dim,
                ..mono
            };
            let marks = source.len() - source.trim_start_matches([' ', '`', '~', '-']).len();
            if reveal {
                out.push(source, 0..source.len(), dim);
            } else {
                out.put(0..marks, "", dim, Act::None);
                out.push(source, marks..source.len(), dim);
            }
            return out;
        }
        Part::Table(row, widths) => {
            table_row(&mut out, source, *row, widths, reveal);
            return out;
        }
        Part::Plain => {}
    }
    let dim = Look {
        ink: Ink::Dim,
        ..Look::default()
    };
    // A mark at the line's start: hidden, dimmed or shown as what it stands for.
    let mark = |out: &mut Line, range: Range<usize>, shown: &str, look: Look, act: Act| {
        if reveal {
            out.push(source, range, dim);
        } else {
            out.put(range, shown, look, act);
        }
    };
    if let Some(level) = heading(source) {
        out.scale = [1.7, 1.45, 1.25, 1.12, 1.05, 1.][level - 1];
        mark(&mut out, 0..level + 1, "", dim, Act::None);
        let look = Look {
            bold: true,
            ..Look::default()
        };
        inline(&mut out, source, level + 1..source.len(), look, reveal);
        return out;
    }
    let body = source.trim();
    if body.len() >= 3
        && ['-', '*', '_']
            .iter()
            .any(|&c| body.chars().all(|b| b == c || b == ' ') && body.matches(c).count() >= 3)
    {
        if !reveal {
            out.block = Block::Rule;
        }
        mark(&mut out, 0..source.len(), "", dim, Act::None);
        return out;
    }
    let indent = source.len() - source.trim_start().len();
    let rest = &source[indent..];
    if rest.starts_with("> ") || rest == ">" {
        out.block = Block::Quote;
        let end = indent + rest.len().min(2);
        mark(&mut out, 0..end, "   ", dim, Act::None);
        out.hang = out.text.len();
        let look = Look {
            ink: Ink::Muted,
            ..Look::default()
        };
        inline(&mut out, source, end..source.len(), look, reveal);
        return out;
    }
    let mut from = 0;
    let mut look = Look::default();
    if let Some(item) = list_mark(rest) {
        // A space of prose is narrow: wider, so the levels are told apart.
        out.put(0..indent, &" ".repeat(indent * 3), look, Act::None);
        from = indent + item;
        let bullet = !rest.starts_with(|c: char| c.is_ascii_digit());
        let after = &source[from..];
        let ticked = after.starts_with("[x] ") || after.starts_with("[X] ");
        if bullet && (ticked || after.starts_with("[ ] ")) {
            // The room its box is painted in (`editor/paint.rs`), the accent saying it is ticked.
            let tick = Look {
                ink: if ticked { Ink::Accent } else { Ink::Muted },
                ..Look::default()
            };
            mark(&mut out, indent..from + 4, "      ", tick, Act::Check);
            from += 4;
            if ticked {
                look = Look {
                    strike: true,
                    ink: Ink::Muted,
                    ..look
                };
            }
        } else if bullet {
            let accent = Look {
                ink: Ink::Accent,
                ..Look::default()
            };
            mark(&mut out, indent..from, "\u{2022}  ", accent, Act::None);
        } else {
            out.push(source, indent..from, dim);
        }
        out.hang = out.text.len();
    }
    inline(&mut out, source, from..source.len(), look, reveal);
    out
}

fn table_row(out: &mut Line, source: &str, row: Row, widths: &[usize], reveal: bool) {
    let look = Look {
        bold: row == Row::Head,
        mono: true,
        ..Look::default()
    };
    let dim = Look {
        ink: Ink::Dim,
        mono: true,
        ..Look::default()
    };
    out.block = if row == Row::Head {
        Block::Head
    } else {
        Block::Table
    };
    if reveal {
        out.push(
            source,
            0..source.len(),
            if row == Row::Rule { dim } else { look },
        );
        return;
    }
    if row == Row::Rule {
        out.block = Block::Rule;
        out.put(0..source.len(), "", dim, Act::None);
        return;
    }
    let mut at = 0;
    for (column, cell) in cells(source).into_iter().enumerate() {
        out.put(
            at..cell.start,
            if column == 0 { " " } else { " \u{2502} " },
            dim,
            Act::None,
        );
        let before = out.text.len();
        inline(out, source, cell.clone(), look, false);
        let wide = columns(&out.text[before..]);
        let width = widths.get(column).copied().unwrap_or(wide);
        out.put(
            cell.end..cell.end,
            &" ".repeat(width.saturating_sub(wide)),
            look,
            Act::None,
        );
        at = cell.end;
    }
    out.put(at..source.len(), "", dim, Act::None);
}

/// `range` of the line with its bold, italic, code and links, one inside another.
fn inline(out: &mut Line, source: &str, range: Range<usize>, look: Look, reveal: bool) {
    let dim = Look {
        ink: Ink::Dim,
        ..look
    };
    let mark = |out: &mut Line, range: Range<usize>| {
        if reveal {
            out.push(source, range, dim);
        } else {
            out.put(range, "", dim, Act::None);
        }
    };
    let mut plain = range.start;
    let mut at = range.start;
    while at < range.end {
        let rest = &source[at..range.end];
        if rest.starts_with('\\') && rest[1..].starts_with(|c: char| c.is_ascii_punctuation()) {
            out.push(source, plain..at, look);
            mark(out, at..at + 1);
            plain = at + 1;
            at += 2;
            continue;
        }
        if let Some(link) = link(rest) {
            out.push(source, plain..at, look);
            let inner = Look {
                underline: true,
                ink: Ink::Accent,
                ..look
            };
            mark(out, at..at + link.text.start);
            inline(
                out,
                source,
                at + link.text.start..at + link.text.end,
                inner,
                reveal,
            );
            mark(out, at + link.text.end..at + link.len);
            at += link.len;
            plain = at;
            continue;
        }
        let before = source[..at].chars().next_back();
        if let Some((len, end, inner)) = styled(rest, before, look) {
            out.push(source, plain..at, look);
            mark(out, at..at + len);
            if inner.mono && !look.mono || inner.wash && !look.wash && rest.starts_with('`') {
                out.push(source, at + len..at + end, inner);
            } else {
                inline(out, source, at + len..at + end, inner, reveal);
            }
            mark(out, at + end..at + end + len);
            at += end + len;
            plain = at;
            continue;
        }
        at += rest.chars().next().map_or(1, char::len_utf8);
    }
    out.push(source, plain.min(range.end)..range.end, look);
}

/// The pair of marks `rest` starts with: their length, where the closing one is, and the look
/// of what is between.
fn styled(rest: &str, before: Option<char>, look: Look) -> Option<(usize, usize, Look)> {
    let marks: [(&str, Look); 8] = [
        (
            "`",
            Look {
                mono: true,
                wash: true,
                ink: Ink::Code(Kind::Str),
                ..look
            },
        ),
        (
            "***",
            Look {
                bold: true,
                italic: true,
                ..look
            },
        ),
        ("**", Look { bold: true, ..look }),
        ("__", Look { bold: true, ..look }),
        (
            "~~",
            Look {
                strike: true,
                ..look
            },
        ),
        ("==", Look { wash: true, ..look }),
        (
            "*",
            Look {
                italic: true,
                ..look
            },
        ),
        (
            "_",
            Look {
                italic: true,
                ..look
            },
        ),
    ];
    let (mark, inner) = marks.into_iter().find(|(m, _)| rest.starts_with(m))?;
    let len = mark.len();
    // `snake_case` has no italics.
    if mark.starts_with('_') && before.is_some_and(char::is_alphanumeric) {
        return None;
    }
    // Not one opening on a space (`2 * 3 * 4`).
    if rest[len..].starts_with(' ') && mark != "`" {
        return None;
    }
    let mut from = len;
    loop {
        let end = from + rest[from..].find(mark)?;
        // `**` inside `*...*` is not its end, nor is an empty pair one.
        let doubled = len == 1 && mark != "`" && rest[end + 1..].starts_with(mark);
        if end > len && !doubled && (mark == "`" || !rest[..end].ends_with(' ')) {
            return Some((len, end, inner));
        }
        from = end + if doubled { 2 } else { len };
    }
}

struct Link {
    /// Bytes of the whole of it.
    len: usize,
    text: Range<usize>,
    url: Range<usize>,
}

/// `[text](url)`, `![text](url)`, `[[note]]` or a web address, at the start of `rest`.
fn link(rest: &str) -> Option<Link> {
    if rest.starts_with("http") {
        let range = web_addresses(rest).into_iter().next()?;
        return (range.start == 0).then(|| Link {
            len: range.end,
            text: range.clone(),
            url: range,
        });
    }
    if let Some(inner) = rest.strip_prefix("[[") {
        let end = 2 + inner.find("]]").filter(|&e| e > 0)?;
        return Some(Link {
            len: end + 2,
            text: 2..end,
            url: 2..end,
        });
    }
    let open = if rest.starts_with("![") { 2 } else { 1 };
    if !rest.starts_with('[') && open == 1 {
        return None;
    }
    let close = open + rest[open..].find("](").filter(|&e| e > 0)?;
    if rest[open..close].contains('\n') {
        return None;
    }
    let mut depth = 0;
    let url = close + 2;
    let end = url
        + rest[url..].char_indices().find_map(|(i, c)| {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => return Some(i),
                ')' => depth -= 1,
                _ => {}
            }
            None
        })?;
    Some(Link {
        len: end + 1,
        text: open..close,
        url: url..end,
    })
}

/// The address of the link at byte `at` of the line.
pub(crate) fn link_at(source: &str, at: usize) -> Option<&str> {
    let mut from = 0;
    while from < source.len() {
        if let Some(link) = link(&source[from..]) {
            if (from..from + link.len).contains(&at) {
                let url = &source[from + link.url.start..from + link.url.end];
                // `(url "title")`.
                return url.split(" \"").next();
            }
            from += link.len;
        } else {
            from += source[from..].chars().next().map_or(1, char::len_utf8);
        }
    }
    None
}

/// Length of a list marker (`- `, `* `, `+ `, `1. `), if the text starts with one.
fn list_mark(body: &str) -> Option<usize> {
    if body.starts_with(['-', '*', '+']) && body[1..].starts_with(' ') {
        return Some(2);
    }
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && body[digits..].starts_with(". ")).then_some(digits + 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<Range<usize>> {
        super::super::buffer::Buffer::new(text.to_owned()).lines()
    }

    fn shown(source: &str) -> String {
        line(source, &Part::Plain, false).text
    }

    #[test]
    fn marks_hide_and_every_byte_has_its_place() {
        for (source, drawn) in [
            ("", ""),
            ("# Título", "Título"),
            (
                "a **negrita** y *cursiva* y `có*di*go`",
                "a negrita y cursiva y có*di*go",
            ),
            ("**una *dentro* de otra**", "una dentro de otra"),
            ("2 * 3 * 4", "2 * 3 * 4"),
            ("snake_case_name", "snake_case_name"),
            ("- uno", "\u{2022}  uno"),
            ("- [x] hecho", "      hecho"),
            ("1. dos", "1. dos"),
            ("> cita", "   cita"),
            ("**sin cerrar", "**sin cerrar"),
            ("ver [esto](http://a.b/(c)) ya", "ver esto ya"),
            ("ñ \\*no\\*", "ñ *no*"),
            ("---", ""),
            ("[[nota]]", "nota"),
        ] {
            assert_eq!(shown(source), drawn, "{source}");
            for reveal in [false, true] {
                let line = line(source, &Part::Plain, reveal);
                let mut at = 0;
                for seg in &line.segs {
                    assert_eq!(seg.src.start, at, "{source}");
                    at = seg.src.end;
                }
                assert_eq!(at, source.len(), "{source}");
                if reveal {
                    assert_eq!(line.text, source);
                }
            }
        }
    }

    #[test]
    fn blocks_tables_and_links() {
        let text = "a\n```rs\nx | y\n```\n| a | bb |\n|---|---|\n| **ccc** | d |\nfin\n## Uno `b`";
        let lines = lines(text);
        let parts = parts(text, &lines);
        assert_eq!(parts.len(), lines.len());
        assert_eq!(parts[2], Part::Code);
        assert_eq!(parts[3], Part::Fence);
        assert_eq!(parts[4], Part::Table(Row::Head, [3, 2].into()));
        assert_eq!(parts[7], Part::Plain);
        let row = |i: usize| line(&text[lines[i].clone()], &parts[i], false).text;
        assert_eq!(row(4), " a   \u{2502} bb");
        assert_eq!(row(6), " ccc \u{2502} d ");
        let found = headings(text, &lines, &parts);
        assert_eq!((found[0].line, found[0].text.as_str()), (8, "Uno b"));
        assert_eq!(link_at("ver [esto](x.md) ya", 6), Some("x.md"));
        assert_eq!(link_at("ver [esto](x.md) ya", 1), None);
    }
}
