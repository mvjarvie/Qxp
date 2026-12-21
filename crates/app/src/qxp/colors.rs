//! Color tags, as in Finder: an item gets one of seven colors from its menu, a folder is drawn in
//! it and a file has a dot of it, and the search panel filters by it. Kept by path in
//! `colors.json` in the roaming folder.
//! shortcut: a rename or move made outside Qxp loses the color; keep it in the item itself (an
//! NTFS stream) if that matters.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arke_core::{Entry, EntryKind, SearchHit};

use gpui::BorrowAppContext as _;

use crate::explorer::spawn_thread;

/// The tags' names in `colors.json` and in `color:` terms, in [`crate::theme::tag_color`]'s order.
pub(crate) const NAMES: [&str; crate::theme::TAG_COUNT] =
    ["red", "orange", "yellow", "green", "blue", "purple", "gray"];

/// The tagged items, by their lowercase path: the path as given, and the tag.
#[derive(Default)]
pub(crate) struct Colors {
    tags: BTreeMap<String, (PathBuf, usize)>,
    /// To the thread that writes `colors.json`, one at a time.
    writer: Option<flume::Sender<Vec<(PathBuf, usize)>>>,
}

impl gpui::Global for Colors {}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn file() -> Option<PathBuf> {
    // Tests leave the user's colors alone.
    if cfg!(test) {
        return None;
    }
    crate::paths::roaming_file("colors.json")
}

/// `path`'s tag.
pub(crate) fn of(path: &Path, cx: &gpui::App) -> Option<usize> {
    let colors = cx.try_global::<Colors>()?;
    if colors.tags.is_empty() {
        return None;
    }
    colors.tags.get(&key(path)).map(|(_, tag)| *tag)
}

/// The tag `name` (`red`…), also in the app's language.
pub(crate) fn named(name: &str) -> Option<usize> {
    let name = name.to_lowercase();
    NAMES
        .iter()
        .position(|n| *n == name)
        .or_else(|| (0..NAMES.len()).find(|&tag| label(tag).to_lowercase() == name))
}

/// Tag `tag`'s name in the app's language.
pub(crate) fn label(tag: usize) -> String {
    rust_i18n::t!(format!("qxp.color.{}", NAMES[tag % NAMES.len()])).into_owned()
}

/// The `color:` term of a search: its tag, and the rest of the query.
pub(crate) fn split(query: &str) -> Option<(usize, String)> {
    let mut tag = None;
    let rest: Vec<&str> = query
        .split_whitespace()
        .filter(|word| match word.strip_prefix("color:").and_then(named) {
            Some(t) => {
                tag = Some(t);
                false
            }
            None => true,
        })
        .collect();
    Some((tag?, rest.join(" ")))
}

/// `query` filtered by `tag` instead of the color it had, or by none.
pub(crate) fn with_term(query: &str, tag: Option<usize>) -> String {
    let rest = split(query).map_or_else(|| query.trim().to_owned(), |(_, rest)| rest);
    match tag {
        Some(tag) => format!("{rest} color:{}", NAMES[tag])
            .trim_start()
            .to_owned(),
        None => rest,
    }
}

/// The items tagged `tag`, all or those under `root`.
pub(crate) fn tagged(tag: usize, root: Option<&Path>, cx: &gpui::App) -> Vec<PathBuf> {
    let Some(colors) = cx.try_global::<Colors>() else {
        return Vec::new();
    };
    let under = root.map(|r| {
        let mut r = key(r);
        if !r.ends_with(std::path::MAIN_SEPARATOR) {
            r.push(std::path::MAIN_SEPARATOR);
        }
        r
    });
    colors
        .tags
        .iter()
        .filter(|(k, (_, t))| *t == tag && under.as_ref().is_none_or(|u| k.starts_with(u.as_str())))
        .map(|(_, (path, _))| path.clone())
        .collect()
}

/// Search hits for `paths` (blocking: reads each one's size and date), those whose name has
/// `needle`; paths that are gone are left out. Their `rel` is the whole path, as "this PC"'s.
pub(crate) fn hits(paths: Vec<PathBuf>, needle: &str) -> Vec<Arc<SearchHit>> {
    let needle = needle.to_lowercase();
    paths
        .into_iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            if !name.to_lowercase().contains(&needle) {
                return None;
            }
            let meta = std::fs::metadata(&path).ok()?;
            let kind = if meta.is_dir() {
                EntryKind::Dir
            } else {
                EntryKind::File
            };
            let size = if meta.is_dir() { 0 } else { meta.len() };
            Some(Arc::new(SearchHit {
                rel: Arc::from(path.to_string_lossy().as_ref()),
                entry: Entry::new(name, kind, size, meta.modified().ok(), 0),
                snippet: None,
                tally: None,
            }))
        })
        .collect()
}

/// Gives `paths` the tag `tag`, or takes theirs away (`None`).
pub(crate) fn set(paths: &[PathBuf], tag: Option<usize>, cx: &mut gpui::App) {
    cx.default_global::<Colors>();
    cx.update_global::<Colors, _>(|colors, _| {
        for path in paths {
            match tag {
                Some(tag) => {
                    colors.tags.insert(key(path), (path.clone(), tag));
                }
                None => {
                    colors.tags.remove(&key(path));
                }
            }
        }
        colors.save();
    });
}

impl Colors {
    fn save(&mut self) {
        let Some(file) = file() else {
            return;
        };
        let writer = self.writer.get_or_insert_with(|| {
            let (tx, rx) = flume::unbounded::<Vec<(PathBuf, usize)>>();
            spawn_thread("qxp-colors", move || {
                while let Ok(mut all) = rx.recv() {
                    // Only the newest list matters.
                    while let Ok(newer) = rx.try_recv() {
                        all = newer;
                    }
                    write(&file, &all);
                }
            });
            tx
        });
        let _ = writer.send(self.tags.values().cloned().collect());
    }
}

fn write(file: &Path, all: &[(PathBuf, usize)]) {
    let map: BTreeMap<String, &str> = all
        .iter()
        .map(|(path, tag)| (path.to_string_lossy().into_owned(), NAMES[*tag]))
        .collect();
    let done = serde_json::to_vec_pretty(&map)
        .map_err(std::io::Error::other)
        .and_then(|json| {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            arke_core::fs::replace_file(file, &file.with_extension("json.tmp"), json)
        });
    if let Err(err) = done {
        log::warn!("colors not kept: {err}");
    }
}

fn read(file: &Path) -> BTreeMap<String, (PathBuf, usize)> {
    let map: BTreeMap<String, String> = std::fs::read(file)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default();
    map.into_iter()
        .filter_map(|(path, name)| {
            let tag = NAMES.iter().position(|n| *n == name)?;
            let path = PathBuf::from(path);
            Some((key(&path), (path, tag)))
        })
        .collect()
}

/// At startup, off the UI thread: the colors given before.
pub(crate) fn load(cx: &mut gpui::App) {
    let Some(file) = file() else {
        return;
    };
    let (tx, rx) = flume::bounded(1);
    spawn_thread("qxp-colors-load", move || {
        let _ = tx.send(read(&file));
    });
    cx.spawn(async move |cx| {
        if let Ok(found) = rx.recv_async().await {
            cx.update(|cx| {
                if !found.is_empty() {
                    cx.default_global::<Colors>();
                    cx.update_global::<Colors, _>(|colors, _| colors.tags.extend(found));
                }
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_kept_by_path_and_read_back() {
        let dir = std::env::temp_dir().join(format!("qxp-colors-{}", std::process::id()));
        let file = dir.join("colors.json");
        write(
            &file,
            &[
                (PathBuf::from(r"C:\A\Fotos"), 4),
                (PathBuf::from(r"C:\b.txt"), 0),
            ],
        );
        let back = read(&file);
        assert_eq!(
            back.get(r"c:\a\fotos"),
            Some(&(PathBuf::from(r"C:\A\Fotos"), 4))
        );
        assert_eq!(back.get(r"c:\b.txt").map(|t| t.1), Some(0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_color_term_is_split_from_the_query_and_replaced() {
        assert_eq!(split("fotos color:blue"), Some((4, "fotos".to_owned())));
        assert_eq!(split("fotos"), None);
        assert_eq!(with_term("fotos color:blue", Some(0)), "fotos color:red");
        assert_eq!(with_term("color:blue", None), "");
        assert_eq!(with_term("", Some(6)), "color:gray");
    }
}
