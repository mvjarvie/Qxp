//! The files with text typed and not saved, each kept as a draft by the editor (`editor.rs`):
//! marked in their folder and listed at the path bar's end, to be reviewed. Beside each draft its
//! file's path, so the list survives a restart.

use std::collections::BTreeMap;

use gpui::BorrowAppContext as _;
use std::path::{Path, PathBuf};

use super::editor::{data_dir, file_key};
use crate::explorer::spawn_thread;

/// The files with a draft, by [`file_key`].
#[derive(Default)]
pub(crate) struct Drafts(BTreeMap<String, PathBuf>);

impl gpui::Global for Drafts {}

fn dir() -> Option<PathBuf> {
    Some(data_dir()?.join("drafts"))
}

/// Whether `path` has unsaved text.
pub(crate) fn has(path: &Path, cx: &gpui::App) -> bool {
    cx.try_global::<Drafts>()
        .is_some_and(|d| !d.0.is_empty() && d.0.contains_key(&file_key(path)))
}

/// The files with unsaved text, by name.
pub(crate) fn list(cx: &gpui::App) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = cx
        .try_global::<Drafts>()
        .map_or_default(|d| d.0.values().cloned().collect());
    files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    files
}

/// The editor kept (`kept`) or dropped the draft of `path`.
pub(super) fn note(path: &Path, kept: bool, cx: &mut gpui::App) {
    // A file of an archive is edited in a copy of Qxp's own, reached through its archive.
    if data_dir().is_some_and(|d| path.starts_with(d)) {
        return;
    }
    let key = file_key(path);
    let known = cx
        .try_global::<Drafts>()
        .is_some_and(|d| d.0.contains_key(&key));
    if known == kept {
        return;
    }
    if let Some(side) = dir().map(|d| d.join(format!("{key}.path"))) {
        let done = if kept {
            std::fs::write(&side, path.to_string_lossy().as_bytes())
        } else {
            std::fs::remove_file(&side)
        };
        if let Err(err) = done {
            log::warn!("draft list not kept: {err}");
        }
    }
    cx.default_global::<Drafts>();
    cx.update_global::<Drafts, _>(|drafts, _| {
        if kept {
            drafts.0.insert(key, path.to_path_buf());
        } else {
            drafts.0.remove(&key);
        }
    });
}

/// At startup, off the UI thread: the drafts left by an earlier run, but those whose file has the
/// same text by now.
pub(crate) fn load(cx: &mut gpui::App) {
    let (tx, rx) = flume::bounded(1);
    spawn_thread("qxp-drafts", move || {
        let _ = tx.send(dir().map_or_default(|d| read(&d)));
    });
    cx.spawn(async move |cx| {
        if let Ok(found) = rx.recv_async().await {
            cx.update(|cx| {
                if !found.is_empty() {
                    cx.default_global::<Drafts>();
                    cx.update_global::<Drafts, _>(|drafts, _| drafts.0.extend(found));
                }
            });
        }
    })
    .detach();
}

fn read(dir: &Path) -> BTreeMap<String, PathBuf> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let side = entry.path();
        if side.extension().is_none_or(|e| e != "path") {
            continue;
        }
        let draft = side.with_extension("txt");
        let file = std::fs::read_to_string(&side).ok().map(PathBuf::from);
        let text = std::fs::read(&draft).ok();
        match (file, text) {
            (Some(file), Some(text)) if std::fs::read(&file).ok().as_ref() != Some(&text) => {
                if let Some(key) = side.file_stem() {
                    found.insert(key.to_string_lossy().into_owned(), file);
                }
            }
            // Gone, or saved since: nothing to review.
            _ => {
                let _ = std::fs::remove_file(&side);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_draft_is_listed_until_its_file_has_its_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "disk").unwrap();
        std::fs::write(dir.path().join("k.path"), file.to_string_lossy().as_bytes()).unwrap();
        std::fs::write(dir.path().join("k.txt"), "typed").unwrap();
        assert_eq!(super::read(dir.path()).get("k"), Some(&file));
        std::fs::write(&file, "typed").unwrap();
        assert!(super::read(dir.path()).is_empty());
        assert!(!dir.path().join("k.path").exists());
    }
}
