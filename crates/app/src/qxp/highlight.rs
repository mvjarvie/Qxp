//! Syntax colors: syntect tells what each piece of a line is, the colors come from the accent.

use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use gpui::Hsla;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

use super::has_extension;
use super::powershell::{self, Inside};
use crate::theme;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_no_newlines);

// shortcut: a longer line is left plain; minified files would stall the frame.
const MAX_LINE: usize = 4_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Keyword,
    Str,
    Number,
    Comment,
    Type,
    Function,
    Attribute,
}

impl Kind {
    /// The accent for keywords; the others turn round the color wheel from it.
    pub(crate) fn color(self) -> Hsla {
        if self == Self::Comment {
            return theme::text_muted().into();
        }
        let accent: Hsla = theme::signal().into();
        let turn = match self {
            Self::Keyword | Self::Comment => return accent,
            Self::Str => 0.30,
            Self::Number => 0.12,
            Self::Type => 0.50,
            Self::Function => 0.62,
            Self::Attribute => 0.88,
        };
        Hsla {
            h: (accent.h + turn).fract(),
            s: accent.s.clamp(0.45, 0.75),
            l: if theme::is_dark() { 0.72 } else { 0.34 },
            a: 1.,
        }
    }
}

/// The syntax of a file, by its whole name (`Makefile`, `.gitignore`), its extension or its
/// first line (`#!/bin/sh`). `None` for plain text.
pub(crate) fn syntax_for(path: &Path, first_line: &str) -> Option<&'static SyntaxReference> {
    let name = path.file_name()?.to_str()?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let set: &'static SyntaxSet = &SYNTAXES;
    set.find_syntax_by_extension(name)
        .or_else(|| set.find_syntax_by_extension(&ext.to_lowercase()))
        .or_else(|| set.find_syntax_by_first_line(first_line))
        .filter(|s| s.name != "Plain Text")
}

/// The line comment of a syntax, for Ctrl+/.
fn line_comment(syntax: &str) -> Option<&'static str> {
    Some(match syntax {
        "Rust" | "C" | "C++" | "C#" | "Java" | "JavaScript" | "TypeScript" | "TypeScriptReact"
        | "Go" | "Swift" | "Kotlin" | "Dart" | "PHP" | "Scala" | "Objective-C" | "Groovy"
        | "Zig" | "SCSS" | "Sass" | "JSON" | "Protocol Buffer" => "//",
        "Python"
        | "Ruby"
        | "Perl"
        | "YAML"
        | "TOML"
        | "Makefile"
        | "Dockerfile"
        | "Git Ignore"
        | "Git Config"
        | "Git Attributes"
        | "Bourne Again Shell (bash)"
        | "Shell-Unix-Generic"
        | "PowerShell"
        | "R"
        | "Nix"
        | "CMake"
        | "Elixir"
        | "GDScript (Godot Engine)"
        | "DotENV" => "#",
        "SQL" | "Lua" | "Haskell" | "Ada" => "--",
        "INI" => ";",
        "Batch File" => "REM",
        _ => return None,
    })
}

type Spans = Vec<(Range<usize>, Kind)>;

/// What tells the pieces of a line apart.
#[derive(Clone)]
enum Engine {
    Syntect(&'static SyntaxReference),
    PowerShell,
}

/// How a line ended, for the next one.
#[derive(Clone)]
enum End {
    Syntect(ParseState, ScopeStack),
    PowerShell(Inside),
}

/// Parses lines in order, keeping where each one ended so an edit only redoes what follows it.
pub(crate) struct Highlighter {
    engine: Engine,
    lines: Vec<(End, Spans)>,
    kinds: Vec<(Scope, Kind)>,
}

impl Highlighter {
    /// For a file, by its name or first line. `None` for plain text.
    pub(crate) fn of(path: &Path, first_line: &str) -> Option<Self> {
        if has_extension(path, &["ps1", "psm1", "psd1"]) {
            return Some(Self::new(Engine::PowerShell));
        }
        syntax_for(path, first_line).map(|s| Self::new(Engine::Syntect(s)))
    }

    /// The line comment, for Ctrl+/.
    pub(crate) fn comment(&self) -> Option<&'static str> {
        match self.engine {
            Engine::Syntect(syntax) => line_comment(&syntax.name),
            Engine::PowerShell => Some("#"),
        }
    }

    fn new(engine: Engine) -> Self {
        // The first that a scope starts with wins.
        let kinds = [
            ("comment", Kind::Comment),
            ("string", Kind::Str),
            ("constant.numeric", Kind::Number),
            ("constant", Kind::Number),
            ("entity.name.function", Kind::Function),
            ("support.function", Kind::Function),
            ("variable.function", Kind::Function),
            ("entity.name.tag", Kind::Keyword),
            ("entity.other.attribute-name", Kind::Attribute),
            ("entity.name", Kind::Type),
            ("support.type", Kind::Type),
            ("support.class", Kind::Type),
            ("storage", Kind::Keyword),
            ("keyword.operator", Kind::Attribute),
            ("keyword", Kind::Keyword),
            ("markup.heading", Kind::Keyword),
            ("markup.bold", Kind::Type),
            ("markup.italic", Kind::Type),
            ("markup.raw", Kind::Str),
            ("markup.underline.link", Kind::Function),
        ]
        .into_iter()
        .filter_map(|(scope, kind)| Some((Scope::new(scope).ok()?, kind)))
        .collect();
        Self {
            engine,
            lines: Vec::new(),
            kinds,
        }
    }

    /// Forgets line `from` and those after it.
    pub(crate) fn invalidate(&mut self, from: usize) {
        self.lines.truncate(from);
    }

    fn kind_of(&self, stack: &ScopeStack) -> Option<Kind> {
        stack.as_slice().iter().rev().find_map(|scope| {
            self.kinds
                .iter()
                .find(|(prefix, _)| prefix.is_prefix_of(*scope))
                .map(|(_, kind)| *kind)
        })
    }

    /// The colored pieces of line `row`, as byte ranges within it.
    pub(crate) fn spans(
        &mut self,
        text: &str,
        lines: &[Range<usize>],
        row: usize,
    ) -> &[(Range<usize>, Kind)] {
        while self.lines.len() <= row.min(lines.len().saturating_sub(1)) {
            let line = &text[lines[self.lines.len()].clone()];
            let last = self.lines.last().map(|(end, _)| end.clone());
            let syntax = match self.engine {
                Engine::PowerShell => {
                    let mut inside = match last {
                        Some(End::PowerShell(inside)) => inside,
                        _ => Inside::default(),
                    };
                    let spans = powershell::spans(line, &mut inside);
                    self.lines.push((End::PowerShell(inside), spans));
                    continue;
                }
                Engine::Syntect(syntax) => syntax,
            };
            let (mut state, mut stack) = match last {
                Some(End::Syntect(state, stack)) => (state, stack),
                _ => (ParseState::new(syntax), ScopeStack::new()),
            };
            let mut spans = Spans::new();
            if line.len() <= MAX_LINE
                && let Ok(ops) = state.parse_line(line, &SYNTAXES)
            {
                let mut at = 0;
                for (to, op) in ops
                    .into_iter()
                    .chain([(line.len(), syntect::parsing::ScopeStackOp::Noop)])
                {
                    if to > at
                        && let Some(kind) = self.kind_of(&stack)
                    {
                        spans.push((at..to, kind));
                    }
                    at = to;
                    if stack.apply(&op).is_err() {
                        break;
                    }
                }
            }
            self.lines.push((End::Syntect(state, stack), spans));
        }
        self.lines.get(row).map_or(&[], |(_, spans)| spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_files_by_name_and_colors_them() {
        for name in [
            "a.rs",
            ".gitignore",
            "Makefile",
            "a.ts",
            "Cargo.toml",
            "Dockerfile",
        ] {
            assert!(syntax_for(Path::new(name), "").is_some(), "{name}");
        }
        assert!(syntax_for(Path::new("a.txt"), "hola").is_none());

        let text = "/* uno\n dos */ let x = \"a\";";
        let lines = [0..6, 7..text.len()];
        let mut h = Highlighter::of(Path::new("a.rs"), "").expect("Rust");
        let second = h.spans(text, &lines, 1).to_vec();
        assert_eq!(
            second[0].1,
            Kind::Comment,
            "the comment goes on: {second:?}"
        );
        assert!(second.iter().any(|(_, k)| *k == Kind::Str), "{second:?}");
        assert!(
            second.iter().any(|(_, k)| *k == Kind::Keyword),
            "{second:?}"
        );
    }
}
