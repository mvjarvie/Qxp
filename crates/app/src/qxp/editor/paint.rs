//! Paints the rows on screen: what is behind the text, the text, the carets and the numbers.

use gpui::{
    App, Bounds, Context, ElementInputHandler, Hsla, Pixels, TextAlign, Window, fill, point, px,
    size,
};

use super::super::display::{Act, Block, Ink};
use super::super::family::Family;
use super::layout::{Row, Shown, plain_run};
use super::{BAR_W, Editor, PAD, TOOLS_H, TOOLS_W};
use crate::theme;

impl Editor {
    /// Lays out and paints the rows on screen, the selections and the carets.
    pub(super) fn paint(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editable() {
            window.handle_input(
                &self.focus,
                ElementInputHandler::new(bounds, cx.entity()),
                cx,
            );
        }
        self.bounds = bounds;
        self.relayout(window, cx);
        if std::mem::take(&mut self.to_end) || self.tail {
            self.scroll_to_end();
        }
        if std::mem::take(&mut self.follow) {
            self.scroll_to_caret(window);
        }
        if std::mem::take(&mut self.centre) {
            self.scroll_caret_to_middle();
        }
        // A shorter text or window may leave it past the end.
        self.scroll_by(px(0.), px(0.));
        let view = f64::from(f32::from(bounds.size.height));
        let rows = &self.layout.rows;
        let first = rows.partition_point(|r| r.y + f64::from(r.height) <= self.scroll_y);
        let last = rows.partition_point(|r| r.y < self.scroll_y + view);
        let shown: Vec<Shown> = (first..last).map(|i| self.shape(i, window)).collect();
        let edge = if self.gutter > px(0.) {
            self.gutter + px(PAD / 2.)
        } else {
            px(0.)
        };
        let mask = gpui::ContentMask {
            bounds: Bounds::from_corners(
                point(bounds.left() + edge, bounds.top()),
                bounds.bottom_right(),
            ),
        };
        window.with_content_mask(Some(mask), |window| {
            self.paint_behind(&shown, window);
            self.paint_text(&shown, window, cx);
        });
        self.paint_gutter(&shown, window, cx);
        self.place_tools(&shown, window);
        if let Some((top, length)) = self.thumb() {
            let color: Hsla = theme::text_subtle().into();
            let thumb = Bounds::new(
                point(bounds.right() - px(BAR_W - 3.), bounds.top() + px(top + 2.)),
                size(px(BAR_W - 6.), px(length - 4.)),
            );
            let strong = if self.bar.is_some() { 0.8 } else { 0.4 };
            window
                .paint_quad(fill(thumb, color.opacity(strong)).corner_radii(px((BAR_W - 6.) / 2.)));
        }
        self.shown = shown;
    }

    fn top_of(&self, row: &Row) -> Pixels {
        self.bounds.top() + px((row.y - self.scroll_y) as f32)
    }

    /// Code's background, quotes' bars, the levels' guides, matches and the selection.
    fn paint_behind(&self, shown: &[Shown], window: &mut Window) {
        let left = self.bounds.left() + self.column.0;
        let selections = self.buffer.selections();
        let bracket = if self.family.code() {
            self.buffer.matching_bracket()
        } else {
            None
        };
        let needle = self.needle.as_deref().unwrap_or_default();
        let mut guides = 0;
        for s in shown {
            let row = &self.layout.rows[s.row];
            let (top, height) = (self.top_of(row), px(row.height));
            let mut quad = |x: Pixels, width: Pixels, color: gpui::Rgba| {
                let area = Bounds::new(point(x, top), size(width, height));
                window.paint_quad(fill(area, color));
            };
            match s.line.block {
                Block::Code => quad(left - px(PAD / 2.), self.column.1 + px(PAD), theme::wash()),
                Block::Quote => quad(left + px(2.), px(3.), theme::signal_line()),
                Block::Plain | Block::Head | Block::Table | Block::Rule => {}
            }
            if self.family.code() {
                let text = &s.line.text;
                if row.first && !text.trim().is_empty() {
                    let spaces = text.len() - text.trim_start_matches(' ').len();
                    guides = spaces.div_ceil(self.unit.max(1));
                }
                for level in 1..guides {
                    let x = (level * self.unit) as f32 * self.sizes.cell - self.slides();
                    quad(left + px(x), px(1.), theme::line());
                }
            }
            for found in self.buffer.matches(needle, row.src.clone()) {
                let (from, to) = (self.x_of(s, found.start), self.x_of(s, found.end));
                quad(from, to - from, theme::found_wash());
            }
            for at in bracket.into_iter().flat_map(|(a, b)| [a, b]) {
                if row.src.contains(&at) {
                    let (from, to) = (self.x_of(s, at), self.x_of(s, at + 1));
                    quad(from, to - from, theme::wash_strong());
                }
            }
            for (range, _) in &selections {
                let start = range.start.clamp(row.src.start, row.src.end);
                let end = range.end.clamp(row.src.start, row.src.end);
                let past_end = row.last && range.start <= row.src.end && range.end > row.src.end;
                if start < end || past_end {
                    let from = self.x_of(s, start);
                    let to = self.x_of(s, end) + if past_end { px(6.) } else { px(0.) };
                    quad(from, to - from, theme::text_selection());
                }
            }
            if s.line.block == Block::Rule {
                let area = Bounds::new(point(left, top + height / 2.), size(self.column.1, px(1.)));
                window.paint_quad(fill(area, theme::line_strong()));
            }
        }
    }

    fn paint_text(&self, shown: &[Shown], window: &mut Window, cx: &mut App) {
        let focused = self.focus.is_focused(window) && self.editable();
        let carets: Vec<(usize, usize)> = self
            .buffer
            .selections()
            .into_iter()
            .map(|(_, caret)| (self.row_of(caret), caret))
            .collect();
        for s in shown {
            let row = &self.layout.rows[s.row];
            let (top, height) = (self.top_of(row), px(row.height));
            let origin = point(s.x, top);
            let done = s
                .layout
                .paint_background(origin, height, TextAlign::Left, None, window, cx)
                .and_then(|()| {
                    s.layout
                        .paint(origin, height, TextAlign::Left, None, window, cx)
                });
            if let Err(err) = done {
                log::warn!("editor line: {err}");
            }
            if row.last && self.problem.as_ref().is_some_and(|p| p.line == row.line) {
                let style = gpui::UnderlineStyle {
                    thickness: px(1.),
                    color: Some(theme::danger().into()),
                    wavy: true,
                };
                let width = s.layout.width().max(px(self.sizes.cell * 2.));
                window.paint_underline(point(s.x, top + height - px(4.)), width, &style);
            }
            self.paint_box(s, top, height, window);
            for &(at, caret) in &carets {
                if focused && at == s.row {
                    let area = Bounds::new(
                        point(self.x_of(s, caret), top + px(2.)),
                        size(px(1.5), height - px(4.)),
                    );
                    window.paint_quad(fill(area, theme::text()));
                }
            }
        }
    }

    /// A task's box, in the room its line leaves for it.
    fn paint_box(&self, s: &Shown, top: Pixels, height: Pixels, window: &mut Window) {
        let row = &self.layout.rows[s.row];
        let seg = s.line.segs.iter().find(|seg| seg.act == Act::Check);
        let Some(seg) = seg.filter(|_| row.first) else {
            return;
        };
        let side = px(f32::from(self.sizes.font) * 1.05);
        let x = s.x + s.layout.x_for_index(seg.disp.start);
        let area = Bounds::new(point(x, top + (height - side) / 2.), size(side, side));
        let ticked = seg.look.ink == Ink::Accent;
        let (inside, edge) = if ticked {
            (theme::signal(), theme::signal())
        } else {
            (theme::clear(), theme::text_subtle())
        };
        window.paint_quad(gpui::quad(
            area,
            theme::r_4(),
            inside,
            px(1.5),
            edge,
            gpui::BorderStyle::Solid,
        ));
        if ticked {
            let at = |x: f32, y: f32| area.origin + point(side * x, side * y);
            let mut path = gpui::PathBuilder::stroke(px(1.8));
            path.move_to(at(0.24, 0.52));
            path.line_to(at(0.43, 0.7));
            path.line_to(at(0.76, 0.32));
            if let Ok(path) = path.build() {
                window.paint_path(path, theme::on_signal());
            }
        }
    }

    /// The lines' numbers, and the marks that fold a block.
    fn paint_gutter(&self, shown: &[Shown], window: &mut Window, cx: &mut App) {
        if self.gutter <= px(0.) {
            return;
        }
        let here = self.line_of(self.buffer.caret());
        let mut draw = |text: String, right: Pixels, color: gpui::Rgba, row: &Row| {
            let run = plain_run(text.len(), gpui::font(theme::mono_font()), color.into());
            let line =
                window
                    .text_system()
                    .shape_line(text.into(), self.sizes.font * 0.9, &[run], None);
            let origin = point(right - line.width(), self.top_of(row));
            let height = px(row.height);
            if let Err(err) = line.paint(origin, height, TextAlign::Left, None, window, cx) {
                log::warn!("editor line number: {err}");
            }
        };
        let left = self.bounds.left();
        for s in shown {
            let row = &self.layout.rows[s.row];
            if !row.first {
                continue;
            }
            if self.numbers > 0. {
                let color = if self.problem.as_ref().is_some_and(|p| p.line == row.line) {
                    theme::danger()
                } else if row.line == here {
                    theme::text()
                } else {
                    theme::text_subtle()
                };
                let number = (row.line + 1).to_string();
                draw(number, left + px(self.numbers), color, row);
            }
            if self.layout.ends.get(row.line).is_some_and(|&e| e > 0) {
                let (mark, color) = if self.folds.contains(&row.line) {
                    ("\u{25b8}", theme::signal())
                } else {
                    ("\u{25be}", theme::text_subtle())
                };
                draw(mark.to_owned(), left + self.gutter, color, row);
            }
        }
    }

    /// The selection's tools, under its last row (over its first when there is no room below).
    fn place_tools(&mut self, shown: &[Shown], window: &mut Window) {
        let selection = self.buffer.selection();
        let offers = self.family == Family::Markdown
            && self.editable()
            && self.strip.is_none()
            && !selection.is_empty()
            && !self.buffer.many()
            && !self.layout.rows.is_empty();
        let tools_at = offers
            .then(|| {
                let rows = &self.layout.rows;
                let y = |y: f64| px((y - self.scroll_y) as f32);
                // A selection ending on a line's start does not reach into that line.
                let first = self.row_of(selection.start);
                let to = &rows[self.row_of(selection.end - 1)];
                let below = y(to.y + f64::from(to.height));
                let above = y(rows[first].y) - px(TOOLS_H);
                let view = self.bounds.size.height;
                let top = if below >= px(0.) && below + px(TOOLS_H) <= view {
                    below
                } else if above >= px(0.) && above < view {
                    above
                } else {
                    return None;
                };
                let x = shown
                    .iter()
                    .find(|s| s.row == first)
                    .map_or(self.column.0, |s| {
                        self.x_of(s, selection.start) - self.bounds.left()
                    });
                let most = self.bounds.size.width - px(TOOLS_W);
                Some(point(x.min(most).max(px(PAD)), top))
            })
            .flatten();
        if self.tools_at != tools_at {
            self.tools_at = tools_at;
            window.on_next_frame(|window, _| window.refresh());
        }
    }
}
