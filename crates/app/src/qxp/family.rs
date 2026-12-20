//! What a file is, for the editor: prose to read, code, a program to run, a table, a log… Each
//! has its own look and tools.

use std::path::Path;

use super::has_extension;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Family {
    Markdown,
    Text,
    Code,
    /// Code that Qxp can run.
    Script,
    /// JSON, YAML, TOML, XML.
    Data,
    /// CSV and TSV.
    Table,
    Log,
    Config,
}

impl Family {
    pub(crate) fn of(path: &Path) -> Self {
        const KNOWN: [(Family, &[&str]); 7] = [
            (Family::Markdown, &["md", "markdown", "mdown"]),
            (
                Family::Text,
                &["txt", "text", "nfo", "srt", "vtt", "rst", "org"],
            ),
            (
                Family::Script,
                &["bat", "cmd", "ps1", "py", "pyw", "js", "mjs", "cjs"],
            ),
            (
                Family::Data,
                &[
                    "json", "jsonc", "json5", "geojson", "yaml", "yml", "toml", "xml", "xsl",
                    "xsd", "svg", "plist",
                ],
            ),
            (Family::Table, &["csv", "tsv"]),
            (Family::Log, &["log"]),
            (
                Family::Config,
                &[
                    "ini",
                    "cfg",
                    "conf",
                    "env",
                    "reg",
                    "properties",
                    "editorconfig",
                    "gitignore",
                    "gitconfig",
                    "gitattributes",
                ],
            ),
        ];
        if let Some((family, _)) = KNOWN.iter().find(|(_, list)| has_extension(path, list)) {
            return *family;
        }
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().to_lowercase());
        if is_env(path) || name.starts_with('.') {
            Self::Config
        } else if super::highlight::syntax_for(path, "").is_some() {
            Self::Code
        } else if path.extension().is_none() {
            // `LICENSE`, `README`.
            Self::Text
        } else {
            Self::Code
        }
    }

    /// Read more than looked at: the interface's letter, no line numbers, long lines wrapped.
    pub(crate) const fn prose(self) -> bool {
        matches!(self, Self::Markdown | Self::Text)
    }

    /// Brackets close themselves, blocks fold, levels have guides.
    pub(crate) const fn code(self) -> bool {
        matches!(self, Self::Code | Self::Script | Self::Data | Self::Config)
    }
}

/// `.env`, `.env.local`, `prod.env`: what follows each `=` may be a password.
pub(crate) fn is_env(path: &Path) -> bool {
    path.file_name().is_some_and(|n| {
        let name = n.to_string_lossy().to_lowercase();
        name == ".env" || name.starts_with(".env.")
    }) || has_extension(path, &["env"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_has_its_family() {
        for (name, family) in [
            ("a.md", Family::Markdown),
            ("a.TXT", Family::Text),
            ("LICENSE", Family::Text),
            ("a.rs", Family::Code),
            ("Makefile", Family::Code),
            ("Cargo.lock", Family::Code),
            ("a.bat", Family::Script),
            ("a.json", Family::Data),
            ("a.csv", Family::Table),
            ("a.log", Family::Log),
            (".env.local", Family::Config),
            (".gitignore", Family::Config),
        ] {
            assert_eq!(Family::of(Path::new(name)), family, "{name}");
        }
        assert!(is_env(Path::new(".env")) && !is_env(Path::new("environment.ts")));
    }
}
