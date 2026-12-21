//! The text editor a tab shows (F4 on a file). Each kind of file (`family.rs`) has its look and
//! tools. Unsaved text is kept as a draft, so closing the tab or the app loses nothing.

mod bars;
mod grid;
mod layout;
mod paint;
mod run;

use std::cell::Cell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent,
    UTF16Selection, Window, px,
};
use rust_i18n::t;

use super::buffer::{Buffer, Format, compact_json, open_bytes, pretty_json};
use super::display::{Act, web_addresses};
use super::family::{Family, is_env};
use super::highlight::Highlighter;
use super::{has_extension, markdown};
use crate::qxp::setting;
use crate::settings::QxpOnClose;
use crate::text_input::TextInput;
use layout::{Layout, Shown, Sizes};

// shortcut: the whole text is in memory and copied on each edit; raise with a rope if needed.
const MAX_BYTES: u64 = 2 << 20;
/// Files up to this size are shown, without editing them. Of a bigger log, its end.
const MAX_SHOWN: u64 = 50 << 20;
const PAD: f32 = 12.;
/// Height of the selection's tools.
const TOOLS_H: f32 = 34.;
/// Room kept for their width, so they stay inside the window.
const TOOLS_W: f32 = 276.;
/// Width of the scroll bar.
const BAR_W: f32 = 12.;

gpui::actions!(
    qxp_editor,
    [
        Find,
        FindNext,
        FindPrevious,
        Replace,
        GoToLine,
        Comment,
        Indent,
        Outdent,
        AddNext,
        MoveUp,
        MoveDown,
        CopyUp,
        CopyDown,
        CaretUp,
        CaretDown,
        DeleteLine,
        ToggleFold,
        Run,
        ToggleView
    ]
);

/// What opens over the text: search and replace, or a line to go to.
enum Strip {
    Find {
        find: gpui::Entity<TextInput>,
        /// `None` while only searching.
        replace: Option<gpui::Entity<TextInput>>,
        /// Only the lines with a match are shown.
        filter: bool,
        _events: Vec<gpui::Subscription>,
    },
    Go {
        input: gpui::Entity<TextInput>,
        _events: gpui::Subscription,
    },
}

/// What is wrong in the text, and where.
struct Problem {
    line: usize,
    message: String,
}

/// Another file to open: a link to it was followed.
pub(crate) struct OpenFile(pub(crate) PathBuf);

impl gpui::EventEmitter<OpenFile> for Editor {}

/// When a file was written and its size: enough to know it changed.
type Stamp = Option<(SystemTime, u64)>;

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent states of the view"
)]
pub(crate) struct Editor {
    pub(crate) path: PathBuf,
    family: Family,
    focus: FocusHandle,
    buffer: Buffer,
    /// `None`: the file couldn't be opened and there is nothing to edit.
    format: Option<Format>,
    /// Shown without editing: too big, or a program's output.
    read_only: bool,
    /// The file's bytes as last read or written: what tells unsaved changes and outside ones.
    disk: Vec<u8>,
    seen: Stamp,
    status: String,
    /// A minified file as it was laid out for reading: not a change until edited.
    clean: Option<String>,
    /// [`Editor::dirty`] for a revision of the text.
    dirty: Cell<Option<(u64, bool)>>,
    /// A save found the file changed by someone else; the next one overwrites it.
    overwrite: bool,
    /// The pending automatic save; a new edit replaces it.
    autosave: Option<gpui::Task<()>>,
    watch: Option<gpui::Task<()>>,
    /// Where the caret was when last written down.
    remembered: usize,

    /// Markdown as it reads, a table as a grid; false: the file's text.
    pretty: bool,
    /// The file is a `.env`.
    env: bool,
    /// Its values are in sight.
    secrets: bool,
    /// Text drawn with its characters in columns, which a letter of uneven width would break.
    aligned: bool,
    /// A script whose accents the program that runs it would read wrong.
    accents: bool,
    words: usize,
    /// Columns of one level of indentation.
    unit: usize,
    problem: Option<Problem>,
    /// `None` for plain text.
    highlight: Option<Highlighter>,

    layout: Layout,
    sizes: Sizes,
    /// Lines whose block is folded away, in order.
    folds: Vec<usize>,
    /// Where the text starts (from the left edge) and how wide it can get.
    column: (Pixels, Pixels),
    /// Width of the line numbers, and of everything left of the text.
    numbers: f32,
    gutter: Pixels,
    scroll_x: f32,
    scroll_y: f64,
    /// The next frame scrolls to the caret, or to the end.
    follow: bool,
    /// The next frame puts the caret's row in the middle (a match found).
    centre: bool,
    to_end: bool,
    /// The log's end stays in sight as it grows.
    tail: bool,
    /// The rows painted last.
    shown: Vec<Shown>,
    bounds: Bounds<Pixels>,
    /// How far from the left Up and Down keep to.
    goal: Option<Pixels>,
    /// The mouse is selecting.
    dragging: bool,
    /// The scroll bar is being dragged, held this far from its thumb's top.
    bar: Option<f32>,
    /// The user clicked or typed in the text: the caret's line shows its marks from then on.
    used: bool,
    /// Where the selection's tools go, as painted last.
    tools_at: Option<Point<Pixels>>,

    strip: Option<Strip>,
    /// What is searched for.
    needle: Option<String>,
    /// How many times it is in the text, of the revision and the search it was counted for.
    count: std::cell::RefCell<(u64, String, usize)>,
    /// The list of headings is open.
    contents: bool,
    grid: grid::Grid,
    run: Option<run::Job>,
    /// Where the file is in its archive, when what is edited is a copy of it.
    packed_at: Option<PathBuf>,
}

pub(crate) fn data_dir() -> Option<PathBuf> {
    // Tests leave the user's files alone.
    let dir = if cfg!(test) {
        std::env::temp_dir().into_os_string()
    } else {
        std::env::var_os("LOCALAPPDATA")?
    };
    Some(PathBuf::from(dir).join("Qxp"))
}

pub(crate) fn file_key(file: &Path) -> String {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hash = DefaultHasher::new();
    file.to_string_lossy().to_lowercase().hash(&mut hash);
    format!("{:016x}", hash.finish())
}

fn draft_path(file: &Path) -> Option<PathBuf> {
    Some(
        data_dir()?
            .join("drafts")
            .join(format!("{}.txt", file_key(file))),
    )
}

/// Where the caret was left in the files edited lately, by [`file_key`].
fn positions() -> Option<(PathBuf, serde_json::Map<String, serde_json::Value>)> {
    let path = data_dir()?.join("positions.json");
    let map = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    Some((path, map))
}

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

struct Content {
    bytes: Vec<u8>,
    text: String,
    format: Format,
    read_only: bool,
}

fn read(path: &Path) -> Result<Content, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let big = meta.len() > MAX_SHOWN;
    if !meta.is_file() || (big && Family::of(path) != Family::Log) {
        return Err(t!("qxp.editor.too_big").into_owned());
    }
    let bytes = if big {
        read_end(path, meta.len() - MAX_SHOWN).map_err(|e| e.to_string())?
    } else {
        std::fs::read(path).map_err(|e| e.to_string())?
    };
    let (text, format) =
        open_bytes(&bytes).ok_or_else(|| t!("qxp.editor.not_text").into_owned())?;
    Ok(Content {
        text,
        format,
        read_only: bytes.len() as u64 > MAX_BYTES,
        bytes,
    })
}

/// The file from the first whole line after `from`.
fn read_end(path: &Path, from: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let cut = bytes.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    bytes.drain(..cut);
    Ok(bytes)
}

/// A drawing made of characters, or columns lined up with spaces.
fn is_aligned(text: &str) -> bool {
    let columns = |line: &&str| {
        line.trim_start().contains("   ")
            || line.contains(|c| matches!(c, '\u{2500}'..='\u{259f}'))
            || line.trim_start().contains('\t')
    };
    text.lines().take(400).filter(columns).count() >= 2
}

impl Editor {
    fn blank(path: PathBuf, family: Family, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            buffer: Buffer::new(String::new()),
            format: None,
            read_only: false,
            disk: Vec::new(),
            seen: None,
            status: String::new(),
            clean: None,
            dirty: Cell::new(None),
            overwrite: false,
            autosave: None,
            watch: None,
            remembered: 0,
            pretty: matches!(family, Family::Markdown | Family::Table)
                && !setting(cx, |s| s.qxp_raw),
            env: is_env(&path),
            secrets: false,
            aligned: false,
            accents: false,
            words: 0,
            unit: 4,
            problem: None,
            highlight: None,
            layout: Layout::default(),
            sizes: Sizes::default(),
            folds: Vec::new(),
            column: (px(0.), px(0.)),
            numbers: 0.,
            gutter: px(0.),
            scroll_x: 0.,
            scroll_y: 0.,
            follow: false,
            centre: false,
            to_end: false,
            tail: false,
            shown: Vec::new(),
            bounds: Bounds::default(),
            goal: None,
            dragging: false,
            bar: None,
            used: false,
            tools_at: None,
            strip: None,
            needle: None,
            count: std::cell::RefCell::default(),
            contents: false,
            grid: grid::Grid::default(),
            run: None,
            packed_at: None,
            family,
            path,
        }
    }

    pub(crate) fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let family = Family::of(&path);
        let mut this = Self::blank(path, family, cx);
        this.seen = stamp(&this.path);
        match read(&this.path) {
            Ok(content) => {
                let mut text = content.text;
                this.disk = content.bytes;
                this.format = Some(content.format);
                this.read_only = content.read_only;
                if let Some(draft) =
                    draft_path(&this.path).and_then(|p| std::fs::read_to_string(p).ok())
                    && draft != text
                    && !this.read_only
                {
                    text = draft;
                    this.status = t!("qxp.editor.draft_restored").into_owned();
                } else {
                    text = this.for_reading(text);
                }
                if !this.read_only && this.family != Family::Log {
                    this.highlight = Highlighter::of(&this.path, text.lines().next().unwrap_or(""));
                }
                this.aligned = this.family == Family::Text
                    && (has_extension(&this.path, &["nfo"]) || is_aligned(&text));
                this.buffer = Buffer::new(text);
                this.unit = this.buffer.detect_indent();
                let left =
                    positions().and_then(|(_, map)| map.get(&file_key(&this.path))?.as_u64());
                if let Some(at) = left {
                    this.buffer.move_to(at as usize, false);
                    this.remembered = this.buffer.caret();
                    this.follow = true;
                } else if this.family == Family::Log {
                    this.buffer.move_to(usize::MAX, false);
                    this.follow = true;
                }
                this.read_text();
                this.schedule_save(cx);
                this.watch = Some(Self::watch(cx));
            }
            Err(err) => this.status = err,
        }
        this
    }

    /// An empty text that only a program writes in.
    fn output(cx: &mut Context<Self>) -> Self {
        let mut this = Self::blank(PathBuf::new(), Family::Log, cx);
        this.format = Some(Format::UTF8);
        this.read_only = true;
        this
    }

    /// A minified JSON is laid out to read it; it stays as it was on disk.
    fn for_reading(&mut self, text: String) -> String {
        self.clean = None;
        self.dirty.set(None);
        if self.is_json()
            && text.len() > 120
            && text.lines().count() <= 2
            && let Some(pretty) = pretty_json(&text)
        {
            self.clean = Some(pretty.clone());
            return pretty;
        }
        text
    }

    /// Looks every second whether the file changed outside, and writes down where the caret is.
    // shortcut: a log that grows is read whole again; read only what is new if it matters.
    fn watch(cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok((path, seen)) = this.update(cx, |e, _| {
                    e.remember();
                    (e.path.clone(), e.seen)
                }) else {
                    return;
                };
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        let now = stamp(&path);
                        (now.is_some() && now != seen).then(|| (now, read(&path)))
                    })
                    .await;
                if let Some((now, content)) = found {
                    let _ = this.update(cx, |e, cx| e.changed_outside(now, content, cx));
                }
            }
        })
    }

    fn changed_outside(
        &mut self,
        now: Stamp,
        content: Result<Content, String>,
        cx: &mut Context<Self>,
    ) {
        self.seen = now;
        // With changes of its own, saving finds out and asks.
        if self.dirty() {
            return;
        }
        let Ok(content) = content else { return };
        if content.bytes == self.disk {
            return;
        }
        self.disk = content.bytes;
        self.format = Some(content.format);
        self.read_only = content.read_only;
        let text = self.for_reading(content.text);
        self.buffer.reload(text);
        self.invalidate();
        self.to_end = self.tail;
        cx.notify();
    }

    /// Writes down where the caret is, to open the file there the next time.
    fn remember(&mut self) {
        const MOST: usize = 500;
        let at = self.buffer.caret();
        if at == self.remembered || self.path.as_os_str().is_empty() {
            return;
        }
        self.remembered = at;
        let Some((path, mut map)) = positions() else {
            return;
        };
        if map.len() >= MOST
            && let Some(old) = map.keys().next().cloned()
        {
            map.remove(&old);
        }
        map.insert(file_key(&self.path), at.into());
        let done = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, serde_json::Value::Object(map).to_string()));
        if let Err(err) = done {
            log::warn!("editor positions not written: {err}");
        }
    }

    pub(crate) const fn editable(&self) -> bool {
        self.format.is_some() && !self.read_only
    }

    /// With "save automatically", a second after the last edit.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.autosave =
            (self.dirty() && setting(cx, |s| s.qxp_on_close) == QxpOnClose::Save).then(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    // The editor may be gone: closing its tab saved it.
                    let _ = this.update(cx, Self::save_unasked);
                })
            });
    }

    /// Saves, but never over a change made outside: that waits for the user's Ctrl+S or answer.
    pub(crate) fn save_unasked(&mut self, cx: &mut Context<Self>) -> bool {
        // Nothing changed (a minified JSON shown laid out too): the file stays as it is.
        if !self.dirty() {
            return true;
        }
        let asked = self.overwrite;
        self.overwrite = false;
        self.save(cx);
        self.overwrite |= asked && self.dirty();
        !self.dirty()
    }

    /// The text is of a copy of `packed`'s file, which can only be read when that can't change.
    pub(crate) fn keep_in(&mut self, packed: &super::packed::Packed) {
        self.packed_at = Some(packed.place.clone());
        if let Some(reason) = &packed.fixed
            && self.format.is_some()
        {
            self.read_only = true;
            self.dirty.set(None);
            self.status.clone_from(reason);
        }
    }

    /// Tells the user `said`.
    pub(crate) fn say(&mut self, said: String, cx: &mut Context<Self>) {
        if self.status != said {
            self.status = said;
            cx.notify();
        }
    }

    /// "Don't save": the draft goes, so the file opens as it is on disk.
    pub(crate) fn discard(&mut self, cx: &mut gpui::App) {
        super::drafts::note(&self.path, false, cx);
        self.autosave = None;
        self.format = None;
        self.dirty.set(None);
        if let Some(draft) = draft_path(&self.path)
            && let Err(err) = std::fs::remove_file(draft)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("editor draft not removed: {err}");
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        let rev = self.buffer.rev();
        if let Some((of, dirty)) = self.dirty.get()
            && of == rev
        {
            return dirty;
        }
        let dirty = !self.read_only
            && self.clean.as_deref() != Some(self.buffer.text())
            && self
                .format
                .is_some_and(|f| f.encode(self.buffer.text()) != self.disk);
        self.dirty.set(Some((rev, dirty)));
        dirty
    }

    fn is_json(&self) -> bool {
        has_extension(&self.path, &["json", "geojson"])
    }

    /// After any edit: keeps the draft in step with the text.
    fn edited(&mut self, cx: &mut Context<Self>) {
        self.status.clear();
        self.follow = true;
        self.used = true;
        self.goal = None;
        self.invalidate();
        self.unfold_caret();
        if let Some(draft) = draft_path(&self.path) {
            let done = if self.dirty() {
                draft
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&draft, self.buffer.text()))
            } else {
                match std::fs::remove_file(&draft) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                    _ => Ok(()),
                }
            };
            match done {
                Ok(()) => super::drafts::note(&self.path, self.dirty(), cx),
                Err(err) => {
                    self.status = t!("qxp.editor.draft_failed", error = err).into_owned();
                }
            }
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// The text changed: the colors from there on are out of date, and the folded lines after it
    /// moved.
    fn invalidate(&mut self) {
        let Some(at) = self.buffer.take_changed() else {
            return;
        };
        let before = self.layout.lines.len();
        let line = self.line_of(at);
        if let Some(highlight) = &mut self.highlight {
            highlight.invalidate(line);
        }
        let folds = std::mem::take(&mut self.folds);
        self.read_text();
        let moved = self.layout.lines.len().cast_signed() - before.cast_signed();
        self.folds = folds
            .into_iter()
            .map(|f| {
                if f > line {
                    f.saturating_add_signed(moved)
                } else {
                    f
                }
            })
            .filter(|&f| self.layout.ends.get(f).is_some_and(|&e| e > 0))
            .collect();
        self.grid.forget();
    }

    pub(crate) fn save(&mut self, cx: &mut Context<Self>) {
        let Some(format) = self.format.filter(|_| !self.read_only) else {
            return;
        };
        let on_disk = std::fs::read(&self.path).ok();
        if on_disk.as_ref().is_some_and(|now| *now != self.disk) && !self.overwrite {
            self.overwrite = true;
            self.status = t!("qxp.editor.changed_outside").into_owned();
        } else {
            let format = format.fitting(self.buffer.text());
            self.format = Some(format);
            let bytes = format.encode(self.buffer.text());
            match std::fs::write(&self.path, &bytes) {
                Ok(()) => {
                    self.disk = bytes;
                    self.seen = stamp(&self.path);
                    self.clean = None;
                    self.dirty.set(None);
                    self.overwrite = false;
                    let (follow, used) = (self.follow, self.used);
                    self.edited(cx);
                    // Saving by itself doesn't move what is being read.
                    (self.follow, self.used) = (follow, used);
                    self.status = t!("qxp.editor.saved").into_owned();
                }
                Err(err) => self.status = t!("qxp.editor.save_failed", error = err).into_owned(),
            }
        }
        cx.notify();
    }

    /// What is only known from the text: how many words, whether a script reads right, errors.
    fn find_problem(&mut self) -> Option<Problem> {
        let text = self.buffer.text();
        self.words = if self.family.prose() {
            text.split_whitespace()
                .filter(|w| w.contains(char::is_alphanumeric))
                .count()
        } else {
            0
        };
        self.accents = self
            .format
            .is_some_and(|f| run::misreads(&self.path, text, f));
        if self.family != Family::Data || self.read_only || text.trim().is_empty() {
            return None;
        }
        let line_at = |at: usize| text[..at.min(text.len())].matches('\n').count();
        if self.is_json() {
            let err = serde_json::from_str::<serde::de::IgnoredAny>(text).err()?;
            let line = err.line().saturating_sub(1);
            let rest = text.lines().nth(line).unwrap_or_default();
            // Comments: the programs that read such a file (VS Code's settings) take them.
            let comment = rest
                .get(err.column().saturating_sub(1)..)
                .is_some_and(|r| r.starts_with('/'));
            let message = err.to_string();
            return (!comment).then(|| Problem {
                line,
                message: message
                    .split(" at line")
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            });
        }
        if has_extension(&self.path, &["toml"]) {
            let err = toml::from_str::<toml::Table>(text).err()?;
            return Some(Problem {
                line: err.span().map_or(0, |s| line_at(s.start)),
                message: err.message().to_owned(),
            });
        }
        if has_extension(&self.path, &["xml", "xsl", "xsd", "svg", "plist"]) {
            let options = roxmltree::ParsingOptions {
                allow_dtd: true,
                ..roxmltree::ParsingOptions::default()
            };
            let err = roxmltree::Document::parse_with_options(text, options).err()?;
            let message = err.to_string();
            return Some(Problem {
                line: (err.pos().row as usize).saturating_sub(1),
                message: message.split(" at ").next().unwrap_or_default().to_owned(),
            });
        }
        // shortcut: the one mistake of YAML that can be told without reading it all; a real
        // parser when one is worth its size.
        if has_extension(&self.path, &["yaml", "yml"]) {
            let line = text.lines().position(|l| {
                l.trim_start_matches(' ').starts_with('\t') && !l.trim().is_empty()
            })?;
            return Some(Problem {
                line,
                message: t!("qxp.editor.yaml_tab").into_owned(),
            });
        }
        None
    }

    /// The carets go to `to` (one for each, the main one's last).
    fn go(&mut self, to: &[usize], extend: bool) {
        self.buffer.move_all(to, extend);
        self.follow = true;
        self.used = true;
        self.unfold_caret();
    }

    fn unfold_caret(&mut self) {
        let line = self.line_of(self.buffer.caret());
        let ends = &self.layout.ends;
        self.folds
            .retain(|&f| !(f < line && ends.get(f).is_some_and(|&e| line <= e)));
    }

    /// The caret of every selection taken somewhere else.
    fn each_caret(&self, to: impl Fn(&Self, Range<usize>, usize) -> usize) -> Vec<usize> {
        self.buffer
            .selections()
            .into_iter()
            .map(|(range, caret)| to(self, range, caret))
            .collect()
    }

    fn movement(
        &mut self,
        key: &str,
        ctrl: bool,
        shift: bool,
        window: &Window,
    ) -> Option<Vec<usize>> {
        let page = ((self.bounds.size.height / px(self.sizes.row)) as isize - 1).max(1);
        let rows = match key {
            "up" => Some(-1),
            "down" => Some(1),
            "pageup" => Some(-page),
            "pagedown" => Some(page),
            _ => None,
        };
        if let Some(rows) = rows {
            return (!ctrl).then(|| self.vertical(rows, window));
        }
        let jump = !shift;
        let to = match key {
            "left" if ctrl => self.each_caret(|e, _, at| e.buffer.word_left(at)),
            "right" if ctrl => self.each_caret(|e, _, at| e.buffer.word_right(at)),
            "left" => self.each_caret(|e, range, at| {
                if jump && !range.is_empty() {
                    range.start
                } else {
                    e.buffer.prev(at)
                }
            }),
            "right" => self.each_caret(|e, range, at| {
                if jump && !range.is_empty() {
                    range.end
                } else {
                    e.buffer.next(at)
                }
            }),
            "home" if ctrl => vec![0; self.buffer.selections().len()],
            "end" if ctrl => vec![usize::MAX; self.buffer.selections().len()],
            "home" => self.each_caret(|e, _, at| {
                let Some(row) = e.layout.rows.get(e.row_of(at)) else {
                    return at;
                };
                let text = &e.buffer.text()[row.src.clone()];
                let body = row.src.start + text.len() - text.trim_start().len();
                // In code, first where the line's text starts.
                if e.family.code() && row.first && at != body && body < row.src.end {
                    body
                } else {
                    row.src.start
                }
            }),
            "end" => self.each_caret(|e, _, at| {
                e.layout
                    .rows
                    .get(e.row_of(at))
                    .map_or(at, |row| e.row_end(row))
            }),
            _ => return None,
        };
        self.goal = None;
        Some(to)
    }

    /// Backspace, Delete and Enter, as every caret. False: another key.
    fn edit_key(&mut self, key: &str, ctrl: bool) -> bool {
        let pairs = self.family.code();
        let prose = self.family.prose();
        let lists = self.family == Family::Markdown;
        match key {
            "backspace" | "delete" => self.buffer.each(|b| {
                let (caret, selection) = (b.caret(), b.selection());
                let range = if key == "backspace" && !ctrl && pairs && b.between_pair() {
                    caret - 1..caret + 1
                } else if !selection.is_empty() {
                    selection
                } else if key == "delete" {
                    caret..if ctrl {
                        b.word_right(caret)
                    } else {
                        b.next(caret)
                    }
                } else {
                    (if ctrl {
                        b.word_left(caret)
                    } else {
                        b.prev(caret)
                    })..caret
                };
                b.replace(range, "");
            }),
            "enter" if !ctrl => self.buffer.each(|b| {
                if prose {
                    b.new_line_prose(lists);
                } else {
                    b.new_line();
                }
            }),
            _ => return false,
        }
        true
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let (ctrl, shift) = (key.modifiers.control, key.modifiers.shift);
        // AltGr is Ctrl+Alt: it types characters.
        if key.modifiers.alt || self.format.is_none() {
            return;
        }
        // A cell is being written: the keys are its box's, never the text's under it.
        if self.grid_shown() && self.grid.editing() {
            return;
        }
        let name = key.key.as_str();
        if self.grid_shown() && self.grid_key(name, ctrl, window, cx) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        self.relayout(window, cx);
        let can = self.editable();
        if let Some(to) = self.movement(name, ctrl, shift, window) {
            self.go(&to, shift);
        } else if can && self.edit_key(name, ctrl) {
            self.edited(cx);
        } else {
            match name {
                "a" if ctrl => {
                    self.buffer.one_caret();
                    self.buffer.select(0..self.buffer.text().len());
                }
                "c" | "x" if ctrl => {
                    let parts: Vec<&str> = self
                        .buffer
                        .selections()
                        .into_iter()
                        .map(|(r, _)| &self.buffer.text()[r])
                        .filter(|t| !t.is_empty())
                        .collect();
                    if !parts.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(parts.join("\n")));
                        if name == "x" && can {
                            self.buffer.each(|b| b.insert(""));
                            self.edited(cx);
                        }
                    }
                }
                "v" if ctrl => {
                    let text = cx.read_from_clipboard().and_then(|c| c.text());
                    if let Some(text) = text.filter(|_| can) {
                        let text = text.replace("\r\n", "\n");
                        self.buffer.each(|b| b.insert(&text));
                        self.edited(cx);
                    }
                }
                "z" | "y" if ctrl => self.undo(shift || name == "y", cx),
                "s" if ctrl && !shift => self.save(cx),
                "escape" if self.buffer.one_caret() => {}
                "escape" if self.strip.is_some() => self.close_strip(window, cx),
                // Typed characters arrive through the input handler; other shortcuts go on.
                _ => return,
            }
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    /// An edit by every caret, if the text can be edited.
    fn change(&mut self, cx: &mut Context<Self>, edit: impl FnMut(&mut Buffer)) {
        if self.editable() {
            self.buffer.each(edit);
            self.edited(cx);
        }
    }

    fn indent(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        if self.grid_shown() {
            self.grid_step(0, 1, window, cx);
            return;
        }
        // In a Markdown list Tab makes the item a level deeper.
        let item = self.family == Family::Markdown && {
            let line =
                &self.buffer.text()[self.layout.lines[self.line_of(self.buffer.caret())].clone()];
            line.trim_start().starts_with(['-', '*', '+'])
        };
        self.change(cx, |b| {
            if item || b.selected().contains('\n') {
                b.indent(false);
            } else {
                b.insert_indent();
            }
        });
    }

    fn outdent(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        if self.grid_shown() {
            self.grid_step(0, -1, window, cx);
            return;
        }
        self.change(cx, |b| b.indent(true));
    }

    fn comment(&mut self, _: &Comment, _: &mut Window, cx: &mut Context<Self>) {
        let token = self.highlight.as_ref().and_then(Highlighter::comment);
        if let Some(token) = token {
            self.change(cx, |b| b.toggle_comment(token));
        }
    }

    fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.change_one(cx, |b| b.move_lines(true));
    }

    fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.change_one(cx, |b| b.move_lines(false));
    }

    fn copy_up(&mut self, _: &CopyUp, _: &mut Window, cx: &mut Context<Self>) {
        self.change_one(cx, |b| b.duplicate_lines(true));
    }

    fn copy_down(&mut self, _: &CopyDown, _: &mut Window, cx: &mut Context<Self>) {
        self.change_one(cx, |b| b.duplicate_lines(false));
    }

    fn delete_line(&mut self, _: &DeleteLine, _: &mut Window, cx: &mut Context<Self>) {
        self.change_one(cx, Buffer::delete_lines);
    }

    /// Whole lines: with several carets two of them may be on the same one.
    fn change_one(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Buffer)) {
        if self.editable() && !self.grid_shown() {
            self.buffer.one_caret();
            edit(&mut self.buffer);
            self.edited(cx);
        }
    }

    fn add_next(&mut self, _: &AddNext, _: &mut Window, cx: &mut Context<Self>) {
        if self.editable() && !self.grid_shown() {
            self.buffer.add_next();
            self.follow = true;
            self.unfold_caret();
            cx.notify();
        }
    }

    fn caret_up(&mut self, _: &CaretUp, window: &mut Window, cx: &mut Context<Self>) {
        self.add_row_caret(-1, window, cx);
    }

    fn caret_down(&mut self, _: &CaretDown, window: &mut Window, cx: &mut Context<Self>) {
        self.add_row_caret(1, window, cx);
    }

    fn add_row_caret(&mut self, rows: isize, window: &Window, cx: &mut Context<Self>) {
        if !self.editable() || self.grid_shown() {
            return;
        }
        self.relayout(window, cx);
        self.goal = None;
        if let Some(&at) = self.vertical(rows, window).last() {
            self.buffer.add_caret(at..at);
            self.follow = true;
            cx.notify();
        }
    }

    fn toggle_fold(&mut self, _: &ToggleFold, _: &mut Window, cx: &mut Context<Self>) {
        let here = self.line_of(self.buffer.caret());
        // The block the caret is in, when its line opens none.
        let head = (0..=here)
            .rev()
            .find(|&l| self.layout.ends.get(l).is_some_and(|&e| e >= here && e > 0));
        if let Some(head) = head {
            self.fold(head, cx);
        }
    }

    fn fold(&mut self, line: usize, cx: &mut Context<Self>) {
        match self.folds.binary_search(&line) {
            Ok(i) => {
                self.folds.remove(i);
            }
            Err(i) => {
                let Some(&end) = self.layout.ends.get(line).filter(|&&e| e > 0) else {
                    return;
                };
                self.folds.insert(i, line);
                let caret = self.line_of(self.buffer.caret());
                if (line + 1..=end).contains(&caret) {
                    let at = self.layout.lines[line].end;
                    self.buffer.one_caret();
                    self.buffer.move_to(at, false);
                }
            }
        }
        cx.notify();
    }

    fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.editable() && self.buffer.undo(redo) {
            self.edited(cx);
        }
    }

    /// All the text written another way, as one undo step.
    fn rewrite(&mut self, new: Option<String>, cx: &mut Context<Self>) {
        if let Some(new) = new.filter(|new| new != self.buffer.text() && self.editable()) {
            self.buffer.one_caret();
            let all = 0..self.buffer.text().len();
            self.buffer.replace(all, &new);
            self.buffer.move_to(0, false);
            self.edited(cx);
        }
    }

    fn format_json(&mut self, cx: &mut Context<Self>) {
        self.rewrite(pretty_json(self.buffer.text()), cx);
    }

    fn compact_json(&mut self, cx: &mut Context<Self>) {
        self.rewrite(compact_json(self.buffer.text()), cx);
    }

    /// `mark` around the selection, or taken off when it is already there.
    fn wrap_selection(&mut self, mark: &str, cx: &mut Context<Self>) {
        let at = self.buffer.selection();
        let text = self.buffer.text();
        let around = text[..at.start].ends_with(mark) && text[at.end..].starts_with(mark);
        let inner = &text[at.clone()];
        let (range, new, from) = if around {
            // The marks are out of sight, beside the selection.
            let range = at.start - mark.len()..at.end + mark.len();
            (range.clone(), inner.to_owned(), range.start)
        } else if inner.len() >= 2 * mark.len() && inner.starts_with(mark) && inner.ends_with(mark)
        {
            let bare = inner[mark.len()..inner.len() - mark.len()].to_owned();
            (at.clone(), bare, at.start)
        } else {
            (
                at.clone(),
                format!("{mark}{inner}{mark}"),
                at.start + mark.len(),
            )
        };
        let len = if from == range.start {
            new.len()
        } else {
            new.len() - 2 * mark.len()
        };
        self.buffer.replace(range, &new);
        self.buffer.select(from..from + len);
        self.edited(cx);
    }

    /// `[selection](url)`, with the url selected to type it.
    fn link_selection(&mut self, cx: &mut Context<Self>) {
        let at = self.buffer.selection();
        let new = format!("[{}](url)", self.buffer.selected());
        self.buffer.replace(at.clone(), &new);
        let end = at.start + new.len();
        self.buffer.select(end - 4..end - 1);
        self.edited(cx);
    }

    /// `prefix` at the start of each line the selection touches, or taken off when they all
    /// have it.
    fn prefix_lines(&mut self, prefix: &str, cx: &mut Context<Self>) {
        let sel = self.buffer.selection();
        let lines: Vec<_> = self
            .buffer
            .lines()
            .into_iter()
            .filter(|l| l.end >= sel.start && l.start <= sel.end)
            .collect();
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return;
        };
        let span = first.start..last.end;
        let text = self.buffer.text();
        let all_have = lines.iter().all(|l| text[l.clone()].starts_with(prefix));
        let new = lines
            .iter()
            .map(|l| {
                let line = &text[l.clone()];
                if all_have {
                    line[prefix.len()..].to_owned()
                } else {
                    format!("{prefix}{line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.buffer.replace(span.clone(), &new);
        self.buffer.select(span.start..span.start + new.len());
        self.edited(cx);
    }

    /// Ticks or unticks the task whose mark is at `range`.
    fn tick(&mut self, range: &Range<usize>, cx: &mut Context<Self>) {
        let mark = &self.buffer.text()[range.clone()];
        let Some(at) = mark.find('[').map(|i| range.start + i + 1) else {
            return;
        };
        let new = if mark.contains("[ ]") { "x" } else { " " };
        let (caret, used) = (self.buffer.caret(), self.used);
        self.buffer.one_caret();
        self.buffer.replace(at..at + 1, new);
        self.buffer.move_to(caret, false);
        self.edited(cx);
        (self.follow, self.used) = (false, used);
    }

    /// Ctrl+click: the link there, if there is one.
    fn follow_link(&mut self, at: usize, cx: &mut Context<Self>) -> bool {
        let range = self.layout.lines[self.line_of(at)].clone();
        let line = &self.buffer.text()[range.clone()];
        let at = at - range.start;
        let url = if self.family == Family::Markdown {
            markdown::link_at(line, at).map(str::to_owned)
        } else {
            web_addresses(line)
                .into_iter()
                .find(|r| r.contains(&at))
                .map(|r| line[r].to_owned())
        };
        let Some(url) = url else { return false };
        let lower = url.to_ascii_lowercase();
        if ["https://", "http://", "mailto:"]
            .iter()
            .any(|p| lower.starts_with(p))
        {
            crate::workspace::update_page::open_url(&url, cx);
            return true;
        }
        // Another document beside this one; a note's link leaves its extension out.
        let name = url.split('#').next().unwrap_or(&url).replace("%20", " ");
        if let Some(place) = &self.packed_at {
            // Whether it is there shows on opening it: the archive isn't read here.
            let mut file = place.with_file_name(&name);
            if file.extension().is_none() {
                file.set_extension("md");
            }
            if super::can_edit(&file) {
                cx.emit(OpenFile(file));
            }
            return true;
        }
        let file = self
            .path
            .parent()
            .map(|dir| [dir.join(&name), dir.join(format!("{name}.md"))])
            .into_iter()
            .flatten()
            .find(|p| p.is_file() && super::can_edit(p));
        if let Some(file) = file {
            cx.emit(OpenFile(file));
        }
        true
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.notify();
        if self.grid_shown() {
            self.grid_press(event, window, cx);
            return;
        }
        if event.position.x > self.bounds.right() - px(BAR_W)
            && let Some((top, length)) = self.thumb()
        {
            let y = f32::from(event.position.y - self.bounds.top());
            let held = if (top..top + length).contains(&y) {
                y - top
            } else {
                length / 2.
            };
            self.bar = Some(held);
            self.scroll_to_thumb(y - held);
            return;
        }
        if let Some(line) = self.fold_at(event.position) {
            self.fold(line, cx);
            return;
        }
        match self.act_at(event.position) {
            Some((Act::Check, range)) if self.editable() => {
                self.tick(&range, cx);
                return;
            }
            Some((Act::Unfold, range)) => {
                self.fold(self.line_of(range.start), cx);
                return;
            }
            _ => {}
        }
        let at = self.offset_at(event.position);
        if event.modifiers.control && self.follow_link(at, cx) {
            return;
        }
        self.used = true;
        self.dragging = true;
        self.goal = None;
        if event.modifiers.alt && self.editable() {
            self.buffer.add_caret(at..at);
            return;
        }
        self.buffer.one_caret();
        match event.click_count {
            1 => self.buffer.move_to(at, event.modifiers.shift),
            2 => {
                let word = self.buffer.word_around(at);
                self.buffer.select(word);
            }
            _ => {
                let line = self.layout.lines[self.line_of(at)].clone();
                let end = (line.end + 1).min(self.buffer.text().len());
                self.buffer.select(line.start..end);
            }
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            if self.dragging || self.bar.is_some() {
                self.released(cx);
            }
            return;
        }
        if let Some(held) = self.bar {
            self.scroll_to_thumb(f32::from(event.position.y - self.bounds.top()) - held);
            cx.notify();
        } else if self.dragging {
            self.buffer.move_to(self.offset_at(event.position), true);
            self.follow = true;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.released(cx);
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        self.dragging = false;
        self.bar = None;
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(self.sizes.row));
        let (x, y) = if event.modifiers.shift && delta.x == px(0.) {
            (delta.y, px(0.))
        } else {
            (delta.x, delta.y)
        };
        if self.grid_shown() {
            self.grid_scroll(x, y);
        } else {
            self.scroll_by(x, y);
        }
        // Scrolled back by hand: the log's end is let go.
        if self.family == Family::Log && y > px(0.) {
            self.tail = false;
        }
        cx.notify();
    }

    fn byte_at(&self, at: usize) -> usize {
        let mut units = 0;
        for (i, c) in self.buffer.text().char_indices() {
            if units >= at {
                return i;
            }
            units += c.len_utf16();
        }
        self.buffer.text().len()
    }

    fn to_utf16(&self, range: Range<usize>) -> Range<usize> {
        let units = |to: usize| self.buffer.text()[..to].encode_utf16().count();
        units(range.start)..units(range.end)
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.remember();
    }
}

/// Typed text, dead keys (á, ñ) included, comes in here.
// shortcut: no underlined IME composition (CJK input); add marked ranges if needed.
impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.byte_at(range.start)..self.byte_at(range.end);
        Some(self.buffer.text()[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.to_utf16(self.buffer.selection()),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable() {
            return;
        }
        if self.grid_shown() {
            self.edit_cell(Some(text), window, cx);
            return;
        }
        if let Some(range) = range {
            let range = self.byte_at(range.start)..self.byte_at(range.end);
            self.buffer.one_caret();
            self.buffer.replace(range, text);
        } else {
            let pairs = self.family.code();
            self.buffer.each(|b| {
                if !(pairs && b.type_pair(text)) {
                    b.insert(text);
                }
            });
        }
        self.edited(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.offset_at(position);
        Some(self.to_utf16(at..at).start)
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
