//! A CSV or TSV file as a grid. Editing a cell changes only its bytes in the file; sorting
//! changes only the order the rows are shown in.

use std::ops::Range;

use gpui::{
    App, AppContext as _, Bounds, ClipboardItem, Context, Entity, Focusable as _, FontWeight,
    MouseDownEvent, Pixels, Point, TextAlign, Window, fill, point, px, size,
};

use super::super::family::Family;
use super::super::markdown::columns;
use super::bars::Seek;
use super::layout::plain_run;
use super::{BAR_W, Editor, PAD};
use crate::qxp::has_extension;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

/// Rows looked at to know how wide each column is.
const SAMPLE: usize = 500;
const NARROWEST: usize = 6;
const WIDEST: usize = 48;
/// Room around a cell's text, both sides.
const CELL_PAD: f32 = 16.;

#[derive(Default)]
pub(super) struct Grid {
    /// The records are of the text as it is now.
    fresh: bool,
    separator: char,
    /// Each record's cells, as bytes of the file (quotes included). The first is the header.
    records: Vec<Vec<Range<usize>>>,
    /// The records under the header, in the order they are shown.
    order: Vec<usize>,
    /// The column sorted by, and whether from the last.
    sort: Option<(usize, bool)>,
    /// Width of each column, in characters.
    widths: Vec<usize>,
    /// The chosen cell: row as shown (0 is the header) and column.
    at: (usize, usize),
    scroll: Point<Pixels>,
    follow: bool,
    edit: Option<(Entity<TextInput>, gpui::Subscription)>,
}

impl Grid {
    /// The text changed: the cells are read again before they are next used.
    pub(super) fn forget(&mut self) {
        self.fresh = false;
    }

    pub(super) const fn editing(&self) -> bool {
        self.edit.is_some()
    }

    fn rows(&self) -> usize {
        self.order.len() + 1
    }

    fn record(&self, row: usize) -> usize {
        row.checked_sub(1)
            .and_then(|r| self.order.get(r).copied())
            .unwrap_or(0)
    }
}

/// The character between cells: the one there is most of in the first line.
fn separator_of(text: &str) -> char {
    let first = text.lines().next().unwrap_or_default();
    let mut quoted = false;
    let mut counts = [(',', 0), (';', 0), ('\t', 0), ('|', 0)];
    for c in first.chars() {
        quoted ^= c == '"';
        if let Some((_, n)) = counts.iter_mut().find(|(s, _)| *s == c && !quoted) {
            *n += 1;
        }
    }
    let (best, n) = counts
        .into_iter()
        .rev()
        .max_by_key(|&(_, n)| n)
        .unwrap_or((',', 0));
    if n == 0 { ',' } else { best }
}

/// The cells of each record. A quoted one may hold separators and line breaks.
fn parse(text: &str, separator: char) -> Vec<Vec<Range<usize>>> {
    let mut records = Vec::new();
    let mut cells = Vec::new();
    let (mut start, mut quoted) = (0, false);
    // Where a quote closed: another one right after it (`""`) is a written one.
    let mut closed = usize::MAX;
    for (i, c) in text.char_indices() {
        if c == '"' {
            if quoted {
                closed = i + 1;
            }
            quoted = !quoted && (i == start || i == closed);
        } else if !quoted && (c == separator || c == '\n') {
            cells.push(start..i);
            start = i + c.len_utf8();
            if c == '\n' {
                records.push(std::mem::take(&mut cells));
            }
        }
    }
    if start < text.len() || !cells.is_empty() {
        cells.push(start..text.len());
        records.push(cells);
    }
    records
}

/// What a cell says, without its quotes.
fn value(cell: &str) -> String {
    let cell = cell.strip_suffix('\r').unwrap_or(cell);
    match cell.strip_prefix('"') {
        Some(rest) => rest.strip_suffix('"').unwrap_or(rest).replace("\"\"", "\""),
        None => cell.to_owned(),
    }
}

/// `value` as it is written in the file.
fn written(value: &str, separator: char) -> String {
    if value.contains([separator, '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// `1.234,5`, `1,234.5`, `12 €`, `3%`: to sort by and to draw at the right.
fn number(text: &str) -> Option<f64> {
    let digits: String = text
        .trim()
        .trim_matches(|c: char| matches!(c, '€' | '$' | '£' | '%' | ' ' | '\u{a0}'))
        .to_owned();
    if !digits.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+') {
        return None;
    }
    let decimal = digits.rfind([',', '.']).filter(|&i| {
        let mark = &digits[i..=i];
        // `1.234.567` has no decimals.
        digits.matches(mark).count() == 1
    });
    let plain: String = digits
        .char_indices()
        .filter_map(|(i, c)| match c {
            ',' | '.' => (Some(i) == decimal).then_some('.'),
            _ => Some(c),
        })
        .collect();
    plain.parse().ok()
}

impl Editor {
    pub(super) fn grid_shown(&self) -> bool {
        self.family == Family::Table && self.pretty && self.format.is_some()
    }

    fn cell_text(&self, row: usize, column: usize) -> String {
        self.grid
            .records
            .get(self.grid.record(row))
            .and_then(|r| r.get(column))
            .map_or_else(String::new, |r| value(&self.buffer.text()[r.clone()]))
    }

    fn read_grid(&mut self) {
        if self.grid.fresh {
            return;
        }
        let text = self.buffer.text();
        let grid = &mut self.grid;
        grid.fresh = true;
        grid.separator = if has_extension(&self.path, &["tsv"]) {
            '\t'
        } else {
            separator_of(text)
        };
        grid.records = parse(text, grid.separator);
        let count = grid.records.len();
        let mut widths: Vec<usize> = Vec::new();
        for record in grid.records.iter().take(SAMPLE) {
            for (i, cell) in record.iter().enumerate() {
                if i == widths.len() {
                    widths.push(NARROWEST);
                }
                // Enough to know it is wide.
                let start: String = value(&text[cell.clone()]).chars().take(WIDEST).collect();
                widths[i] = widths[i].max(columns(&start)).min(WIDEST);
            }
        }
        grid.widths = widths;
        // An edited cell doesn't jump to its new place: sorting again takes it there.
        if grid.order.len() + 1 != count {
            self.sort_grid();
        }
        let grid = &mut self.grid;
        grid.at.0 = grid.at.0.min(grid.rows() - 1);
        grid.at.1 = grid.at.1.min(grid.widths.len().saturating_sub(1));
    }

    fn sort_grid(&mut self) {
        let mut order: Vec<usize> = (1..self.grid.records.len()).collect();
        if let Some((column, down)) = self.grid.sort {
            let mut keyed: Vec<(Option<f64>, String, usize)> = order
                .iter()
                .map(|&r| {
                    let text = self.grid.records[r]
                        .get(column)
                        .map_or_else(String::new, |c| value(&self.buffer.text()[c.clone()]));
                    (number(&text), text.to_lowercase(), r)
                })
                .collect();
            keyed.sort_by(|a, b| {
                // Numbers before words, and empty cells last whichever way.
                let empty = a.1.is_empty().cmp(&b.1.is_empty());
                let by = match (a.0, b.0) {
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => a.1.cmp(&b.1),
                };
                empty.then(if down { by.reverse() } else { by })
            });
            order = keyed.into_iter().map(|(_, _, r)| r).collect();
        }
        self.grid.order = order;
    }

    fn row_height(&self) -> Pixels {
        px(self.sizes.row + 6.)
    }

    /// Width of the rows' numbers.
    fn grid_side(&self) -> Pixels {
        let digits = self.grid.rows().max(99).to_string().len();
        px(digits as f32 * self.sizes.cell + PAD * 2.)
    }

    fn column_width(&self, column: usize) -> Pixels {
        let wide = self.grid.widths.get(column).copied().unwrap_or(NARROWEST);
        px(wide as f32 * self.sizes.cell + CELL_PAD)
    }

    fn column_left(&self, column: usize) -> Pixels {
        (0..column).map(|c| self.column_width(c)).sum()
    }

    /// Where a cell is, from the grid's corner.
    fn cell_bounds(&self, row: usize, column: usize) -> Bounds<Pixels> {
        let height = self.row_height();
        let top = if row == 0 {
            px(0.)
        } else {
            height * row as f32 - self.grid.scroll.y
        };
        let left = self.grid_side() + self.column_left(column) - self.grid.scroll.x;
        Bounds::new(point(left, top), size(self.column_width(column), height))
    }

    /// The box a cell is being written in, and where it goes.
    pub(super) fn cell_input(&self) -> Option<(Entity<TextInput>, Bounds<Pixels>)> {
        let (input, _) = self.grid.edit.as_ref()?;
        let (row, column) = self.grid.at;
        Some((input.clone(), self.cell_bounds(row, column)))
    }

    pub(super) fn grid_scroll(&mut self, x: Pixels, y: Pixels) {
        let height = self.row_height() * (self.grid.rows() + 2) as f32;
        let width = self.grid_side() + self.column_left(self.grid.widths.len()) + px(80.);
        let scroll = &mut self.grid.scroll;
        let most = (height - self.bounds.size.height).max(px(0.));
        scroll.y = (scroll.y - y).min(most).max(px(0.));
        let most = (width - self.bounds.size.width).max(px(0.));
        scroll.x = (scroll.x - x).min(most).max(px(0.));
    }

    fn show_cell(&mut self) {
        let (row, column) = self.grid.at;
        let cell = self.cell_bounds(row, column);
        let (top, side) = (self.row_height(), self.grid_side());
        let view = self.bounds.size;
        let scroll = &mut self.grid.scroll;
        if row > 0 {
            if cell.top() < top {
                scroll.y -= top - cell.top();
            } else if cell.bottom() > view.height {
                scroll.y += cell.bottom() - view.height;
            }
        }
        if cell.left() < side || cell.size.width > view.width - side {
            scroll.x -= side - cell.left();
        } else if cell.right() > view.width {
            scroll.x += cell.right() - view.width;
        }
    }

    /// The choice moves; a cell being written is kept first.
    pub(super) fn grid_step(
        &mut self,
        rows: isize,
        across: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_cell(window, cx);
        let grid = &mut self.grid;
        let last = grid.widths.len().saturating_sub(1);
        let (mut row, mut column) = grid.at;
        if across == 1 && column == last && row + 1 < grid.rows() {
            (row, column) = (row + 1, 0);
        } else {
            row = row.saturating_add_signed(rows).min(grid.rows() - 1);
            column = column.saturating_add_signed(across).min(last);
        }
        grid.at = (row, column);
        grid.follow = true;
        cx.notify();
    }

    /// True: the key was the grid's.
    pub(super) fn grid_key(
        &mut self,
        key: &str,
        ctrl: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.grid.editing() {
            return false;
        }
        self.read_grid();
        let page = (self.bounds.size.height / self.row_height()) as isize - 2;
        let many = isize::MAX / 2;
        match key {
            "up" => self.grid_step(-1, 0, window, cx),
            "down" => self.grid_step(1, 0, window, cx),
            "left" => self.grid_step(0, -1, window, cx),
            "right" => {
                let last = self.grid.at.1 + 1 >= self.grid.widths.len();
                self.grid_step(0, isize::from(!last), window, cx);
            }
            "pageup" => self.grid_step(-page, 0, window, cx),
            "pagedown" => self.grid_step(page, 0, window, cx),
            "home" if ctrl => self.grid_step(-many, -many, window, cx),
            "end" if ctrl => self.grid_step(many, many, window, cx),
            "home" => self.grid_step(0, -many, window, cx),
            "end" => self.grid_step(0, many, window, cx),
            "enter" | "f2" if !ctrl => self.edit_cell(None, window, cx),
            "delete" | "backspace" => self.write_cell("", cx),
            "c" | "x" if ctrl => {
                let (row, column) = self.grid.at;
                cx.write_to_clipboard(ClipboardItem::new_string(self.cell_text(row, column)));
                if key == "x" {
                    self.write_cell("", cx);
                }
            }
            "v" if ctrl => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.write_cell(text.trim_end_matches(['\r', '\n']), cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Opens the chosen cell to write in it: over what it says with `typed`.
    pub(super) fn edit_cell(
        &mut self,
        typed: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable() || self.grid.editing() {
            return;
        }
        self.read_grid();
        let (row, column) = self.grid.at;
        let text = typed.map_or_else(|| self.cell_text(row, column), str::to_owned);
        let input = cx.new(|cx| TextInput::new("", cx));
        input.update(cx, |input, cx| {
            input.set_text(text, cx);
            if typed.is_none() {
                input.select_all_text(cx);
            }
        });
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Changed => {}
            InputEvent::Confirm => this.grid_step(1, 0, window, cx),
            InputEvent::Cancel => {
                this.grid.edit = None;
                window.focus(&this.focus, cx);
                cx.notify();
            }
        });
        window.focus(&input.focus_handle(cx), cx);
        self.grid.edit = Some((input, events));
        self.grid.follow = true;
        cx.notify();
    }

    /// Ends the writing in a cell and keeps what was written.
    fn keep_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = self.grid.edit.take() else {
            return;
        };
        let text = input.read(cx).text().to_owned();
        window.focus(&self.focus, cx);
        let (row, column) = self.grid.at;
        if text != self.cell_text(row, column) {
            self.write_cell(&text, cx);
        }
    }

    fn write_cell(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        self.read_grid();
        let (row, column) = self.grid.at;
        let new = written(text, self.grid.separator);
        let record = self.grid.records.get(self.grid.record(row));
        let cell = record.and_then(|r| r.get(column)).cloned();
        let end = record.and_then(|r| r.last()).map_or(0, |r| r.end);
        let have = record.map_or(0, Vec::len);
        let (range, new) = if let Some(range) = cell {
            (range, new)
        } else {
            // A record shorter than the header gets the cells it lacks.
            let more = (column + 1).saturating_sub(have.max(1));
            let gap: String = std::iter::repeat_n(self.grid.separator, more).collect();
            (end..end, format!("{gap}{new}"))
        };
        self.buffer.replace(range, &new);
        self.edited(cx);
    }

    pub(super) fn add_row(&mut self, cx: &mut Context<Self>) {
        self.read_grid();
        let record = self.grid.record(self.grid.at.0);
        let end = self
            .grid
            .records
            .get(record)
            .and_then(|r| r.last())
            .map_or(0, |r| r.end);
        let cells = self.grid.widths.len().max(1);
        let empty: String = std::iter::repeat_n(self.grid.separator, cells - 1).collect();
        self.buffer.replace(end..end, &format!("\n{empty}"));
        // Under the chosen one, also in a sorted table.
        let row = self.grid.at.0;
        for r in &mut self.grid.order {
            if *r > record {
                *r += 1;
            }
        }
        self.grid.order.insert(row, record + 1);
        self.grid.at = (row + 1, 0);
        self.grid.follow = true;
        self.edited(cx);
    }

    pub(super) fn delete_row(&mut self, cx: &mut Context<Self>) {
        self.read_grid();
        let row = self.grid.at.0;
        let record = self.grid.record(row);
        // The header stays: without it the first row would take its place.
        let Some((first, last)) = self
            .grid
            .records
            .get(record)
            .filter(|_| row > 0)
            .and_then(|r| Some((r.first()?.start, r.last()?.end)))
        else {
            return;
        };
        // With the line break before it, which every record but the header has.
        self.buffer.replace(first.saturating_sub(1)..last, "");
        self.grid.order.remove(row - 1);
        for r in &mut self.grid.order {
            if *r > record {
                *r -= 1;
            }
        }
        self.edited(cx);
    }

    pub(super) fn grid_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_cell(window, cx);
        self.read_grid();
        let at = event.position - self.bounds.origin;
        let height = self.row_height();
        let row = if at.y < height {
            0
        } else {
            ((at.y + self.grid.scroll.y) / height) as usize
        };
        let x = at.x - self.grid_side() + self.grid.scroll.x;
        let column = (0..self.grid.widths.len())
            .find(|&c| x < self.column_left(c + 1))
            .unwrap_or_else(|| self.grid.widths.len().saturating_sub(1));
        if row >= self.grid.rows() {
            return;
        }
        self.grid.at = (row, column);
        if event.click_count == 2 {
            self.edit_cell(None, window, cx);
            // Else the press goes on to focus the grid, and the cell gets no keys.
            window.prevent_default();
        } else if row == 0 {
            // First to last, last to first, as in the file.
            self.grid.sort = match self.grid.sort {
                Some((c, false)) if c == column => Some((column, true)),
                Some((c, true)) if c == column => None,
                _ => Some((column, false)),
            };
            self.sort_grid();
        }
        cx.notify();
    }

    /// Chooses the cell with `needle` nearest to the chosen one, the table going round.
    pub(super) fn find_cell(&mut self, needle: &str, way: Seek) {
        self.read_grid();
        let columns = self.grid.widths.len();
        let all = self.grid.rows() * columns;
        let needle = needle.to_lowercase();
        if needle.is_empty() || all == 0 {
            return;
        }
        let here = self.grid.at.0 * columns + self.grid.at.1;
        let found = (usize::from(way != Seek::Here)..=all)
            .map(|step| match way {
                Seek::Back => (here + all - step) % all,
                Seek::Here | Seek::Next => (here + step) % all,
            })
            .map(|i| (i / columns, i % columns))
            .find(|&(row, column)| self.cell_has(row, column, &needle));
        if let Some(at) = found {
            self.grid.at = at;
            self.grid.follow = true;
        }
    }

    /// `needle` in small letters.
    fn cell_has(&self, row: usize, column: usize, needle: &str) -> bool {
        self.cell_text(row, column).to_lowercase().contains(needle)
    }

    /// Draws the rows and columns in sight.
    pub(super) fn paint_grid(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editable() && !self.grid.editing() {
            window.handle_input(
                &self.focus,
                gpui::ElementInputHandler::new(bounds, cx.entity()),
                cx,
            );
        }
        self.bounds = bounds;
        self.relayout(window, cx);
        self.read_grid();
        if std::mem::take(&mut self.grid.follow) {
            self.show_cell();
        }
        self.grid_scroll(px(0.), px(0.));
        let height = self.row_height();
        let side = self.grid_side();
        let first = (self.grid.scroll.y / height) as usize + 1;
        let last = (first + (bounds.size.height / height) as usize + 1).min(self.grid.rows());
        let mask = |from: gpui::Point<Pixels>| gpui::ContentMask {
            bounds: Bounds::from_corners(bounds.origin + from, bounds.bottom_right()),
        };
        window.with_content_mask(Some(mask(point(px(0.), height))), |window| {
            for row in first..last {
                let top = bounds.top() + self.cell_bounds(row, 0).top();
                let number = self.grid.record(row).to_string();
                let right = bounds.left() + side - px(PAD);
                self.draw_cell(
                    &number,
                    point(right, top),
                    true,
                    theme::text_subtle(),
                    window,
                    cx,
                );
            }
        });
        window.with_content_mask(Some(mask(point(side, height))), |window| {
            for row in first..last {
                self.draw_row(row, window, cx);
            }
        });
        let head = Bounds::new(bounds.origin, size(bounds.size.width, height));
        window.paint_quad(fill(head, theme::wash()));
        window.with_content_mask(Some(mask(point(side, px(0.)))), |window| {
            self.draw_row(0, window, cx);
        });
        let total = height * (self.grid.rows() + 2) as f32;
        if total > bounds.size.height {
            let view = bounds.size.height;
            let length = (view * (view / total)).max(px(28.));
            let most = total - view;
            let top = (view - length) * (self.grid.scroll.y / most);
            let thumb = Bounds::new(
                point(bounds.right() - px(BAR_W - 3.), bounds.top() + top),
                size(px(BAR_W - 6.), length),
            );
            let color: gpui::Hsla = theme::text_subtle().into();
            window.paint_quad(fill(thumb, color.opacity(0.4)).corner_radii(px((BAR_W - 6.) / 2.)));
        }
    }

    fn draw_row(&self, row: usize, window: &mut Window, cx: &mut App) {
        let bounds = self.bounds;
        let focused = self.focus.is_focused(window) || self.grid.editing();
        let needle = self.needle.as_deref().unwrap_or_default().to_lowercase();
        for column in 0..self.grid.widths.len() {
            let cell = self.cell_bounds(row, column);
            if cell.right() < px(0.) || cell.left() > bounds.size.width {
                continue;
            }
            let area = Bounds::new(bounds.origin + cell.origin, cell.size);
            let line = Bounds::new(
                point(area.left(), area.bottom() - px(1.)),
                size(area.size.width, px(1.)),
            );
            window.paint_quad(fill(line, theme::line()));
            let line = Bounds::new(
                point(area.right() - px(1.), area.top()),
                size(px(1.), area.size.height),
            );
            window.paint_quad(fill(line, theme::line()));
            if !needle.is_empty() && self.cell_has(row, column, &needle) {
                window.paint_quad(fill(area, theme::found_wash()));
            }
            if self.grid.at == (row, column) {
                window.paint_quad(fill(area, theme::signal_wash()));
                let edge = if focused {
                    theme::signal()
                } else {
                    theme::line_strong()
                };
                window.paint_quad(gpui::outline(area, edge, gpui::BorderStyle::Solid));
            }
            let mut text = self.cell_text(row, column);
            let right = row > 0 && number(&text).is_some();
            if row == 0
                && let Some((_, down)) = self.grid.sort.filter(|(c, _)| *c == column)
            {
                text.push_str(if down { " \u{2193}" } else { " \u{2191}" });
            }
            let inner = Bounds::new(
                area.origin + point(px(CELL_PAD / 2.), px(0.)),
                size(area.size.width - px(CELL_PAD), area.size.height),
            );
            let at = if right {
                point(inner.right(), inner.top())
            } else {
                inner.origin
            };
            window.with_content_mask(Some(gpui::ContentMask { bounds: inner }), |window| {
                self.draw_cell(&text, at, right, theme::text(), window, cx);
            });
        }
    }

    /// `text` from `at`, or ending there (`right`).
    fn draw_cell(
        &self,
        text: &str,
        at: Point<Pixels>,
        right: bool,
        color: gpui::Rgba,
        window: &mut Window,
        cx: &mut App,
    ) {
        let shown: String = text
            .chars()
            .take(400)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if shown.is_empty() {
            return;
        }
        let head = at.y == self.bounds.top();
        let weight = if head {
            theme::FW_STRONG
        } else {
            FontWeight::NORMAL
        };
        let run = plain_run(shown.len(), theme::ui_font_at(weight), color.into());
        let line = window
            .text_system()
            .shape_line(shown.into(), self.sizes.font, &[run], None);
        let origin = if right {
            point(at.x - line.width(), at.y)
        } else {
            at
        };
        let height = self.row_height();
        if let Err(err) = line.paint(origin, height, TextAlign::Left, None, window, cx) {
            log::warn!("editor cell: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_read_and_write_back() {
        let text = "a;b\n\"x;\"\"1\"\"\ny\";2\n;\n";
        let separator = separator_of(text);
        assert_eq!(separator, ';');
        let records = parse(text, separator);
        let values: Vec<Vec<String>> = records
            .iter()
            .map(|r| r.iter().map(|c| value(&text[c.clone()])).collect())
            .collect();
        assert_eq!(
            values,
            [vec!["a", "b"], vec!["x;\"1\"\ny", "2"], vec!["", ""]]
        );
        assert_eq!(written(&values[1][0], separator), "\"x;\"\"1\"\"\ny\"");
        assert_eq!(written("llano", separator), "llano");
        assert!(parse("", ',').is_empty());
        assert_eq!(separator_of("\"a,b,c\"\td"), '\t');
    }

    #[test]
    fn numbers_however_written() {
        for (text, n) in [
            ("12", 12.),
            ("1.234,5", 1234.5),
            ("1,234.5", 1234.5),
            ("1.234.567", 1_234_567.),
            ("-3 %", -3.),
            ("12,50 €", 12.5),
        ] {
            assert_eq!(number(text), Some(n), "{text}");
        }
        assert_eq!(number("2026-01-01"), None);
        assert_eq!(number("uno"), None);
    }
}
