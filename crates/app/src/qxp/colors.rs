//! Color tags, as in Finder: an item gets any of seven colors from its menu, shown as a bar left
//! of its icon (a folder is also drawn in the last one), and the search panel filters by them. Kept by path in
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

/// One item as `colors.json` keeps it: its path and its tags.
type Tagged = (PathBuf, Vec<usize>);

/// The tagged items, by their lowercase path: the path as given, and its tags in the order given.
#[derive(Default)]
pub(crate) struct Colors {
    tags: BTreeMap<String, Tagged>,
    /// To the thread that writes `colors.json`, one at a time.
    writer: Option<flume::Sender<Vec<Tagged>>>,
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

/// `path`'s tags, in the order given.
pub(crate) fn of(path: &Path, cx: &gpui::App) -> Vec<usize> {
    let Some(colors) = cx.try_global::<Colors>() else {
        return Vec::new();
    };
    if colors.tags.is_empty() {
        return Vec::new();
    }
    colors
        .tags
        .get(&key(path))
        .map_or_else(Vec::new, |(_, tags)| tags.clone())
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

/// The tags some item has, in their order.
pub(crate) fn used(cx: &gpui::App) -> Vec<usize> {
    let Some(colors) = cx.try_global::<Colors>() else {
        return Vec::new();
    };
    (0..NAMES.len())
        .filter(|tag| colors.tags.values().any(|(_, t)| t.contains(tag)))
        .collect()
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
        .filter(|(k, (_, t))| {
            t.contains(&tag) && under.as_ref().is_none_or(|u| k.starts_with(u.as_str()))
        })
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

/// Puts tag `tag` on `paths`, takes it off if they all have it, or takes all theirs off (`None`).
pub(crate) fn toggle(paths: &[PathBuf], tag: Option<usize>, cx: &mut gpui::App) {
    cx.default_global::<Colors>();
    cx.update_global::<Colors, _>(|colors, _| {
        colors.apply(paths, tag);
        colors.save();
    });
}

impl Colors {
    fn apply(&mut self, paths: &[PathBuf], tag: Option<usize>) {
        let Some(tag) = tag else {
            for path in paths {
                self.tags.remove(&key(path));
            }
            return;
        };
        let all_have = paths.iter().all(|path| {
            self.tags
                .get(&key(path))
                .is_some_and(|(_, tags)| tags.contains(&tag))
        });
        for path in paths {
            let (_, tags) = self
                .tags
                .entry(key(path))
                .or_insert_with(|| (path.clone(), Vec::new()));
            if all_have {
                tags.retain(|t| *t != tag);
            } else if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        self.tags.retain(|_, (_, tags)| !tags.is_empty());
    }

    fn save(&mut self) {
        let Some(file) = file() else {
            return;
        };
        let writer = self.writer.get_or_insert_with(|| {
            let (tx, rx) = flume::unbounded::<Vec<(PathBuf, Vec<usize>)>>();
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

fn write(file: &Path, all: &[(PathBuf, Vec<usize>)]) {
    let map: BTreeMap<String, Vec<&str>> = all
        .iter()
        .map(|(path, tags)| {
            let names = tags.iter().map(|tag| NAMES[*tag]).collect();
            (path.to_string_lossy().into_owned(), names)
        })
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

/// An item's tags in `colors.json`: a list, or the single name written before there were several.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Stored {
    One(String),
    Many(Vec<String>),
}

fn read(file: &Path) -> BTreeMap<String, (PathBuf, Vec<usize>)> {
    let map: BTreeMap<String, Stored> = std::fs::read(file)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default();
    map.into_iter()
        .filter_map(|(path, stored)| {
            let names = match stored {
                Stored::One(name) => vec![name],
                Stored::Many(names) => names,
            };
            let tags: Vec<usize> = names
                .iter()
                .filter_map(|name| NAMES.iter().position(|n| n == name))
                .collect();
            let path = PathBuf::from(path);
            (!tags.is_empty()).then(|| (key(&path), (path, tags)))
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
                (PathBuf::from(r"C:\A\Fotos"), vec![4, 0]),
                (PathBuf::from(r"C:\b.txt"), vec![0]),
            ],
        );
        let back = read(&file);
        assert_eq!(
            back.get(r"c:\a\fotos"),
            Some(&(PathBuf::from(r"C:\A\Fotos"), vec![4, 0]))
        );
        assert_eq!(back.get(r"c:\b.txt").map(|t| t.1.clone()), Some(vec![0]));
        // The file as written before there were several.
        std::fs::write(&file, r#"{"C:\\c":"green"}"#).unwrap();
        assert_eq!(read(&file).get(r"c:\c").map(|t| t.1.clone()), Some(vec![3]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tag_is_added_until_all_have_it_then_taken_off() {
        let mut colors = Colors::default();
        let (a, b) = (PathBuf::from("a"), PathBuf::from("b"));
        let both = [a.clone(), b];
        colors.apply(std::slice::from_ref(&a), Some(4));
        colors.apply(&both, Some(0));
        colors.apply(&both, Some(4));
        assert_eq!(colors.tags["a"].1, [4, 0]);
        assert_eq!(colors.tags["b"].1, [0, 4]);
        colors.apply(&both, Some(4));
        assert_eq!(colors.tags["a"].1, [0]);
        colors.apply(&both, Some(0));
        assert!(colors.tags.is_empty());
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
