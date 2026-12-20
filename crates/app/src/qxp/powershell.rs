//! Colors for PowerShell, which the syntax library leaves out.

use std::ops::Range;

use super::highlight::Kind;

/// What goes on from one line into the next.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Inside {
    #[default]
    Nothing,
    /// `<# ... #>`
    Comment,
    /// `@' ... '@` or `@" ... "@`, ended by this quote.
    Text(char),
}

const KEYWORDS: &[&str] = &[
    "begin",
    "break",
    "catch",
    "class",
    "continue",
    "data",
    "do",
    "dynamicparam",
    "else",
    "elseif",
    "end",
    "enum",
    "exit",
    "filter",
    "finally",
    "for",
    "foreach",
    "function",
    "hidden",
    "if",
    "in",
    "param",
    "process",
    "return",
    "static",
    "switch",
    "throw",
    "trap",
    "try",
    "until",
    "using",
    "while",
];

/// Where the word that starts at `from` ends.
fn word(line: &str, from: usize, more: &[char]) -> usize {
    line[from..]
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || more.contains(&c)))
        .map_or(line.len(), |i| from + i)
}

/// The end of a text in quotes opened at `from`; a quote written twice or after a backtick is
/// part of it.
fn quoted(line: &str, from: usize, quote: char) -> usize {
    let mut chars = line[from + 1..].char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '`' && quote == '"' {
            chars.next();
        } else if c == quote && chars.next_if(|&(_, next)| next == quote).is_none() {
            return from + 1 + i + 1;
        }
    }
    line.len()
}

pub(crate) fn spans(line: &str, inside: &mut Inside) -> Vec<(Range<usize>, Kind)> {
    let mut out = Vec::new();
    let mut at = 0;
    match *inside {
        Inside::Comment => {
            let Some(end) = line.find("#>") else {
                return vec![(0..line.len(), Kind::Comment)];
            };
            at = end + 2;
            out.push((0..at, Kind::Comment));
        }
        Inside::Text(quote) => {
            // Its end is the line's first thing.
            let ends = line.starts_with(quote) && line[1..].starts_with('@');
            at = if ends { 2 } else { line.len() };
            out.push((0..at, Kind::Str));
            if !ends {
                return out;
            }
        }
        Inside::Nothing => {}
    }
    *inside = Inside::Nothing;
    while let Some(c) = line[at..].chars().next() {
        let rest = &line[at..];
        let before = line[..at].chars().next_back();
        let free = before.is_none_or(|b| b.is_whitespace() || "(,;|{=[!".contains(b));
        let (end, kind) = if rest.starts_with("<#") {
            let end = rest.find("#>").map(|i| at + i + 2);
            if end.is_none() {
                *inside = Inside::Comment;
            }
            (end.unwrap_or(line.len()), Some(Kind::Comment))
        } else if c == '#' && free {
            (line.len(), Some(Kind::Comment))
        } else if matches!(rest.trim_end(), "@'" | "@\"") {
            *inside = Inside::Text(if rest.starts_with("@'") { '\'' } else { '"' });
            (line.len(), Some(Kind::Str))
        } else if matches!(c, '"' | '\'') {
            (quoted(line, at, c), Some(Kind::Str))
        } else if c == '$' {
            let end = if rest.starts_with("${") {
                rest.find('}').map_or(line.len(), |i| at + i + 1)
            } else {
                word(line, at + 1, &[':'])
            };
            (end, Some(Kind::Type))
        } else if c == '-' && free && rest[1..].starts_with(char::is_alphabetic) {
            (word(line, at + 1, &[]), Some(Kind::Attribute))
        } else if c == '[' && rest[1..].starts_with(char::is_alphabetic) {
            // `[int]`, `[List[string]]`
            let name = word(line, at + 1, &['.', '[']);
            let end = line[name..]
                .find(|c| c != ']')
                .map_or(line.len(), |i| name + i);
            (end, (end > name).then_some(Kind::Type))
        } else if c.is_ascii_digit() {
            (word(line, at, &['.']), Some(Kind::Number))
        } else if c.is_alphabetic() || c == '_' {
            let end = word(line, at, &['-']);
            let name = &line[at..end];
            let kind = if KEYWORDS.iter().any(|k| name.eq_ignore_ascii_case(k)) {
                Some(Kind::Keyword)
            } else {
                // `Get-Date`
                name.contains('-').then_some(Kind::Function)
            };
            (end, kind)
        } else {
            (at + c.len_utf8(), None)
        };
        if let Some(kind) = kind {
            out.push((at..end, kind));
        }
        at = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_what_goes_on_over_lines_too() {
        let mut inside = Inside::default();
        let mut see = |line: &str| -> Vec<(String, Kind)> {
            spans(line, &mut inside)
                .into_iter()
                .map(|(r, k)| (line[r].to_owned(), k))
                .collect()
        };
        let is = |text: &str, kind| (text.to_owned(), kind);
        assert_eq!(
            see("if ($a -eq 'b''c') { Get-Item -Path \"x`\"y\" } # ñ"),
            [
                is("if", Kind::Keyword),
                is("$a", Kind::Type),
                is("-eq", Kind::Attribute),
                is("'b''c'", Kind::Str),
                is("Get-Item", Kind::Function),
                is("-Path", Kind::Attribute),
                is("\"x`\"y\"", Kind::Str),
                is("# ñ", Kind::Comment),
            ]
        );
        assert_eq!(see("$t = @'"), [is("$t", Kind::Type), is("@'", Kind::Str)]);
        assert_eq!(see("if"), [is("if", Kind::Str)]);
        assert_eq!(see("'@ 5"), [is("'@", Kind::Str), is("5", Kind::Number)]);
        assert_eq!(see("<# a"), [is("<# a", Kind::Comment)]);
        assert_eq!(
            see("b #> [int]1"),
            [
                is("b #>", Kind::Comment),
                is("[int]", Kind::Type),
                is("1", Kind::Number)
            ]
        );
    }
}
