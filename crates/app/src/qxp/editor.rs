//! The text editor a tab shows (F4 on a file). Long lines wrap; only the rows on screen are
//! shaped. Unsaved text is kept as a draft, so closing the tab or the app loses nothing.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, ScrollEvent, ShapedLine, TextRun, UTF16Selection, Window, canvas, div, fill, point,
    prelude::*, px, size,
};

use rust_i18n::t;

use super::buffer::{Buffer, Format, open_bytes, pretty_json};
use super::highlight::{Highlighter, Kind, line_comment, syntax_for};
use super::markdown;
use crate::assets::Icon;
use crate::components::{IconButton, field};
use crate::qxp::setting;
use crate::settings::{QxpOnClose, QxpTextSize};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::workspace::TooltipBelowExt as _;

// shortcut: the whole text is in memory and copied on each edit; raise with a rope if needed.
const MAX_BYTES: u64 = 2 << 20;
const PAD: f32 = 12.;
/// Height of the selection's tools.
const TOOLS_H: f32 = 34.;
/// Room kept for their width, so they stay inside the window.
const TOOLS_W: f32 = 240.;

gpui::actions!(
    qxp_editor,
    [Find, FindNext, FindPrevious, Comment, Indent, Outdent]
);

/// One row of the laid out text: a line, or the part of a long one that fits the width.
struct Row {
    line: usize,
    range: Range<usize>,
    /// Where the row's line starts.
    line_start: usize,
    /// The line's last row.
    last: bool,
}

/// A row as painted: for finding what a click is on.
struct Shown {
    range: Range<usize>,
    line_start: usize,
    last: bool,
    layout: ShapedLine,
    /// How far into the line's layout the row starts.
    x0: Pixels,
}

pub(crate) struct Editor {
    pub(crate) path: PathBuf,
    focus: FocusHandle,
    buffer: Buffer,
    /// `None`: the file couldn't be opened and there is nothing to edit.
    format: Option<Format>,
    /// The file's bytes as last read or written: what tells unsaved changes and outside ones.
    disk: Vec<u8>,
    status: String,
    /// A minified file as it was laid out for reading: not a change until edited.
    clean: Option<String>,
    /// A save found the file changed by someone else; the next one overwrites it.
    overwrite: bool,
    /// The pending automatic save; a new edit replaces it.
    autosave: Option<gpui::Task<()>>,
    /// Width of the line numbers' column, as painted last.
    gutter: Pixels,
    /// `None` for plain text.
    highlight: Option<Highlighter>,
    /// The search box while it is open.
    find: Option<(Entity<TextInput>, gpui::Subscription)>,
    scroll: Point<Pixels>,
    /// The next frame scrolls to the caret.
    follow: bool,
    /// The rows painted last: the first one's index, then each with its layout.
    shown: (usize, Vec<Shown>),
    /// The text laid out in rows that fit the width (a long line wraps over several).
    rows: Vec<Row>,
    /// Characters that fit a row, as painted last.
    cols: usize,
    /// A Markdown file: shown as it reads, with the selection's text tools.
    markdown: bool,
    /// Where the selection's tools go, as painted last.
    tools_at: Option<Point<Pixels>>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
}

fn draft_path(file: &Path) -> Option<PathBuf> {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hash = DefaultHasher::new();
    file.to_string_lossy().to_lowercase().hash(&mut hash);
    // Tests leave the user's drafts alone.
    let dir = if cfg!(test) {
        std::env::temp_dir().into_os_string()
    } else {
        std::env::var_os("LOCALAPPDATA")?
    };
    Some(
        PathBuf::from(dir)
            .join("Qxp")
            .join("drafts")
            .join(format!("{:016x}.txt", hash.finish())),
    )
}

fn read(path: &Path) -> Result<(Vec<u8>, String, Format), String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(t!("qxp.editor.too_big").into_owned());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (text, format) =
        open_bytes(&bytes).ok_or_else(|| t!("qxp.editor.not_text").into_owned())?;
    Ok((bytes, text, format))
}

impl Editor {
    pub(crate) fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            focus: cx.focus_handle(),
            buffer: Buffer::new(String::new()),
            format: None,
            disk: Vec::new(),
            status: String::new(),
            clean: None,
            overwrite: false,
            autosave: None,
            gutter: px(0.),
            highlight: None,
            find: None,
            scroll: Point::default(),
            follow: false,
            shown: (0, Vec::new()),
            rows: Vec::new(),
            cols: 80,
            markdown: false,
            tools_at: None,
            bounds: Bounds::default(),
            line_height: px(20.),
            path,
        };
        match read(&this.path) {
            Ok((bytes, mut text, format)) => {
                this.disk = bytes;
                this.format = Some(format);
                if let Some(draft) =
                    draft_path(&this.path).and_then(|p| std::fs::read_to_string(p).ok())
                    && draft != text
                {
                    text = draft;
                    this.status = t!("qxp.editor.draft_restored").into_owned();
                } else if this.is_json()
                    && text.len() > 120
                    && text.lines().count() <= 2
                    && let Some(pretty) = pretty_json(&text)
                {
                    this.clean = Some(pretty.clone());
                    text = pretty;
                }
                this.markdown = ["md", "markdown"].iter().any(|e| {
                    this.path
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case(e))
                });
                this.highlight =
                    syntax_for(&this.path, text.lines().next().unwrap_or("")).map(Highlighter::new);
                this.buffer = Buffer::new(text);
                this.schedule_save(cx);
            }
            Err(err) => this.status = err,
        }
        this
    }

    /// With "save automatically", a second after the last edit.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.autosave =
            (self.dirty() && setting(cx, |s| s.qxp_on_close) == QxpOnClose::Save).then(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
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

    /// "Don't save": the draft goes, so the file opens as it is on disk.
    pub(crate) fn discard(&mut self) {
        self.autosave = None;
        self.format = None;
        if let Some(draft) = draft_path(&self.path)
            && let Err(err) = std::fs::remove_file(draft)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("editor draft not removed: {err}");
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.clean.as_deref() != Some(self.buffer.text())
            && self
                .format
                .is_some_and(|f| f.encode(self.buffer.text()) != self.disk)
    }

    fn is_json(&self) -> bool {
        self.path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    }

    /// What the name's line says after the name: the encoding and what is going on.
    pub(crate) fn note(&self) -> String {
        let format = self.format.map_or("", |f| f.encoding.label());
        let unsaved = self.dirty().then(|| t!("qxp.editor.unsaved").into_owned());
        [Some(format.to_owned()), unsaved, Some(self.status.clone())]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ")
    }

    /// After any edit: keeps the draft in step with the text.
    fn edited(&mut self, cx: &mut Context<Self>) {
        self.status.clear();
        self.follow = true;
        if let Some(at) = self.buffer.take_changed()
            && let Some(highlight) = &mut self.highlight
        {
            let head = &self.buffer.text().as_bytes()[..at.min(self.buffer.text().len())];
            highlight.invalidate(head.split(|&b| b == b'\n').count() - 1);
        }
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
            if let Err(err) = done {
                self.status = t!("qxp.editor.draft_failed", error = err).into_owned();
            }
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub(crate) fn save(&mut self, cx: &mut Context<Self>) {
        let Some(format) = self.format else { return };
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
                    self.clean = None;
                    self.overwrite = false;
                    self.edited(cx);
                    self.status = t!("qxp.editor.saved").into_owned();
                }
                Err(err) => self.status = t!("qxp.editor.save_failed", error = err).into_owned(),
            }
        }
        cx.notify();
    }

    /// Lays the text out in rows of `self.cols` characters, wrapping at a space when there is one.
    // shortcut: columns, so a wide (CJK) character counts as one; measure the text if it matters.
    fn relayout(&mut self) {
        let text = self.buffer.text();
        let cols = self.cols.max(1);
        let mut rows = Vec::new();
        for (line, range) in self.buffer.lines().into_iter().enumerate() {
            let first = range.start;
            let (mut start, mut col, mut space) = (first, 0, None);
            for (i, c) in text[range.clone()].char_indices() {
                let at = first + i;
                if col == cols {
                    let cut = space.filter(|&p| p > start).unwrap_or(at);
                    rows.push(Row {
                        line,
                        range: start..cut,
                        line_start: first,
                        last: false,
                    });
                    start = cut;
                    col = text[cut..at].chars().count();
                    space = None;
                }
                if c == ' ' {
                    space = Some(at + 1);
                }
                col += 1;
            }
            rows.push(Row {
                line,
                range: start..range.end,
                line_start: first,
                last: true,
            });
        }
        self.rows = rows;
    }

    fn row_of(&self, at: usize) -> usize {
        self.rows
            .partition_point(|r| r.range.start <= at)
            .saturating_sub(1)
    }

    /// Where the row's caret can be at most: its end, or before the break on a wrapped one.
    fn row_end(&self, row: &Row) -> usize {
        if row.last {
            row.range.end
        } else {
            self.buffer.prev(row.range.end)
        }
    }

    /// The caret `rows` rows up (negative) or down, at about the same column.
    fn vertical(&self, rows: isize) -> usize {
        let caret = self.buffer.caret();
        let here = &self.rows[self.row_of(caret)];
        let column = self.buffer.text()[here.range.start..caret].chars().count();
        let to = &self.rows[self
            .row_of(caret)
            .saturating_add_signed(rows)
            .min(self.rows.len() - 1)];
        let text = &self.buffer.text()[to.range.clone()];
        let at = to.range.start
            + text
                .char_indices()
                .nth(column)
                .map_or(text.len(), |(i, _)| i);
        at.min(self.row_end(to))
    }

    #[expect(clippy::too_many_lines, reason = "one short arm for each key")]
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let (ctrl, shift) = (key.modifiers.control, key.modifiers.shift);
        // AltGr is Ctrl+Alt: it types characters.
        if key.modifiers.alt || self.format.is_none() {
            return;
        }
        self.relayout();
        let (home, end) = {
            let row = &self.rows[self.row_of(self.buffer.caret())];
            (row.range.start, self.row_end(row))
        };
        let b = &mut self.buffer;
        let caret = b.caret();
        let selection = b.selection();
        let page = (self.bounds.size.height / self.line_height) as isize;
        let mut edit = false;
        let move_to = match key.key.as_str() {
            "left" if ctrl => Some(b.word_left(caret)),
            "right" if ctrl => Some(b.word_right(caret)),
            "left" if !shift && !selection.is_empty() => Some(selection.start),
            "right" if !shift && !selection.is_empty() => Some(selection.end),
            "left" => Some(b.prev(caret)),
            "right" => Some(b.next(caret)),
            "home" if ctrl => Some(0),
            "end" if ctrl => Some(b.text().len()),
            "home" => Some(home),
            "end" => Some(end),
            "up" => Some(self.vertical(-1)),
            "down" => Some(self.vertical(1)),
            "pageup" if !ctrl => Some(self.vertical(-page)),
            "pagedown" if !ctrl => Some(self.vertical(page)),
            "backspace" | "delete" => {
                let range = if key.key == "backspace" && !ctrl && b.between_pair() {
                    caret - 1..caret + 1
                } else if !selection.is_empty() {
                    selection
                } else if key.key == "delete" {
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
                edit = true;
                None
            }
            "enter" if !ctrl => {
                b.new_line();
                edit = true;
                None
            }
            "a" if ctrl => {
                b.select(0..b.text().len());
                None
            }
            "c" | "x" if ctrl => {
                if !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(b.selected().to_owned()));
                    if key.key == "x" {
                        b.insert("");
                        edit = true;
                    }
                }
                None
            }
            "v" if ctrl => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    b.insert(&text.replace("\r\n", "\n"));
                    edit = true;
                }
                None
            }
            "z" if ctrl => {
                edit = b.undo(shift);
                None
            }
            "y" if ctrl => {
                edit = b.undo(true);
                None
            }
            "s" if ctrl && !shift => {
                self.save(cx);
                None
            }
            // Typed characters arrive through the input handler; other shortcuts go on.
            _ => return,
        };
        if let Some(to) = move_to {
            self.buffer.move_to(to, shift);
            self.follow = true;
        }
        if edit {
            self.edited(cx);
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        if self.format.is_none() {
            return;
        }
        if self.buffer.selected().contains('\n') {
            self.buffer.indent(false);
        } else {
            self.buffer.insert("\t");
        }
        self.edited(cx);
    }

    fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if self.format.is_some() {
            self.buffer.indent(true);
            self.edited(cx);
        }
    }

    fn comment(&mut self, _: &Comment, _: &mut Window, cx: &mut Context<Self>) {
        let token = self
            .highlight
            .as_ref()
            .and_then(|h| line_comment(&h.syntax.name));
        if let Some(token) = token.filter(|_| self.format.is_some()) {
            self.buffer.toggle_comment(token);
            self.edited(cx);
        }
    }

    fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buffer.selected();
        let selected = (!selected.contains('\n')).then(|| selected.to_owned());
        let input = if let Some((input, _)) = &self.find {
            input.clone()
        } else {
            let input = cx.new(|cx| TextInput::new(t!("qxp.editor.find").into_owned(), cx));
            let events = cx.subscribe_in(&input, window, Self::on_find);
            self.find = Some((input.clone(), events));
            input
        };
        input.update(cx, |input, cx| {
            if let Some(selected) = selected.filter(|s| !s.is_empty()) {
                input.set_text(selected, cx);
            }
            input.select_all_text(cx);
        });
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn on_find(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // What is typed is looked for from where the last match starts.
            InputEvent::Changed => self.search(self.buffer.selection().start, false, cx),
            InputEvent::Confirm => self.search(self.buffer.selection().end, false, cx),
            InputEvent::Cancel => {
                self.find = None;
                window.focus(&self.focus, cx);
                cx.notify();
            }
        }
    }

    fn search(&mut self, from: usize, back: bool, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.find else { return };
        if let Some(found) = self.buffer.find(input.read(cx).text(), from, back) {
            self.buffer.select(found);
            self.follow = true;
        }
        cx.notify();
    }

    fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.search(self.buffer.selection().end, false, cx);
    }

    fn find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.search(self.buffer.selection().start, true, cx);
    }

    fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.buffer.undo(redo) {
            self.edited(cx);
        }
    }

    fn format_json(&mut self, cx: &mut Context<Self>) {
        if let Some(pretty) = pretty_json(self.buffer.text())
            && pretty != self.buffer.text()
        {
            let all = 0..self.buffer.text().len();
            self.buffer.replace(all, &pretty);
            self.buffer.move_to(0, false);
            self.edited(cx);
        }
    }

    /// `mark` around the selection, or taken off when it is already there.
    fn wrap_selection(&mut self, mark: &str, cx: &mut Context<Self>) {
        let at = self.buffer.selection();
        let text = self.buffer.selected().to_owned();
        let new = if text.len() >= 2 * mark.len() && text.starts_with(mark) && text.ends_with(mark)
        {
            text[mark.len()..text.len() - mark.len()].to_owned()
        } else {
            format!("{mark}{text}{mark}")
        };
        self.buffer.replace(at.clone(), &new);
        self.buffer.select(at.start..at.start + new.len());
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

    /// `prefix` at the start of each line the selection touches, or taken off when they all have it.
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

    /// The tools over a selected text: bold, italic, code, heading, list and link.
    fn render_selection_tools(at: Point<Pixels>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let button = |id: &'static str,
                      label: &'static str,
                      look: fn(gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div>,
                      run: fn(&mut Self, &mut Context<Self>)| {
            look(div().id(id))
                .w(px(30.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::r_4())
                .cursor_pointer()
                .hover(|s| s.bg(theme::wash_strong()))
                .child(label)
                // Pressed, not clicked: the editor keeps its selection and its focus.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        run(this, cx);
                    }),
                )
        };
        div()
            .absolute()
            .left(at.x)
            .top(at.y)
            .h(px(TOOLS_H))
            .px(theme::s_4())
            .flex()
            .items_center()
            .gap(theme::s_2())
            .rounded(theme::r_8())
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line())
            .shadow(theme::elev_2())
            .text_color(theme::text())
            .child(button(
                "qxp-b",
                "B",
                |d| d.font_weight(gpui::FontWeight::BOLD),
                |e, cx| e.wrap_selection("**", cx),
            ))
            .child(button("qxp-i", "I", gpui::Styled::italic, |e, cx| {
                e.wrap_selection("*", cx);
            }))
            .child(button("qxp-s", "S", gpui::Styled::line_through, |e, cx| {
                e.wrap_selection("~~", cx);
            }))
            .child(button(
                "qxp-c",
                "</>",
                |d| d.text_size(theme::fs_12()),
                |e, cx| e.wrap_selection("`", cx),
            ))
            .child(button(
                "qxp-h",
                "H",
                |d| d.font_weight(theme::FW_STRONG),
                |e, cx| e.prefix_lines("## ", cx),
            ))
            .child(button(
                "qxp-l",
                "\u{2022}",
                |d| d,
                |e, cx| e.prefix_lines("- ", cx),
            ))
            .child(button("qxp-k", "\u{1f517}", |d| d, Self::link_selection))
            .into_any_element()
    }

    /// One button of the bar, with its name as a tooltip.
    fn tool(
        id: &'static str,
        icon: Icon,
        label: String,
        lit: bool,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        IconButton::new(id, icon, label.clone())
            .selected(lit)
            .into_div()
            .tooltip_below(label)
            .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
    }

    /// The file's tools, at the end of the pane row where a folder has its own (the path bar,
    /// with the file as its last piece, is the folder's: `Explorer::render_editor_path_row`).
    pub(crate) fn render_tools(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let numbers = setting(cx, |s| s.qxp_line_numbers);
        let search = self.find.as_ref().map(|(input, _)| {
            div()
                .w(theme::scaled_px(200.))
                .child(field(input, window, cx))
        });
        let note = self.note();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .child(
                div()
                    .max_w(theme::scaled_px(180.))
                    .truncate()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(note),
            )
            .children(search)
            .child(Self::tool(
                "qxp-find",
                Icon::Search,
                t!("qxp.editor.find").into_owned(),
                self.find.is_some(),
                cx,
                |this, window, cx| {
                    if this.find.take().is_some() {
                        window.focus(&this.focus, cx);
                        cx.notify();
                    } else {
                        this.open_find(&Find, window, cx);
                    }
                },
            ))
            .child(Self::tool(
                "qxp-save",
                Icon::Check,
                t!("qxp.unsaved.save").into_owned(),
                false,
                cx,
                |this, _, cx| this.save(cx),
            ))
            .child(Self::tool(
                "qxp-undo",
                Icon::Undo,
                t!("menu.undo").into_owned(),
                false,
                cx,
                |this, _, cx| this.undo(false, cx),
            ))
            .child(Self::tool(
                "qxp-redo",
                Icon::Redo,
                t!("qxp.editor.redo").into_owned(),
                false,
                cx,
                |this, _, cx| this.undo(true, cx),
            ))
            .children(self.is_json().then(|| {
                Self::tool(
                    "qxp-format",
                    Icon::Density,
                    t!("qxp.editor.format").into_owned(),
                    false,
                    cx,
                    |this, _, cx| this.format_json(cx),
                )
            }))
            .child(Self::tool(
                "qxp-numbers",
                Icon::ViewList,
                t!("qxp.settings.line_numbers").into_owned(),
                numbers,
                cx,
                |_, _, cx| {
                    crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
                        s.update(|st| st.qxp_line_numbers = !st.qxp_line_numbers, cx);
                    });
                    cx.notify();
                },
            ))
            .into_any_element()
    }

    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let (first, rows) = &self.shown;
        let row = ((position.y - self.bounds.top() + self.scroll.y) / self.line_height).max(0.);
        let row = (row as usize)
            .saturating_sub(*first)
            .min(rows.len().saturating_sub(1));
        rows.get(row).map_or(0, |r| {
            let x = position.x - self.bounds.left() - self.gutter - px(PAD) + r.x0;
            let at = r.line_start + r.layout.closest_index_for_x(x);
            let end = if r.last {
                r.range.end
            } else {
                self.buffer.prev(r.range.end)
            };
            at.clamp(r.range.start, end)
        })
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let at = self.offset_at(event.position);
        if event.click_count == 2 {
            let start = self.buffer.word_left(self.buffer.next(at));
            self.buffer.select(start..self.buffer.word_right(start));
        } else {
            self.buffer.move_to(at, event.modifiers.shift);
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button == Some(MouseButton::Left) {
            self.buffer.move_to(self.offset_at(event.position), true);
            self.follow = true;
            cx.notify();
        }
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(self.line_height);
        let height = self.line_height * self.rows.len() as f32;
        self.scroll.y = (self.scroll.y - delta.y)
            .min(height - self.line_height)
            .max(px(0.));
        cx.notify();
    }

    /// Lays out and paints the rows on screen, the selection and the caret.
    #[expect(clippy::too_many_lines, reason = "one pass over the visible rows")]
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        let style = window.text_style();
        let scale = match setting(cx, |s| s.qxp_text_size) {
            QxpTextSize::Small => 0.85,
            QxpTextSize::Medium => 1.,
            QxpTextSize::Large => 1.25,
        };
        let font_size = style.font_size.to_pixels(window.rem_size()) * scale;
        let height = window.line_height() * scale;
        self.bounds = bounds;
        self.line_height = height;
        let shape_text = |text: String, window: &mut Window| {
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: theme::text_muted().into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text.into(), font_size, &[run], None)
        };
        let number = |n: usize, window: &mut Window| shape_text(n.to_string(), window);
        self.gutter = if setting(cx, |s| s.qxp_line_numbers) {
            number(self.buffer.lines().len(), window).width + px(PAD)
        } else {
            px(0.)
        };
        let gutter = self.gutter;
        // Monospace: the width of a character gives the columns that fit.
        let sample = "Esto es un párrafo muy largo escrito en una sola línea mWi0.";
        let cell = (shape_text(sample.to_owned(), window).width / sample.chars().count() as f32)
            .max(px(1.));
        let room = bounds.size.width - gutter - px(PAD * 2.);
        self.cols = ((room / cell) as usize).max(8);
        self.relayout();
        self.scroll.x = px(0.);
        let all = self.buffer.lines();
        let markdown = self.markdown;
        let mut highlight = self.highlight.take();
        let mut shape = |row: usize, window: &mut Window| {
            let range = all[row].clone();
            let spans = highlight
                .as_mut()
                .filter(|_| !markdown)
                .map_or(&[][..], |h| h.spans(self.buffer.text(), &all, row));
            let text = self.buffer.text()[range].replace(['\t', '\r'], " ");
            if markdown {
                let runs: Vec<TextRun> = markdown::looks(&text)
                    .into_iter()
                    .map(|(span, look)| TextRun {
                        len: span.len(),
                        font: gpui::Font {
                            weight: if look.bold {
                                gpui::FontWeight::BOLD
                            } else {
                                gpui::FontWeight::NORMAL
                            },
                            style: if look.italic {
                                gpui::FontStyle::Italic
                            } else {
                                gpui::FontStyle::Normal
                            },
                            ..style.font()
                        },
                        color: if look.dim {
                            theme::text_subtle().into()
                        } else if look.heading {
                            theme::signal().into()
                        } else if look.code {
                            Kind::Str.color()
                        } else {
                            style.color
                        },
                        background_color: look.code.then(|| theme::wash().into()),
                        underline: None,
                        strikethrough: None,
                    })
                    .collect();
                return window
                    .text_system()
                    .shape_line(text.into(), font_size, &runs, None);
            }
            let run = |len: usize, color: gpui::Hsla| TextRun {
                len,
                font: style.font(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let mut runs = Vec::new();
            let mut at = 0;
            for (span, kind) in spans {
                if span.start > at {
                    runs.push(run(span.start - at, style.color));
                }
                runs.push(run(span.len(), kind.color()));
                at = span.end;
            }
            if text.len() > at || runs.is_empty() {
                runs.push(run(text.len() - at, style.color));
            }
            window
                .text_system()
                .shape_line(text.into(), font_size, &runs, None)
        };
        let rows = std::mem::take(&mut self.rows);
        let caret = self.buffer.caret();
        let caret_row = rows
            .partition_point(|r| r.range.start <= caret)
            .saturating_sub(1);
        if self.follow {
            let top = height * caret_row as f32;
            self.scroll.y = self
                .scroll
                .y
                .min(top)
                .max(top + height - bounds.size.height)
                .max(px(0.));
            self.follow = false;
        }
        let first = ((self.scroll.y / height) as usize).min(rows.len() - 1);
        let last = (first + (bounds.size.height / height) as usize + 2).min(rows.len());
        let selection = self.buffer.selection();
        let focused = self.focus.is_focused(window);
        let bracket = self.buffer.matching_bracket();
        let mut shown = Vec::with_capacity(last - first);
        let mut layout: Option<(usize, ShapedLine)> = None;
        for (i, row) in rows[first..last].iter().enumerate() {
            let line = match &layout {
                Some((n, line)) if *n == row.line => line.clone(),
                _ => {
                    let line = shape(row.line, window);
                    layout = Some((row.line, line.clone()));
                    line
                }
            };
            let range = &row.range;
            let x0 = line.x_for_index(range.start - row.line_start);
            let at_x = |at: usize| line.x_for_index(at - row.line_start) - x0;
            let origin = point(
                bounds.left() + gutter + px(PAD),
                bounds.top() + height * (first + i) as f32 - self.scroll.y,
            );
            let start = selection.start.clamp(range.start, range.end);
            let end = selection.end.clamp(range.start, range.end);
            let past_end = row.last && selection.start <= range.end && selection.end > range.end;
            for at in bracket.into_iter().flat_map(|(a, b)| [a, b]) {
                if (range.start..range.end).contains(&at) {
                    let (from, to) = (at_x(at), at_x(at + 1));
                    window.paint_quad(fill(
                        Bounds::new(origin + point(from, px(0.)), size(to - from, height)),
                        theme::wash_strong(),
                    ));
                }
            }
            if start < end || past_end {
                let from = at_x(start);
                let to = at_x(end) + if past_end { px(6.) } else { px(0.) };
                window.paint_quad(fill(
                    Bounds::new(origin + point(from, px(0.)), size(to - from, height)),
                    theme::selection(),
                ));
            }
            // The whole line is painted, shifted to this row's part and cut to the row's end.
            let mask = gpui::ContentMask {
                bounds: Bounds::new(origin, size(at_x(range.end), height)),
            };
            window.with_content_mask(Some(mask), |window| {
                if let Err(err) = line.paint(
                    origin - point(x0, px(0.)),
                    height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                ) {
                    log::warn!("editor line: {err}");
                }
            });
            if focused && caret_row == first + i {
                window.paint_quad(fill(
                    Bounds::new(origin + point(at_x(caret), px(0.)), size(px(1.5), height)),
                    theme::text(),
                ));
            }
            shown.push(Shown {
                range: range.clone(),
                line_start: row.line_start,
                last: row.last,
                layout: line.clone(),
                x0,
            });
        }
        drop(shape);
        self.highlight = highlight;
        // Over the text, which the row's edge may leave under it.
        if gutter > px(0.) {
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin,
                    size(gutter + px(PAD / 2.), bounds.size.height),
                ),
                theme::paper(),
            ));
            for (i, row) in rows[first..last].iter().enumerate() {
                if row.range.start != row.line_start {
                    continue;
                }
                let n = number(row.line + 1, window);
                let origin = point(
                    bounds.left() + gutter - n.width,
                    bounds.top() + height * (first + i) as f32 - self.scroll.y,
                );
                if let Err(err) = n.paint(origin, height, gpui::TextAlign::Left, None, window, cx) {
                    log::warn!("editor line number: {err}");
                }
            }
        }
        // The selection's tools, under its last row (over its first when there is no room below).
        let tools_at = (self.markdown && !selection.is_empty())
            .then(|| {
                let row = |at: usize| rows.partition_point(|r| r.range.start <= at) - 1;
                let y = |r: usize| height * r as f32 - self.scroll.y;
                // A selection ending on a line's start does not reach into that line.
                let (from, to) = (row(selection.start), row(selection.end - 1));
                let below = y(to + 1);
                let above = y(from) - px(TOOLS_H);
                let y = if below >= px(0.) && below + px(TOOLS_H) <= bounds.size.height {
                    below
                } else if above >= px(0.) && above < bounds.size.height {
                    above
                } else {
                    return None;
                };
                let x = from
                    .checked_sub(first)
                    .and_then(|i| shown.get(i))
                    .map_or(px(0.), |s| {
                        s.layout.x_for_index(selection.start - s.line_start) - s.x0
                    });
                let left = gutter + px(PAD);
                Some(point(
                    (left + x).min(bounds.size.width - px(TOOLS_W)).max(left),
                    y,
                ))
            })
            .flatten();
        if self.tools_at != tools_at {
            self.tools_at = tools_at;
            window.on_next_frame(|window, _| window.refresh());
        }
        self.rows = rows;
        self.shown = (first, shown);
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
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.format.is_none() {
            return;
        }
        if range.is_some() || self.highlight.is_none() || !self.buffer.type_pair(text) {
            let range = range.map_or_else(
                || self.buffer.selection(),
                |r| self.byte_at(r.start)..self.byte_at(r.end),
            );
            self.buffer.replace(range, text);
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

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this: Entity<Self> = cx.entity();
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(theme::text())
            .child(
                div()
                    .id("qxp-editor")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .cursor_text()
                    .font_family(theme::mono_font())
                    .key_context("QxpEditor")
                    .track_focus(&self.focus)
                    .on_action(cx.listener(Self::indent))
                    .on_action(cx.listener(Self::outdent))
                    .on_action(cx.listener(Self::comment))
                    .on_action(cx.listener(Self::open_find))
                    .on_action(cx.listener(Self::find_next))
                    .on_action(cx.listener(Self::find_previous))
                    .on_key_down(cx.listener(Self::key))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_scroll(cx.listener(Self::wheel))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, cx| {
                                this.update(cx, |editor, cx| editor.paint(bounds, window, cx));
                            },
                        )
                        .size_full(),
                    )
                    .children(
                        self.tools_at
                            .filter(|_| self.markdown && !self.buffer.selection().is_empty())
                            .map(|at| Self::render_selection_tools(at, cx)),
                    ),
            )
    }
}
