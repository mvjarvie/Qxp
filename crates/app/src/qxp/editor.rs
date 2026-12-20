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

use super::buffer::{Buffer, Format, open_bytes};
use crate::theme;

// shortcut: the whole text is in memory and copied on each edit; raise with a rope if needed.
const MAX_BYTES: u64 = 2 << 20;
const PAD: f32 = 12.;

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
    let dir = std::env::var_os("LOCALAPPDATA")?;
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
        return Err("Solo se editan archivos de texto de hasta 2 MB.".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (text, format) = open_bytes(&bytes)
        .ok_or("No es un archivo de texto UTF-8 o UTF-16: no se abre para no dañarlo.")?;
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
                    this.status = "Cambios sin guardar recuperados (Ctrl+S guarda)".into();
                }
                this.buffer = Buffer::new(text);
            }
            Err(err) => this.status = err,
        }
        this
    }

    fn dirty(&self) -> bool {
        self.format
            .is_some_and(|f| f.encode(self.buffer.text()) != self.disk)
    }

    /// After any edit: keeps the draft in step with the text.
    fn edited(&mut self, cx: &mut Context<Self>) {
        self.status.clear();
        self.follow = true;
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
                self.status = format!("No se pudo guardar el borrador: {err}");
            }
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(format) = self.format else { return };
        let on_disk = std::fs::read(&self.path).ok();
        if on_disk.as_ref().is_some_and(|now| *now != self.disk) && !self.overwrite {
            self.overwrite = true;
            self.status = "El archivo cambió fuera de Qxp. Ctrl+S otra vez lo sobrescribe.".into();
        } else {
            let bytes = format.encode(self.buffer.text());
            match std::fs::write(&self.path, &bytes) {
                Ok(()) => {
                    self.disk = bytes;
                    self.overwrite = false;
                    self.edited(cx);
                    self.status = "Guardado".into();
                }
                Err(err) => self.status = format!("No se pudo guardar: {err}"),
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
                let range = if !selection.is_empty() {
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
                let indent: String = b.text()[line.start..caret]
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                b.insert(&format!("\n{indent}"));
                edit = true;
                None
            }
            "tab" if !ctrl && !shift => {
                b.insert("\t");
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

    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let (first, lines) = &self.shown;
        let row = ((position.y - self.bounds.top() + self.scroll.y) / self.line_height).max(0.);
        let row = (row as usize)
            .saturating_sub(*first)
            .min(lines.len().saturating_sub(1));
        lines.get(row).map_or(0, |(start, line)| {
            let x = position.x - self.bounds.left() - px(PAD) + self.scroll.x;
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
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let height = window.line_height();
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
        let shape = |range: Range<usize>, window: &mut Window| {
            let text = self.buffer.text()[range].replace(['\t', '\r'], " ");
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: style.color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text.into(), font_size, &[run], None)
        };
        if self.follow {
            let line = shape(all[caret_line].clone(), window);
            let x = line.x_for_index(caret - all[caret_line].start);
            let room = bounds.size.width - px(PAD * 2.);
            self.scroll.x = self.scroll.x.min(x).max(x - room).max(px(0.));
            self.follow = false;
        }
        let first = ((self.scroll.y / height) as usize).min(all.len() - 1);
        let last = (first + (bounds.size.height / height) as usize + 2).min(all.len());
        let selection = self.buffer.selection();
        let focused = self.focus.is_focused(window);
        let mut shown = Vec::with_capacity(last - first);
        for (row, range) in all[first..last].iter().enumerate() {
            let line = shape(range.clone(), window);
            let origin = point(
                bounds.left() + px(PAD) - self.scroll.x,
                bounds.top() + height * (first + row) as f32 - self.scroll.y,
            );
            let start = selection.start.clamp(range.start, range.end);
            let end = selection.end.clamp(range.start, range.end);
            let past_end = selection.start <= range.end && selection.end > range.end;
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
        let range = range.map_or_else(
            || self.buffer.selection(),
            |r| self.byte_at(r.start)..self.byte_at(r.end),
        );
        self.buffer.replace(range, text);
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
        let format = self.format.map_or("", |f| f.encoding.label());
        let dirty = if self.dirty() { "● sin guardar" } else { "" };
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
