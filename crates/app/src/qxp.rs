//! What Qxp adds to Arke, kept apart so upstream merges stay easy.

pub(crate) mod bar;
mod buffer;
pub(crate) mod colors;
mod display;
pub(crate) mod drafts;
pub(crate) mod editor;
mod family;
mod highlight;
mod markdown;
mod marks;
pub(crate) mod packed;
mod powershell;
pub(crate) mod viewer;

gpui::actions!(qxp, [EditFile]);

/// Set by the app: opening a document shows it in Qxp instead of its Windows program. Left unset
/// by upstream's tests, which expect text files to go to the shell.
pub(crate) struct OpenDocuments;

impl gpui::Global for OpenDocuments {}

/// One of Qxp's settings, or its default before there are settings.
pub(crate) fn setting<T: Default>(
    cx: &gpui::App,
    get: impl FnOnce(&crate::settings::Settings) -> T,
) -> T {
    crate::settings::SettingsStore::try_global(cx)
        .map_or_else(T::default, |store| get(&store.read(cx).settings))
}

/// Text and code files. Not what a double click runs (scripts) or `svg`, which is looked at as
/// a picture: "Edit" in their menu, or F4.
pub(crate) fn opens_in_editor(path: &std::path::Path, cx: &gpui::App) -> bool {
    cx.has_global::<OpenDocuments>() && setting(cx, |s| s.qxp_editor) && is_text_name(path)
        || opens_in_viewer(path, cx)
}

/// Pictures and PDFs, which open in a tab too.
pub(crate) fn opens_in_viewer(path: &std::path::Path, cx: &gpui::App) -> bool {
    cx.has_global::<OpenDocuments>() && setting(cx, |s| s.qxp_viewer) && viewer::shows(path)
}

/// "Edit" in a file's menu: every text file, the ones a double click runs too.
pub(crate) fn offers_edit(path: &std::path::Path, cx: &gpui::App) -> bool {
    cx.has_global::<OpenDocuments>() && setting(cx, |s| s.qxp_editor) && can_edit(path)
}

pub(crate) fn can_edit(path: &std::path::Path) -> bool {
    is_text_name(path) || has_extension(path, RUNS) || viewer::shows(path)
}

pub(crate) fn has_extension(path: &std::path::Path, list: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| list.iter().any(|known| ext.eq_ignore_ascii_case(known)))
}

const RUNS: &[&str] = &[
    "bat", "cmd", "reg", "vbs", "wsf", "svg", "py", "pyw", "js", "ps1",
];

/// By the name alone: reading the file would stall on a slow drive. One that turns out to be
/// binary is refused by the editor.
fn is_text_name(path: &std::path::Path) -> bool {
    const PLAIN: &[&str] = &[
        "txt",
        "log",
        "cfg",
        "conf",
        "jsonc",
        "csv",
        "tsv",
        "gd",
        "env",
        "lock",
        "properties",
        "srt",
        "vtt",
        "nfo",
        "psm1",
        "psd1",
        "sln",
        "csproj",
        "gradle",
        "vue",
        "svelte",
        "astro",
        "tscn",
        "tres",
    ];
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase);
    match ext {
        // `Makefile`, `LICENSE`, `.gitignore`.
        None => true,
        Some(ext) if RUNS.contains(&ext.as_str()) || ext == "com" => false,
        Some(ext) => {
            name.starts_with('.')
                || PLAIN.contains(&ext.as_str())
                || highlight::syntax_for(path, "").is_some()
        }
    }
}

/// F4 on a file opens it in the editor, which takes its own keys over the window's.
pub(crate) fn bind_keys(cx: &mut gpui::App) {
    use editor::{
        AddNext, CaretDown, CaretUp, Comment, CopyDown, CopyUp, DeleteLine, Find, FindNext,
        FindPrevious, GoToLine, Indent, MoveDown, MoveUp, Outdent, Replace, Run, ToggleFold,
        ToggleView,
    };
    use gpui::KeyBinding;
    const EDITOR: Option<&str> = Some("QxpEditor");
    cx.bind_keys([
        KeyBinding::new("f4", EditFile, Some("Explorer")),
        KeyBinding::new("ctrl-f", Find, EDITOR),
        KeyBinding::new("ctrl-f", Find, Some("QxpViewer")),
        KeyBinding::new("f3", FindNext, Some("QxpViewer")),
        KeyBinding::new("shift-f3", FindPrevious, Some("QxpViewer")),
        KeyBinding::new("f3", FindNext, EDITOR),
        KeyBinding::new("shift-f3", FindPrevious, EDITOR),
        KeyBinding::new("ctrl-/", Comment, EDITOR),
        // The same key on a Spanish keyboard.
        KeyBinding::new("ctrl-shift-7", Comment, EDITOR),
        KeyBinding::new("tab", Indent, EDITOR),
        KeyBinding::new("shift-tab", Outdent, EDITOR),
        KeyBinding::new("ctrl-h", Replace, EDITOR),
        KeyBinding::new("ctrl-g", GoToLine, EDITOR),
        KeyBinding::new("ctrl-d", AddNext, EDITOR),
        KeyBinding::new("alt-up", MoveUp, EDITOR),
        KeyBinding::new("alt-down", MoveDown, EDITOR),
        KeyBinding::new("shift-alt-up", CopyUp, EDITOR),
        KeyBinding::new("shift-alt-down", CopyDown, EDITOR),
        KeyBinding::new("ctrl-alt-up", CaretUp, EDITOR),
        KeyBinding::new("ctrl-alt-down", CaretDown, EDITOR),
        KeyBinding::new("ctrl-shift-k", DeleteLine, EDITOR),
        KeyBinding::new("ctrl-m", ToggleFold, EDITOR),
        KeyBinding::new("ctrl-e", ToggleView, EDITOR),
        KeyBinding::new("f5", Run, EDITOR),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_code_open_here_but_not_what_runs() {
        for name in [
            "a.txt",
            "a.md",
            "a.ts",
            "a.html",
            ".gitignore",
            ".env",
            "LICENSE",
            "Makefile",
            "Cargo.lock",
        ] {
            assert!(is_text_name(std::path::Path::new(name)), "{name}");
        }
        for name in [
            "a.bat", "a.cmd", "a.reg", "a.py", "a.js", "a.PS1", "a.exe", "a.png", "a.svg", "a.pdf",
            "a.docx",
        ] {
            assert!(!is_text_name(std::path::Path::new(name)), "{name}");
        }
        for name in [
            "a.py", "a.js", "a.ps1", "a.bat", "a.svg", "a.txt", ".env", "a.png", "a.pdf",
        ] {
            assert!(can_edit(std::path::Path::new(name)), "{name}");
        }
        for name in ["a.exe", "a.com", "a.mp4", "a.docx"] {
            assert!(!can_edit(std::path::Path::new(name)), "{name}");
        }
    }
}
