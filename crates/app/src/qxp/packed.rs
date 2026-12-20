//! A file of an archive being edited: a copy of it on the disk that the editor or the viewer works
//! on as on any other, and each save put back in the zip. What isn't there yet is marked on the
//! disk, so it comes back if Qxp ends first or the zip is in use.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arke_core::Fs;
use arke_core::archive_path::{ArchivePath, holding_file};
use gpui::{App, Context};
use rust_i18n::t;

use super::editor::{data_dir, file_key};
use super::has_extension;
use crate::explorer::spawn_thread;
use crate::shell::{FileOp, Landing, OpOutcome, OpProgress, Placed, Seen, SettledOp, Shell};

/// Copies nobody opened for this long go, unless the archive lacks what they hold.
const KEEP: Duration = Duration::from_hours(24);

/// A zip some program is using is tried again this often, and this many times.
const AGAIN: Duration = Duration::from_secs(5);
const TRIES: u8 = 60;

/// The copy, and where it is from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Packed {
    /// The file in its archive (`archive://…`).
    pub(crate) place: PathBuf,
    /// The copy, alone in a folder of its own.
    pub(crate) file: PathBuf,
    /// Why the archive can't be changed.
    pub(crate) fixed: Option<String>,
    /// The copy has changes that never got into the archive.
    waiting: bool,
}

impl Packed {
    /// Makes the copy to edit out of `copy`, the one in the cache. One with changes the archive
    /// didn't get stays as it is. Background thread.
    pub(crate) fn prepare(
        place: &Path,
        copy: &Path,
        fixed: Option<String>,
    ) -> std::io::Result<Self> {
        let nowhere = || std::io::Error::from(std::io::ErrorKind::NotFound);
        let all = data_dir().ok_or_else(nowhere)?.join("packed");
        let dir = all.join(file_key(place));
        let file = dir.join(copy.file_name().ok_or_else(nowhere)?);
        let waiting = marker(&dir).exists() && file.is_file();
        if !waiting {
            sweep(&all);
            match std::fs::remove_dir_all(&dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            std::fs::create_dir_all(&dir)?;
            // With the mark that it came from the internet, if it has one.
            std::fs::copy(copy, &file)?;
        }
        Ok(Self {
            place: place.to_path_buf(),
            file,
            fixed,
            waiting,
        })
    }

    /// The folder on the disk the archive is in, where what is taken out of it goes.
    pub(crate) fn folder_on_disk(&self) -> PathBuf {
        let archive = holding_file(&self.place);
        archive.parent().map_or_default(Path::to_path_buf)
    }
}

/// Beside the folder `dir` while the archive lacks what is in it: the file as it was there.
fn marker(dir: &Path) -> PathBuf {
    dir.with_extension("pending")
}

/// Deletes the copies left by files closed long ago.
fn sweep(all: &Path) {
    for dir in std::fs::read_dir(all).into_iter().flatten().flatten() {
        let age = dir
            .metadata()
            .ok()
            .filter(std::fs::Metadata::is_dir)
            .and_then(|meta| meta.modified().ok()?.elapsed().ok());
        if age.is_some_and(|age| age > KEEP)
            && !marker(&dir.path()).exists()
            && let Err(err) = std::fs::remove_dir_all(dir.path())
        {
            log::info!("an old copy of a file in an archive stays: {err}");
        }
    }
}

/// Size and date of the file in its archive; `None` when it isn't there.
type InArchive = Option<(u64, Option<SystemTime>)>;

fn look(fs: &dyn Fs, place: &Path) -> InArchive {
    let entry = fs.stat(place).ok()?;
    Some((entry.size, entry.modified))
}

fn to_marker(seen: InArchive) -> String {
    let (size, modified) = seen.unwrap_or_default();
    let secs = modified
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    format!("{size} {secs}")
}

type Stamp = Option<(SystemTime, u64)>;

fn stamp(file: &Path) -> Stamp {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Tells how it goes (what, and whether it failed): in the document, or on the pane once that is
/// closed.
type Tell = Box<dyn Fn(String, bool, &mut App)>;

/// Puts what is saved in the copy into the archive.
pub(crate) struct Keeper {
    pub(crate) packed: Packed,
    fs: Arc<dyn Fs>,
    shell: Arc<dyn Shell>,
    tell: Tell,
    /// The files beside the copy as the archive has them.
    sent: HashMap<PathBuf, Stamp>,
    /// [`to_marker`] of the file as the archive had it last: once someone else changed it, it
    /// isn't replaced before the user saves again.
    known: Option<String>,
    busy: bool,
    /// How often it failed since the last save that got there.
    failed: u8,
}

impl Keeper {
    pub(crate) fn new(
        packed: Packed,
        fs: Arc<dyn Fs>,
        shell: Arc<dyn Shell>,
        tell: Tell,
        cx: &Context<Self>,
    ) -> Self {
        let mut sent = HashMap::new();
        let mut known = None;
        if packed.waiting {
            let dir = packed.file.parent().unwrap_or(&packed.file);
            known = std::fs::read_to_string(marker(dir)).ok();
        } else {
            sent.insert(packed.file.clone(), stamp(&packed.file));
            let (fs, place) = (Arc::clone(&fs), packed.place.clone());
            cx.spawn(async move |this, cx| {
                let now = cx.background_executor();
                let now = now.spawn(async move { to_marker(look(&*fs, &place)) });
                let now = now.await;
                let _ = this.update(cx, |k, _| k.known.get_or_insert(now).len());
            })
            .detach();
        }
        Self {
            packed,
            fs,
            shell,
            tell,
            sent,
            known,
            busy: false,
            failed: 0,
        }
    }

    /// What was saved and isn't in the archive: the file, and the pictures the viewer made of it.
    /// Not what a script that ran there wrote.
    fn unsent(&self) -> Vec<(PathBuf, Stamp)> {
        let pictures = super::viewer::shows(&self.packed.file);
        let dir = self.packed.file.parent().map(std::fs::read_dir);
        dir.into_iter()
            .flatten()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|p| *p == self.packed.file || (pictures && has_extension(p, &["png"])))
            .map(|p| (stamp(&p), p))
            .filter(|(now, p)| self.sent.get(p) != Some(now))
            .map(|(now, p)| (p, now))
            .collect()
    }

    /// Puts what was saved since the last time into the archive, in the background.
    pub(crate) fn send(&mut self, cx: &mut Context<Self>) {
        if self.packed.fixed.is_some() {
            return;
        }
        let files = self.unsent();
        let Some(dir) = self.packed.file.parent().filter(|_| !files.is_empty()) else {
            return;
        };
        let mark = marker(dir);
        // Until the archive has it, it is found the next time.
        if !mark.exists()
            && let Err(err) = std::fs::write(&mark, self.known.as_deref().unwrap_or_default())
        {
            log::warn!("{} not written: {err}", mark.display());
        }
        if self.busy {
            return;
        }
        self.busy = true;
        let place = self.packed.place.clone();
        let archive = holding_file(&place);
        let name = archive.file_name().unwrap_or_default().to_string_lossy();
        let name = name.into_owned();
        (self.tell)(t!("qxp.packed.saving", name = name).into_owned(), false, cx);
        let (fs, shell) = (Arc::clone(&self.fs), Arc::clone(&self.shell));
        let (main, known) = (self.packed.file.clone(), self.known.clone());
        let paths: Vec<PathBuf> = files.iter().map(|(p, _)| p.clone()).collect();
        // Held until it is done, also when its tab closes first.
        let this = cx.entity();
        cx.spawn(async move |_, cx| {
            let started = Instant::now();
            let (end, ended) = flume::bounded(1);
            // Not on the executor: it may wait for the user to give a password.
            spawn_thread("save-in-archive", move || {
                let before = look(&*fs, &place);
                let text = to_marker(before);
                let known = known.filter(|known| !known.is_empty());
                let changed = known.is_some_and(|known| known != text);
                let done = if changed && paths.contains(&main) {
                    Err((t!("qxp.editor.changed_outside").into_owned(), false))
                } else {
                    put(&*shell, &place, before, &main, &paths)
                };
                let _ = end.send((done, to_marker(look(&*fs, &place))));
            });
            let Ok((done, now)) = ended.recv_async().await else {
                return;
            };
            let took = started.elapsed();
            this.update(cx, |k, cx| {
                k.known = Some(now);
                let again = matches!(done, Err((_, true))) && k.failed < TRIES;
                k.failed = if again { k.failed + 1 } else { 0 };
                if !again {
                    // Those that failed too: they wait for the next save.
                    k.sent.extend(files);
                }
                match done {
                    Ok(()) => {
                        if k.unsent().is_empty()
                            && let Err(err) = std::fs::remove_file(&mark)
                        {
                            log::warn!("a file in its archive still counts as waiting: {err}");
                        }
                        let said = t!("qxp.packed.saved", name = name).into_owned();
                        (k.tell)(said, false, cx);
                    }
                    Err((err, _)) => {
                        let said = t!("qxp.editor.save_failed", error = err).into_owned();
                        (k.tell)(said, true, cx);
                    }
                }
            });
            let again = this.update(cx, |k, _| k.failed > 0);
            // Every save writes the whole zip again: with a big one and "save automatically", not
            // all the time.
            if again {
                cx.background_executor().timer(AGAIN).await;
            } else if took > Duration::from_millis(300) {
                cx.background_executor().timer(took * 4).await;
            }
            this.update(cx, |k, cx| {
                k.busy = false;
                k.send(cx);
            });
        })
        .detach();
    }
}

/// Puts `files` in the folder `place` is in: `main` over it, the others under a free name. Else
/// why not, and whether it may work later.
fn put(
    shell: &dyn Shell,
    place: &Path,
    before: InArchive,
    main: &Path,
    files: &[PathBuf],
) -> Result<(), (String, bool)> {
    let folder = ArchivePath::from_path(place).and_then(|p| p.parent_inside());
    let Some(folder) = folder.map(|folder| folder.to_path()) else {
        let gone = std::io::Error::from(std::io::ErrorKind::NotFound);
        return Err((gone.to_string(), false));
    };
    let items = files.iter().map(|file| Placed {
        source: file.clone(),
        folder: folder.clone(),
        landing: if file == main {
            Landing::Replaces
        } else {
            Landing::Duplicate
        },
    });
    let seen = before.map(|(size, modified)| Seen {
        // Joined as the one that checks it does.
        path: folder.join(main.file_name().unwrap_or_default()),
        size,
        modified,
    });
    let op = SettledOp {
        items: items.collect(),
        replaced: seen.into_iter().collect(),
        ..SettledOp::plain(FileOp::Copy {
            sources: files.to_vec(),
            dest: folder,
        })
    };
    let progress = Arc::new(OpProgress::default());
    match shell.file_op_settled(&op, None, &progress).0 {
        Ok(OpOutcome::Done) => Ok(()),
        // The password wasn't given.
        Ok(_) => Err((t!("qxp.editor.unsaved").into_owned(), false)),
        Err(error) => Err((error.to_string(), true)),
    }
}
