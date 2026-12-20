//! The text editor a tab shows (F4 on a file). Lines are not wrapped; only those on screen are
//! laid out. Unsaved text is kept as a draft, so closing the tab or the app loses nothing.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, ScrollEvent, ShapedLine, TextRun, UTF16Selection, Window, canvas, div, fill, point,
    prelude::*, px, size,
};

use rust_i18n::t;

use super::buffer::{Buffer, Format, open_bytes};
use super::highlight::{Highlighter, line_comment, syntax_for};
use crate::components::field;
use crate::qxp::setting;
use crate::settings::{QxpOnClose, QxpTextSize};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

// shortcut: the whole text is in memory and copied on each edit; raise with a rope if needed.
const MAX_BYTES: u64 = 2 << 20;
const PAD: f32 = 12.;

gpui::actions!(
    qxp_editor,
    [Find, FindNext, FindPrevious, Comment, Indent, Outdent]
);

pub(crate) struct Editor {
    pub(crate) path: PathBuf,
    focus: FocusHandle,
    buffer: Buffer,
    /// `None`: the file couldn't be opened and there is nothing to edit.
    format: Option<Format>,
    /// The file's bytes as last read or written: what tells unsaved changes and outside ones.
    disk: Vec<u8>,
    status: String,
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
    /// The lines painted last: first line's index, then each line's start and layout.
    shown: (usize, Vec<(usize, ShapedLine)>),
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
            overwrite: false,
            autosave: None,
            gutter: px(0.),
            highlight: None,
            find: None,
            scroll: Point::default(),
            follow: false,
            shown: (0, Vec::new()),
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
                }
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
        self.format
            .is_some_and(|f| f.encode(self.buffer.text()) != self.disk)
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
                    self.overwrite = false;
                    self.edited(cx);
                    self.status = t!("qxp.editor.saved").into_owned();
                }
                Err(err) => self.status = t!("qxp.editor.save_failed", error = err).into_owned(),
            }
        }
        cx.notify();
    }

    /// The caret `lines` lines up (negative) or down, at about the same column.
    fn vertical(&self, lines: isize) -> usize {
        let all = self.buffer.lines();
        let caret = self.buffer.caret();
        let at = all.partition_point(|l| l.start <= caret).saturating_sub(1);
        let column = self.buffer.text()[all[at].start..caret].chars().count();
        let to = &all[at.saturating_add_signed(lines).min(all.len() - 1)];
        let text = &self.buffer.text()[to.clone()];
        to.start
            + text
                .char_indices()
                .nth(column)
                .map_or(text.len(), |(i, _)| i)
    }

    #[expect(clippy::too_many_lines, reason = "one short arm for each key")]
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let (ctrl, shift) = (key.modifiers.control, key.modifiers.shift);
        // AltGr is Ctrl+Alt: it types characters.
        if key.modifiers.alt || self.format.is_none() {
            return;
        }
        let b = &mut self.buffer;
        let caret = b.caret();
        let selection = b.selection();
        let line = b
            .lines()
            .into_iter()
            .find(|l| caret <= l.end)
            .unwrap_or(0..0);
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
            "home" => Some(line.start),
            "end" => Some(line.end),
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

    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let (first, lines) = &self.shown;
        let row = ((position.y - self.bounds.top() + self.scroll.y) / self.line_height).max(0.);
        let row = (row as usize)
            .saturating_sub(*first)
            .min(lines.len().saturating_sub(1));
        lines.get(row).map_or(0, |(start, line)| {
            let x = position.x - self.bounds.left() - self.gutter - px(PAD) + self.scroll.x;
            start + line.closest_index_for_x(x)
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
        let height = self.line_height * self.buffer.lines().len() as f32;
        self.scroll.x = (self.scroll.x - delta.x).max(px(0.));
        self.scroll.y = (self.scroll.y - delta.y)
            .min(height - self.line_height)
            .max(px(0.));
        cx.notify();
    }

    /// Lays out and paints the lines on screen, the selection and the caret.
    #[expect(clippy::too_many_lines, reason = "one pass over the visible lines")]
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
        let all = self.buffer.lines();
        let caret = self.buffer.caret();
        let caret_line = all.partition_point(|l| l.start <= caret).saturating_sub(1);
        if self.follow {
            let top = height * caret_line as f32;
            self.scroll.y = self
                .scroll
                .y
                .min(top)
                .max(top + height - bounds.size.height);
            self.scroll.y = self.scroll.y.max(px(0.));
        }
        let mut highlight = self.highlight.take();
        let mut shape = |row: usize, window: &mut Window| {
            let range = all[row].clone();
            let spans = highlight
                .as_mut()
                .map_or(&[][..], |h| h.spans(self.buffer.text(), &all, row));
            let text = self.buffer.text()[range].replace(['\t', '\r'], " ");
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
        let number = |n: usize, window: &mut Window| {
            let text = n.to_string();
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
        self.gutter = if setting(cx, |s| s.qxp_line_numbers) {
            number(all.len(), window).width + px(PAD)
        } else {
            px(0.)
        };
        let gutter = self.gutter;
        if self.follow {
            let line = shape(caret_line, window);
            let x = line.x_for_index(caret - all[caret_line].start);
            let room = bounds.size.width - gutter - px(PAD * 2.);
            self.scroll.x = self.scroll.x.min(x).max(x - room).max(px(0.));
            self.follow = false;
        }
        let first = ((self.scroll.y / height) as usize).min(all.len() - 1);
        let last = (first + (bounds.size.height / height) as usize + 2).min(all.len());
        let selection = self.buffer.selection();
        let focused = self.focus.is_focused(window);
        let bracket = self.buffer.matching_bracket();
        let mut shown = Vec::with_capacity(last - first);
        for (row, range) in all[first..last].iter().enumerate() {
            let line = shape(first + row, window);
            let origin = point(
                bounds.left() + gutter + px(PAD) - self.scroll.x,
                bounds.top() + height * (first + row) as f32 - self.scroll.y,
            );
            let start = selection.start.clamp(range.start, range.end);
            let end = selection.end.clamp(range.start, range.end);
            let past_end = selection.start <= range.end && selection.end > range.end;
            if caret_line == first + row && selection.is_empty() && focused {
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left(), origin.y),
                        size(bounds.size.width, height),
                    ),
                    theme::wash(),
                ));
            }
            for at in bracket.into_iter().flat_map(|(a, b)| [a, b]) {
                if (range.start..range.end).contains(&at) {
                    let from = line.x_for_index(at - range.start);
                    let to = line.x_for_index(at + 1 - range.start);
                    window.paint_quad(fill(
                        Bounds::new(origin + point(from, px(0.)), size(to - from, height)),
                        theme::wash_strong(),
                    ));
                }
            }
            if start < end || past_end {
                let from = line.x_for_index(start - range.start);
                let to =
                    line.x_for_index(end - range.start) + if past_end { px(6.) } else { px(0.) };
                window.paint_quad(fill(
                    Bounds::new(origin + point(from, px(0.)), size(to - from, height)),
                    theme::selection(),
                ));
            }
            if let Err(err) = line.paint(origin, height, gpui::TextAlign::Left, None, window, cx) {
                log::warn!("editor line: {err}");
            }
            if focused && caret_line == first + row {
                let x = line.x_for_index(caret - range.start);
                window.paint_quad(fill(
                    Bounds::new(origin + point(x, px(0.)), size(px(1.5), height)),
                    theme::text(),
                ));
            }
            shown.push((range.start, line));
        }
        drop(shape);
        self.highlight = highlight;
        // Over the text scrolled sideways under it.
        if gutter > px(0.) {
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin,
                    size(gutter + px(PAD / 2.), bounds.size.height),
                ),
                theme::paper(),
            ));
            for row in first..last {
                let n = number(row + 1, window);
                let origin = point(
                    bounds.left() + gutter - n.width,
                    bounds.top() + height * row as f32 - self.scroll.y,
                );
                if let Err(err) = n.paint(origin, height, gpui::TextAlign::Left, None, window, cx) {
                    log::warn!("editor line number: {err}");
                }
            }
        }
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this: Entity<Self> = cx.entity();
        let format = self.format.map_or("", |f| f.encoding.label());
        let dirty = if self.dirty() {
            t!("qxp.editor.unsaved").into_owned()
        } else {
            String::new()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(theme::text())
            .child(
                div()
                    .flex()
                    .gap(theme::s_8())
                    .p(theme::s_8())
                    .text_color(theme::text_muted())
                    .child(self.path.display().to_string())
                    .child(format)
                    .child(dirty)
                    .child(self.status.clone()),
            )
            .children(self.find.as_ref().map(|(input, _)| {
                div()
                    .flex_none()
                    .px(theme::s_8())
                    .pb(theme::s_4())
                    .child(field(input, window, cx))
            }))
            .child(
                div()
                    .id("qxp-editor")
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
                    ),
            )
    }
}
