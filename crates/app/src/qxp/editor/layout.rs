//! Where each row of the text goes. All the text is measured when it or the width changes; only
//! the rows on screen are shaped.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{App, FontStyle, FontWeight, Hsla, Pixels, Point, ShapedLine, TextRun, Window, px};

use super::super::display::{self, Ink, Line, Look};
use super::super::family::Family;
use super::super::markdown::{self, Part};
use super::{BAR_W, Editor, PAD};
use crate::qxp::setting;
use crate::settings::QxpTextSize;
use crate::theme;

/// A longer line wraps even in code: shaping it whole would stall the frame.
const MAX_ROW: usize = 4_000;
/// Widest a column of prose gets, in letter sizes.
const MEASURE: f32 = 50.;
/// The fold marks' column.
pub(super) const FOLD_W: f32 = 16.;

/// One row of the laid out text: a line, or the part of a long one that fits the width.
pub(super) struct Row {
    pub(super) line: usize,
    /// Bytes of the file.
    pub(super) src: Range<usize>,
    /// The part of the line as drawn.
    disp: Range<usize>,
    pub(super) first: bool,
    pub(super) last: bool,
    /// From the text's top. `f64`: a log of millions of rows is taller than `f32` counts.
    pub(super) y: f64,
    pub(super) height: f32,
    /// How far in the row starts (the next rows of a list's item).
    x: f32,
}

/// A row as painted: for finding what a click is on.
pub(super) struct Shown {
    pub(super) row: usize,
    pub(super) line: Line,
    pub(super) layout: ShapedLine,
    pub(super) x: Pixels,
}

/// The sizes the text is drawn with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Sizes {
    pub(super) font: Pixels,
    pub(super) row: f32,
    /// A character of the fixed width letter.
    pub(super) cell: f32,
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            font: px(14.),
            row: 22.,
            cell: 8.,
        }
    }
}

/// What the rows were laid out for.
#[derive(PartialEq, Default)]
struct Key {
    rev: u64,
    width: i32,
    sizes: Option<Sizes>,
    wrap: bool,
    pretty: bool,
    secrets: bool,
    reveal: Option<usize>,
    folds: Vec<usize>,
    filter: Option<String>,
    font: String,
}

#[derive(Default)]
pub(super) struct Layout {
    /// The text's revision the rest is of.
    rev: Option<u64>,
    pub(super) lines: Rc<Vec<Range<usize>>>,
    pub(super) parts: Vec<Part>,
    /// The last line of the block each line opens; 0 when it opens none.
    pub(super) ends: Vec<usize>,
    key: Key,
    pub(super) rows: Vec<Row>,
    pub(super) height: f64,
    /// The widest row, when they don't wrap.
    widest: f32,
    widths: HashMap<(char, u8), f32>,
}

/// The last line of the block each line opens, by how far in the lines start.
fn fold_ends(text: &str, lines: &[Range<usize>]) -> Vec<usize> {
    let mut ends = vec![0; lines.len()];
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut last = 0;
    for (i, range) in lines.iter().enumerate() {
        let line = &text[range.clone()];
        if line.trim().is_empty() {
            continue;
        }
        let indent = line
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .map(|b| if b == b'\t' { 4 } else { 1 })
            .sum();
        while let Some(&(deep, head)) = open.last()
            && deep >= indent
        {
            if last > head {
                ends[head] = last;
            }
            open.pop();
        }
        open.push((indent, i));
        last = i;
    }
    for (_, head) in open {
        if last > head {
            ends[head] = last;
        }
    }
    ends
}

fn variant(look: Look) -> u8 {
    u8::from(look.mono) | u8::from(look.bold) << 1 | u8::from(look.italic) << 2
}

fn ink_color(ink: Ink) -> Hsla {
    match ink {
        Ink::Plain => theme::text().into(),
        Ink::Dim => theme::text_subtle().into(),
        Ink::Muted => theme::text_muted().into(),
        Ink::Accent => theme::signal().into(),
        Ink::Code(kind) => kind.color(),
        Ink::Bad => theme::danger().into(),
        Ink::Warn => theme::diff_changed().into(),
    }
}

/// A piece of text with nothing but a letter and a color.
pub(super) fn plain_run(len: usize, font: gpui::Font, color: Hsla) -> TextRun {
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

impl Editor {
    fn font(&self, look: Look) -> gpui::Font {
        let weight = if look.bold {
            theme::FW_STRONG
        } else {
            FontWeight::NORMAL
        };
        let font = if look.mono || self.mono() {
            gpui::Font {
                weight,
                ..gpui::font(theme::mono_font())
            }
        } else {
            theme::ui_font_at(weight)
        };
        gpui::Font {
            style: if look.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..font
        }
    }

    /// Drawn in the fixed width letter.
    pub(super) fn mono(&self) -> bool {
        !self.family.prose() || self.aligned || (self.family == Family::Markdown && !self.pretty)
    }

    pub(super) fn wraps(&self, cx: &App) -> bool {
        self.family.prose() || setting(cx, |s| s.qxp_wrap)
    }

    /// The rows don't wrap: the text scrolls sideways.
    pub(super) fn slides(&self) -> f32 {
        if self.layout.key.wrap {
            0.
        } else {
            self.scroll_x
        }
    }

    /// Line `i` as it is drawn. The highlighter reads every line before it: only for painting.
    fn line(&mut self, i: usize, colors: bool) -> Line {
        let lines = Rc::clone(&self.layout.lines);
        let masks = self.masks();
        let source = &self.buffer.text()[lines[i].clone()];
        let reveal = self.layout.key.reveal == Some(i);
        let mut line = if self.family == Family::Markdown && self.pretty {
            let part = self.layout.parts.get(i).unwrap_or(&Part::Plain);
            markdown::line(source, part, reveal)
        } else if masks && !reveal {
            display::masked(source)
        } else if let Some(highlight) = self.highlight.as_mut().filter(|_| colors) {
            let mut line = Line::default();
            let mut at = 0;
            for (span, kind) in highlight.spans(self.buffer.text(), &lines, i) {
                line.push(source, at..span.start, Look::default());
                let look = Look {
                    ink: Ink::Code(*kind),
                    ..Look::default()
                };
                line.push(source, span.clone(), look);
                at = span.end;
            }
            line.push(source, at..source.len(), Look::default());
            line
        } else {
            plain_line(source, self.family, colors)
        };
        if self.folds.contains(&i) {
            let look = Look {
                ink: Ink::Accent,
                wash: true,
                ..Look::default()
            };
            let end = source.len();
            line.put(end..end, " \u{22ef} ", look, display::Act::Unfold);
        }
        line
    }

    /// The values of a `.env` are dots.
    pub(super) const fn masks(&self) -> bool {
        self.env && !self.secrets
    }

    fn char_width(&mut self, c: char, look: Look, window: &Window) -> f32 {
        let key = (c, variant(look));
        if let Some(&width) = self.layout.widths.get(&key) {
            return width;
        }
        let run = plain_run(c.len_utf8(), self.font(look), theme::text().into());
        let width = window
            .text_system()
            .shape_line(c.to_string().into(), self.sizes.font, &[run], None)
            .width()
            .into();
        self.layout.widths.insert(key, width);
        width
    }

    /// Where the line breaks to fit `room`, and how far in its next rows start.
    fn breaks(&mut self, line: &Line, room: f32, window: &Window) -> (Vec<usize>, f32) {
        let mut out = Vec::new();
        let mut hang = 0.;
        let (mut x, mut start, mut space) = (0., 0, None);
        for seg in &line.segs {
            for (i, c) in line.text[seg.disp.clone()].char_indices() {
                let at = seg.disp.start + i;
                if at == line.hang {
                    hang = if x < room / 2. { x } else { 0. };
                }
                let width = self.char_width(c, seg.look, window) * line.scale;
                if x + width > room && at > start && c != ' ' {
                    let (cut, from) = space.filter(|&(p, _)| p > start).unwrap_or((at, x));
                    out.push(cut);
                    start = cut;
                    x = hang + x - from;
                    space = None;
                }
                x += width;
                if c == ' ' {
                    space = Some((at + 1, x));
                }
            }
        }
        (out, hang)
    }

    /// What is only known from the text: its lines, blocks, problems.
    pub(super) fn read_text(&mut self) {
        let rev = self.buffer.rev();
        if self.layout.rev == Some(rev) {
            return;
        }
        self.layout.rev = Some(rev);
        let text = self.buffer.text();
        let lines = self.buffer.lines();
        self.layout.parts = if self.family == Family::Markdown {
            markdown::parts(text, &lines)
        } else {
            Vec::new()
        };
        self.layout.ends = if self.family.code() {
            fold_ends(text, &lines)
        } else {
            Vec::new()
        };
        self.layout.lines = Rc::new(lines);
        let ends = &self.layout.ends;
        self.folds
            .retain(|&f| ends.get(f).is_some_and(|&end| end > 0));
        self.problem = self.find_problem();
    }

    fn sizes(&self, window: &Window, cx: &App) -> Sizes {
        let scale = match setting(cx, |s| s.qxp_text_size) {
            QxpTextSize::Small => 0.85,
            QxpTextSize::Medium => 1.,
            QxpTextSize::Large => 1.25,
        };
        // The interface's letter reads smaller than the fixed width one.
        let reading = if self.mono() { 1. } else { 15. / 14. };
        let font = theme::fs_14() * scale * reading;
        let sample = "0123456789";
        let run = plain_run(
            sample.len(),
            gpui::font(theme::mono_font()),
            theme::text().into(),
        );
        let width = window
            .text_system()
            .shape_line(sample.into(), font, &[run], None)
            .width();
        Sizes {
            font,
            row: f32::from(font * 1.62).round(),
            cell: (f32::from(width) / sample.len() as f32).max(1.),
        }
    }

    /// Lays the text out again if it, the width or how it is shown changed.
    pub(super) fn relayout(&mut self, window: &Window, cx: &App) {
        let sizes = self.sizes(window, cx);
        self.read_text();
        self.sizes = sizes;
        let digits = self.layout.lines.len().max(99).to_string().len();
        // Not on what a script printed, which is no file.
        let numbers = !self.family.prose()
            && !self.path.as_os_str().is_empty()
            && setting(cx, |s| s.qxp_code_numbers);
        self.numbers = if numbers {
            digits as f32 * sizes.cell + PAD
        } else {
            0.
        };
        let folds = if self.family.code() { FOLD_W } else { 0. };
        self.gutter = px(self.numbers + folds);
        let left = self.gutter + px(PAD);
        let room = (self.bounds.size.width - left - px(PAD + BAR_W)).max(px(60.));
        let wide = sizes.font * MEASURE;
        self.column = if !self.mono() && room > wide {
            (left + (room - wide) / 2., wide)
        } else {
            (left, room)
        };
        // Marks come out on the caret's line; not while the mouse selects, which would move the
        // text under it.
        let hides = self.masks() || (self.family == Family::Markdown && self.pretty);
        let reveal = if !hides || !self.used {
            None
        } else if self.dragging {
            self.layout.key.reveal
        } else {
            Some(self.line_of(self.buffer.caret()))
        };
        let wrap = self.wraps(cx);
        let key = Key {
            rev: self.buffer.rev(),
            width: f32::from(self.column.1) as i32,
            sizes: Some(sizes),
            wrap,
            pretty: self.pretty,
            secrets: self.secrets,
            reveal,
            folds: self.folds.clone(),
            filter: self.filtering(cx),
            font: theme::ui_font_at(FontWeight::NORMAL).family.to_string(),
        };
        if key == self.layout.key && !self.layout.rows.is_empty() {
            return;
        }
        if key.sizes != self.layout.key.sizes
            || key.font != self.layout.key.font
            || key.pretty != self.layout.key.pretty
        {
            self.layout.widths.clear();
        }
        self.layout.key = key;
        self.lay_out(wrap, window);
    }

    // shortcut: all of the text on each change; keep the rows of the lines that stay if a
    // document of many megabytes has to be edited.
    fn lay_out(&mut self, wrap: bool, window: &Window) {
        let lines = Rc::clone(&self.layout.lines);
        let filter = self.layout.key.filter.take();
        let room = f32::from(self.column.1);
        let changed = self.masks() || (self.family == Family::Markdown && self.pretty);
        let mut rows: Vec<Row> = Vec::with_capacity(lines.len());
        let mut y = 0_f64;
        let mut widest = 0_f32;
        let mut next = 0;
        while let Some(range) = lines.get(next) {
            let i = next;
            next = if self.folds.contains(&i) {
                self.layout.ends[i] + 1
            } else {
                i + 1
            };
            if filter
                .as_ref()
                .is_some_and(|f| self.buffer.matches(f, range.clone()).is_empty())
            {
                continue;
            }
            if !changed && (!wrap && range.len() <= MAX_ROW || range.is_empty()) {
                widest = widest.max(range.len() as f32 * self.sizes.cell);
                rows.push(Row {
                    line: i,
                    src: range.clone(),
                    disp: 0..usize::MAX,
                    first: true,
                    last: true,
                    y,
                    height: self.sizes.row,
                    x: 0.,
                });
                y += f64::from(self.sizes.row);
                continue;
            }
            let mut line = self.line(i, false);
            if line.hang == 0 && self.mono() {
                line.hang = line.text.len() - line.text.trim_start().len();
            }
            let (cuts, hang) = self.breaks(&line, room, window);
            let height = (self.sizes.row * line.scale).round();
            let mut from = 0;
            let count = cuts.len();
            for (n, to) in cuts.into_iter().chain([line.text.len()]).enumerate() {
                let at = |disp: usize| range.start + line.to_src(disp);
                let start = if n == 0 { range.start } else { at(from) };
                let end = if n == count { range.end } else { at(to) };
                rows.push(Row {
                    line: i,
                    src: start..end.max(start),
                    disp: from..if n == count { usize::MAX } else { to },
                    first: n == 0,
                    last: n == count,
                    y,
                    height,
                    x: if n == 0 { 0. } else { hang },
                });
                y += f64::from(height);
                from = to;
            }
        }
        self.layout.key.filter = filter;
        self.layout.rows = rows;
        self.layout.height = y;
        self.layout.widest = widest;
    }

    pub(super) fn line_of(&self, at: usize) -> usize {
        self.layout
            .lines
            .partition_point(|l| l.start <= at)
            .saturating_sub(1)
    }

    pub(super) fn row_of(&self, at: usize) -> usize {
        self.layout
            .rows
            .partition_point(|r| r.src.start <= at)
            .saturating_sub(1)
    }

    /// Where the row's caret can be at most: its end, or before the break on a wrapped one.
    pub(super) fn row_end(&self, row: &Row) -> usize {
        if row.last {
            row.src.end
        } else {
            self.buffer.prev(row.src.end).max(row.src.start)
        }
    }

    /// Row `ix` ready to paint.
    pub(super) fn shape(&mut self, ix: usize, window: &Window) -> Shown {
        let row = &self.layout.rows[ix];
        let (n, disp, x) = (row.line, row.disp.clone(), row.x);
        let line = self.line(n, true);
        let disp = disp.start.min(line.text.len())..disp.end.min(line.text.len());
        let mut runs = Vec::new();
        for seg in &line.segs {
            let from = seg.disp.start.max(disp.start);
            let to = seg.disp.end.min(disp.end);
            if from >= to {
                continue;
            }
            let color = ink_color(seg.look.ink);
            runs.push(TextRun {
                background_color: seg.look.wash.then(|| theme::wash_strong().into()),
                underline: seg.look.underline.then(|| gpui::UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color.opacity(0.5)),
                    wavy: false,
                }),
                strikethrough: seg.look.strike.then_some(gpui::StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
                ..plain_run(to - from, self.font(seg.look), color)
            });
        }
        let layout = window.text_system().shape_line(
            line.text[disp].to_owned().into(),
            self.sizes.font * line.scale,
            &runs,
            None,
        );
        Shown {
            row: ix,
            line,
            layout,
            x: self.bounds.left() + self.column.0 + px(x - self.slides()),
        }
    }

    /// How far into the window the file's byte `at` is drawn on that row.
    pub(super) fn x_of(&self, shown: &Shown, at: usize) -> Pixels {
        let row = &self.layout.rows[shown.row];
        let start = self.layout.lines[row.line].start;
        let at = shown
            .line
            .to_disp(at.saturating_sub(start))
            .max(row.disp.start)
            - row.disp.start;
        shown.x + shown.layout.x_for_index(at.min(shown.layout.len()))
    }

    /// The file's byte drawn at `x` on that row.
    fn at_x(&self, shown: &Shown, x: Pixels) -> usize {
        let row = &self.layout.rows[shown.row];
        let disp = row.disp.start + shown.layout.closest_index_for_x(x - shown.x);
        let at = self.layout.lines[row.line].start + shown.line.to_src(disp);
        at.clamp(row.src.start, self.row_end(row).max(row.src.start))
    }

    fn row_at(&self, y: Pixels) -> usize {
        let y = f64::from(f32::from(y - self.bounds.top())) + self.scroll_y;
        self.layout
            .rows
            .partition_point(|r| r.y <= y)
            .saturating_sub(1)
    }

    pub(super) fn offset_at(&self, position: Point<Pixels>) -> usize {
        let row = self.row_at(position.y);
        let shown = self
            .shown
            .iter()
            .find(|s| s.row == row)
            .or_else(|| match self.shown.first() {
                Some(first) if row < first.row => Some(first),
                _ => self.shown.last(),
            });
        shown
            .filter(|s| s.row < self.layout.rows.len())
            .map_or(0, |s| self.at_x(s, position.x))
    }

    /// What a click there does besides moving the caret, and the file's bytes it is about.
    pub(super) fn act_at(&self, position: Point<Pixels>) -> Option<(display::Act, Range<usize>)> {
        let here = self.row_at(position.y);
        let shown = self.shown.iter().find(|s| s.row == here)?;
        let row = self.layout.rows.get(here)?;
        let at = row.disp.start + shown.layout.index_for_x(position.x - shown.x)?;
        let seg = shown.line.seg_at(at)?;
        let start = self.layout.lines[row.line].start;
        (seg.act != display::Act::None)
            .then(|| (seg.act, start + seg.src.start..start + seg.src.end))
    }

    /// The line whose fold mark is there.
    pub(super) fn fold_at(&self, position: Point<Pixels>) -> Option<usize> {
        let left = self.bounds.left() + px(self.numbers);
        if !self.family.code() || !(left..left + px(FOLD_W + PAD / 2.)).contains(&position.x) {
            return None;
        }
        let row = self.layout.rows.get(self.row_at(position.y))?;
        (row.first && self.layout.ends.get(row.line).is_some_and(|&e| e > 0)).then_some(row.line)
    }

    /// The carets `rows` rows up (negative) or down, at the same distance from the left.
    pub(super) fn vertical(&mut self, rows: isize, window: &Window) -> Vec<usize> {
        if self.layout.rows.is_empty() {
            return vec![self.buffer.caret()];
        }
        let carets = self.buffer.selections();
        let goal = self.goal.filter(|_| carets.len() == 1);
        let mut out = Vec::with_capacity(carets.len());
        for (_, caret) in carets {
            let from = self.row_of(caret);
            let here = self.shape(from, window);
            let x = goal.unwrap_or_else(|| self.x_of(&here, caret));
            self.goal = Some(x);
            let to = from
                .saturating_add_signed(rows)
                .min(self.layout.rows.len() - 1);
            let there = self.shape(to, window);
            out.push(self.at_x(&there, x));
        }
        out
    }

    /// Scrolls just enough to see the caret.
    pub(super) fn scroll_to_caret(&mut self, window: &Window) {
        let caret = self.buffer.caret();
        let ix = self.row_of(caret);
        let Some(row) = self.layout.rows.get(ix) else {
            return;
        };
        let (top, height) = (row.y, f64::from(row.height));
        let view = f64::from(f32::from(self.bounds.size.height));
        self.scroll_y = self.scroll_y.min(top).max(top + height - view).max(0.);
        if !self.layout.key.wrap {
            let shown = self.shape(ix, window);
            let x = f32::from(self.x_of(&shown, caret) - self.bounds.left() - self.column.0)
                + self.scroll_x;
            let room = f32::from(self.column.1);
            let margin = 4. * self.sizes.cell;
            self.scroll_x = self
                .scroll_x
                .min((x - margin).max(0.))
                .max(x + margin - room);
        }
    }

    /// The caret's row in the middle of the view, as far as the text lets it.
    pub(super) fn scroll_caret_to_middle(&mut self) {
        let Some(row) = self.layout.rows.get(self.row_of(self.buffer.caret())) else {
            return;
        };
        let view = f64::from(f32::from(self.bounds.size.height));
        self.scroll_y = (row.y + f64::from(row.height) / 2. - view / 2.).max(0.);
    }

    /// The most it scrolls down: the last row may go up to the middle, to write with room below.
    fn most_down(&self) -> f64 {
        let view = f64::from(f32::from(self.bounds.size.height));
        if self.layout.height <= view {
            0.
        } else {
            self.layout.height - view * 0.6
        }
    }

    pub(super) fn scroll_by(&mut self, x: Pixels, y: Pixels) {
        self.scroll_y = (self.scroll_y - f64::from(f32::from(y))).clamp(0., self.most_down());
        let most = if self.layout.key.wrap {
            0.
        } else {
            (self.layout.widest - f32::from(self.column.1) + 8. * self.sizes.cell).max(0.)
        };
        self.scroll_x = (self.scroll_x - f32::from(x)).clamp(0., most);
    }

    pub(super) fn scroll_to_end(&mut self) {
        let view = f64::from(f32::from(self.bounds.size.height));
        self.scroll_y = (self.layout.height - view).max(0.);
    }

    /// The scroll bar's thumb, from the text's top: where it is and how long. None: all fits.
    pub(super) fn thumb(&self) -> Option<(f32, f32)> {
        let most = self.most_down();
        if most <= 0. {
            return None;
        }
        let view = f32::from(self.bounds.size.height);
        let length = (view * view / (most as f32 + view)).max(28.).min(view);
        Some(((self.scroll_y / most) as f32 * (view - length), length))
    }

    /// The bar dragged so that its thumb starts at `top`.
    pub(super) fn scroll_to_thumb(&mut self, top: f32) {
        let Some((_, length)) = self.thumb() else {
            return;
        };
        let free = (f32::from(self.bounds.size.height) - length).max(1.);
        self.scroll_y = f64::from((top / free).clamp(0., 1.)) * self.most_down();
    }
}

/// Text with nothing known about it but its web addresses, and a log's levels.
fn plain_line(source: &str, family: Family, colors: bool) -> Line {
    let look = Look {
        ink: if colors && family == Family::Log {
            display::log_ink(source)
        } else {
            Ink::Plain
        },
        ..Look::default()
    };
    let address = Look {
        underline: true,
        ink: Ink::Accent,
        ..look
    };
    let mut line = Line::default();
    let mut at = 0;
    if colors && source.len() <= MAX_ROW {
        for web in display::web_addresses(source) {
            line.push(source, at..web.start, look);
            line.push(source, web.clone(), address);
            at = web.end;
        }
    }
    line.push(source, at..source.len(), look);
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_fold_by_their_indent() {
        let text = "a {\n  b {\n    c\n\n  }\n}\nd\n  e\n";
        let lines = crate::qxp::buffer::Buffer::new(text.to_owned()).lines();
        assert_eq!(fold_ends(text, &lines), [4, 2, 0, 0, 0, 0, 7, 0, 0]);
    }
}
