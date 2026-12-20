//! What Qxp adds to Arke, kept apart so upstream merges stay easy.

mod buffer;
pub(crate) mod editor;

gpui::actions!(qxp, [EditFile]);

/// Set by the app: opening a document shows it in Qxp instead of its Windows program. Left unset
/// by upstream's tests, which expect text files to go to the shell.
pub(crate) struct OpenDocuments;

impl gpui::Global for OpenDocuments {}

/// Documents only: nothing Windows runs (bat, ps1, js, py) and not `ts`, which is also a video.
pub(crate) fn opens_in_editor(path: &std::path::Path, cx: &gpui::App) -> bool {
    const TEXT: &[&str] = &[
        "txt", "md", "markdown", "log", "ini", "cfg", "conf", "json", "jsonc", "toml", "yaml",
        "yml", "xml", "csv", "tsv", "rs", "c", "h", "cpp", "hpp", "css", "gd",
    ];
    cx.has_global::<OpenDocuments>()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| TEXT.iter().any(|t| t.eq_ignore_ascii_case(e)))
}

/// F4 on a file opens it in the editor.
pub(crate) fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([gpui::KeyBinding::new("f4", EditFile, Some("Explorer"))]);
}
