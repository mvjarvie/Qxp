//! The controls to draw with, floating over the bottom of the document as qlk's: the tools, then
//! the colors, the thickness and what undoes. And the frame to crop by.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, DispatchPhase, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Rgba, Window, canvas, div, fill, point,
    prelude::*, px, size,
};
use rust_i18n::t;

use super::super::marks::Spot;
use super::{Drag, Tool, Viewer, paint_color};
use crate::assets::Icon;
use crate::components::{Button, ButtonVariant, IconButton};
use crate::theme;
use crate::workspace::TooltipBelowExt as _;

const COLORS: [[u8; 3]; 12] = [
    [239, 68, 68],
    [249, 115, 22],
    [250, 204, 21],
    [34, 197, 94],
    [14, 165, 233],
    [91, 95, 199],
    [168, 85, 247],
    [236, 72, 153],
    [146, 98, 60],
    [140, 140, 150],
    [255, 255, 255],
    [17, 17, 17],
];
pub(super) const FIRST_COLOR: [u8; 4] = [239, 68, 68, 255];
const WIDEST: f32 = 60.;
/// How near to the frame's edge a press takes it, and the least it can be.
const GRAB: f32 = 14.;
const LEAST: f32 = 8.;

/// Left, top, right and bottom of what is kept, in the picture's pixels.
pub(super) type Frame = [f32; 4];

/// What a press on the frame moves: those sides, all of it, or a new frame from there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Hold {
    Sides([bool; 4]),
    New(Spot),
}

/// What is taken by a press at `at`, `near` being how close is on a side.
fn hold(frame: Frame, whole: bool, at: Spot, near: f32) -> Hold {
    let [left, top, right, bottom] = frame;
    let within = |v: f32, from: f32, to: f32| v >= from - near && v <= to + near;
    if within(at.0, left, right) && within(at.1, top, bottom) {
        let sides = [
            (at.0 - left).abs() <= near,
            (at.1 - top).abs() <= near,
            (at.0 - right).abs() <= near,
            (at.1 - bottom).abs() <= near,
        ];
        if sides.contains(&true) {
            return Hold::Sides(sides);
        }
        // The whole picture can't be moved: from inside it, a new frame is drawn.
        if !whole {
            return Hold::Sides([true; 4]);
        }
    }
    Hold::New(at)
}

/// The frame once what is held goes `from` one place `to` another, inside a picture of `most`.
fn moved(frame: Frame, hold: Hold, from: Spot, to: Spot, most: (f32, f32)) -> Frame {
    let [mut left, mut top, mut right, mut bottom] = frame;
    match hold {
        Hold::New(start) => {
            let (x, y) = (to.0.clamp(0., most.0), to.1.clamp(0., most.1));
            let (a, b) = (start.0.clamp(0., most.0), start.1.clamp(0., most.1));
            [x.min(a), y.min(b), x.max(a), y.max(b)]
        }
        Hold::Sides([true, true, true, true]) => {
            let x = (to.0 - from.0).min(most.0 - right).max(-left);
            let y = (to.1 - from.1).min(most.1 - bottom).max(-top);
            [left + x, top + y, right + x, bottom + y]
        }
        Hold::Sides([l, t, r, b]) => {
            if l {
                left = to.0.min(right - LEAST).max(0.);
            }
            if t {
                top = to.1.min(bottom - LEAST).max(0.);
            }
            if r {
                right = to.0.max(left + LEAST).min(most.0);
            }
            if b {
                bottom = to.1.max(top + LEAST).min(most.1);
            }
            [left, top, right, bottom]
        }
    }
}

/// Hue (0 to 1), saturation and brightness.
pub(super) type Hue = [f32; 3];

fn from_hue([h, s, v]: Hue) -> [u8; 3] {
    let part = |n: f32| {
        let k = (n + h * 6.) % 6.;
        let c = v - v * s * k.min(4. - k).clamp(0., 1.);
        (c * 255.).round() as u8
    };
    [part(5.), part(3.), part(1.)]
}

fn to_hue(color: [u8; 3]) -> Hue {
    let [r, g, b] = color.map(|c| f32::from(c) / 255.);
    let most = r.max(g).max(b);
    let range = most - r.min(g).min(b);
    if range <= 0. {
        return [0., 0., most];
    }
    let h = if most <= r {
        (g - b) / range
    } else if most <= g {
        2. + (b - r) / range
    } else {
        4. + (r - g) / range
    };
    [(h / 6.).rem_euclid(1.), range / most, most]
}

type OnPick = Rc<dyn Fn(f32, f32, &mut Window, &mut App)>;

/// A place to choose in by pressing or dragging, as `slider` but two ways. `at` is what is chosen.
fn pad(
    at: (f32, f32),
    dragging: Rc<Cell<bool>>,
    back: impl Fn(Bounds<Pixels>, &mut Window) + 'static,
    pick: OnPick,
) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            back(area, window);
            let middle = point(
                area.left() + area.size.width * at.0,
                area.top() + area.size.height * at.1,
            );
            let ring = Bounds::centered_at(middle, size(px(12.), px(12.)));
            window.paint_quad(
                gpui::outline(ring, theme::text(), gpui::BorderStyle::Solid).corner_radii(px(6.)),
            );
            let inner = Bounds::centered_at(middle, size(px(10.), px(10.)));
            window.paint_quad(
                gpui::outline(inner, theme::surface(), gpui::BorderStyle::Solid)
                    .corner_radii(px(5.)),
            );
            let place = move |p: Point<Pixels>| {
                (
                    ((p.x - area.left()) / area.size.width).clamp(0., 1.),
                    ((p.y - area.top()) / area.size.height).clamp(0., 1.),
                )
            };
            let (held, choose) = (Rc::clone(&dragging), Rc::clone(&pick));
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && e.button == MouseButton::Left
                    && area.contains(&e.position)
                {
                    cx.stop_propagation();
                    held.set(true);
                    let (x, y) = place(e.position);
                    choose(x, y, window, cx);
                }
            });
            let (held, choose) = (Rc::clone(&dragging), pick);
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !held.get() {
                    return;
                }
                if e.pressed_button == Some(MouseButton::Left) {
                    cx.stop_propagation();
                    let (x, y) = place(e.position);
                    choose(x, y, window, cx);
                } else {
                    held.set(false);
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                if phase == DispatchPhase::Bubble {
                    dragging.set(false);
                }
            });
        },
    )
    .cursor_pointer()
}

fn blend(angle: f32, from: Rgba, to: Rgba) -> gpui::Background {
    gpui::linear_gradient(
        angle,
        gpui::linear_color_stop(from, 0.),
        gpui::linear_color_stop(to, 1.),
    )
}

/// Every hue, side by side.
fn paint_hues(area: Bounds<Pixels>, window: &mut Window) {
    let wide = area.size.width / 6.;
    let color = |n: f32| paint_color(from_hue([n / 6., 1., 1.]), 1.);
    for i in [0., 1., 2., 3., 4., 5.] {
        let part = Bounds::new(
            point(area.left() + wide * i, area.top()),
            size(wide, area.size.height),
        );
        window.paint_quad(fill(part, blend(90., color(i), color(i + 1.))));
    }
}

fn divider() -> AnyElement {
    div()
        .w(px(1.))
        .h(theme::s_16())
        .mx(theme::s_4())
        .flex_none()
        .bg(theme::line_strong())
        .into_any_element()
}

/// One button of the controls: the lit one in the accent's color, also under the pointer.
fn control(
    id: &'static str,
    icon: Icon,
    label: String,
    lit: bool,
    can: bool,
) -> gpui::Stateful<gpui::Div> {
    IconButton::new(id, icon, label.clone())
        .disabled(!can)
        .when(lit, |b| {
            b.icon_color(theme::signal()).bg(theme::signal_tint())
        })
        .into_div()
        .debug_selector(move || id.to_owned())
        .tooltip_below(label)
}

impl Viewer {
    /// What is drawn with from now on; the controls come out with it.
    pub(super) fn choose(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if tool == Tool::Crop && self.is_pdf() {
            return;
        }
        self.keep_writing(cx);
        self.tool = tool;
        self.crop = None;
        if tool != Tool::Pan {
            self.drawing = true;
        }
        if tool == Tool::Crop {
            self.fit();
            self.crop = Some(self.whole());
        }
        cx.notify();
    }

    pub(super) fn toggle_drawing(&mut self, cx: &mut Context<Self>) {
        let out = !self.drawing;
        self.choose(if out { Tool::Pen } else { Tool::Pan }, cx);
        self.drawing = out;
    }

    /// The frame with all the picture in it.
    fn whole(&self) -> Frame {
        let (w, h) = self.pages.first().map_or((0., 0.), |p| p.size);
        [0., 0., w, h]
    }

    pub(super) fn apply_crop(&mut self, cx: &mut Context<Self>) {
        if let Some([left, top, right, bottom]) = self.crop.take() {
            self.tool = Tool::Pan;
            self.crop_to((left, top), (right, bottom), cx);
        }
        cx.notify();
    }

    pub(super) fn press_frame(&self, at: Spot) -> Option<Drag> {
        let frame = self.crop?;
        let [_, _, wide, high] = self.whole();
        let whole = frame[2] - frame[0] >= wide && frame[3] - frame[1] >= high;
        let hold = hold(frame, whole, at, GRAB / self.scale());
        Some(Drag::Crop(hold, at, frame))
    }

    pub(super) fn drag_frame(&mut self, hold: Hold, from: Spot, frame: Frame, to: Spot) {
        let [_, _, right, bottom] = self.whole();
        self.crop = Some(moved(frame, hold, from, to, (right, bottom)));
    }

    /// A click draws no frame: all the picture is in it again.
    pub(super) fn drop_frame(&mut self) {
        if let Some([left, top, right, bottom]) = self.crop
            && (right - left < LEAST || bottom - top < LEAST)
        {
            self.crop = Some(self.whole());
        }
    }

    /// Dims what the crop takes away, and draws its frame with its handles.
    pub(super) fn paint_frame(&self, area: Bounds<Pixels>, scale: f32, window: &mut Window) {
        let Some([left, top, right, bottom]) = self.crop else {
            return;
        };
        let at = |x: f32, y: f32| area.origin + point(px(x * scale), px(y * scale));
        let kept = Bounds::from_corners(at(left, top), at(right, bottom));
        let out = [
            (area.origin, point(area.right(), kept.top())),
            (point(area.left(), kept.bottom()), area.bottom_right()),
            (
                point(area.left(), kept.top()),
                point(kept.left(), kept.bottom()),
            ),
            (
                point(kept.right(), kept.top()),
                point(area.right(), kept.bottom()),
            ),
        ];
        for (from, to) in out {
            let dim = paint_color([0; 3], 0.6);
            window.paint_quad(fill(Bounds::from_corners(from, to), dim));
        }
        let white = paint_color([255; 3], 1.);
        window.paint_quad(gpui::outline(kept, white, gpui::BorderStyle::Solid));
        let middle = kept.center();
        for handle in [
            kept.origin,
            kept.top_right(),
            kept.bottom_left(),
            kept.bottom_right(),
            point(middle.x, kept.top()),
            point(middle.x, kept.bottom()),
            point(kept.left(), middle.y),
            point(kept.right(), middle.y),
        ] {
            let dot = Bounds::centered_at(handle, size(px(10.), px(10.)));
            window.paint_quad(
                fill(dot, white)
                    .corner_radii(px(5.))
                    .border_widths(px(1.))
                    .border_color(paint_color([0; 3], 0.5)),
            );
        }
    }

    fn tool_row(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let pdf = self.is_pdf();
        let mut row: Vec<AnyElement> = Tool::ALL
            .into_iter()
            .filter(|&(tool, ..)| !(pdf && tool == Tool::Crop))
            .map(|(tool, id, icon, key)| {
                let label = format!("{} ({})", tool.name(), key.to_uppercase());
                control(id, icon, label, self.tool == tool, true)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.choose(tool, cx)))
                    .into_any_element()
            })
            .collect();
        if self.crop.is_some() {
            row.push(divider());
            row.push(
                Button::new("qxp-v-apply-crop", t!("qxp.viewer.apply_crop").into_owned())
                    .selector("qxp-v-apply-crop")
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_crop(cx)))
                    .into_any_element(),
            );
        }
        row
    }

    fn color_dots(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let [r, g, b, _] = self.color;
        let ring = |lit: bool| {
            div()
                .size(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .border_2()
                .border_color(if lit { theme::text() } else { theme::clear() })
                .cursor_pointer()
        };
        let dot = || {
            div()
                .size(px(12.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line_strong())
        };
        let mut dots: Vec<AnyElement> = COLORS
            .into_iter()
            .enumerate()
            .map(|(i, color)| {
                ring(color == [r, g, b])
                    .id(("qxp-v-color", i))
                    .tooltip_below(t!("qxp.viewer.color").into_owned())
                    .child(dot().bg(paint_color(color, 1.)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let [r, g, b] = color;
                        this.color = [r, g, b, this.color[3]];
                        if this.picker.is_some() {
                            this.picker = Some(to_hue(color));
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        // Any other color, and how solid: what is chosen shows in it.
        dots.push(
            ring(self.picker.is_some() || !COLORS.contains(&[r, g, b]))
                .id("qxp-v-any-color")
                .debug_selector(|| "qxp-v-any-color".to_owned())
                .tooltip_below(t!("qxp.viewer.any_color").into_owned())
                .child(
                    dot()
                        .size(px(14.))
                        .rounded(theme::r_4())
                        .bg(paint_color([r, g, b], f32::from(self.color[3]) / 255.)),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    let [r, g, b, _] = this.color;
                    this.picker = match this.picker {
                        Some(_) => None,
                        None => Some(to_hue([r, g, b])),
                    };
                    cx.notify();
                }))
                .into_any_element(),
        );
        dots
    }

    fn set_hue(&mut self, hue: Hue, cx: &mut Context<Self>) {
        let [r, g, b] = from_hue(hue);
        self.picker = Some(hue);
        self.color = [r, g, b, self.color[3]];
        cx.notify();
    }

    fn render_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let [h, s, v] = self.picker?;
        let this = cx.entity();
        let pick = |set: fn(&mut Hue, f32, f32)| -> OnPick {
            let this = this.clone();
            Rc::new(move |x, y, _, cx| {
                this.update(cx, |this, cx| {
                    if let Some(mut hue) = this.picker {
                        set(&mut hue, x, y);
                        this.set_hue(hue, cx);
                    }
                });
            })
        };
        let square = pad(
            (s, 1. - v),
            Rc::clone(&self.held[0]),
            move |area, window| {
                let hue = paint_color(from_hue([h, 1., 1.]), 1.);
                window.paint_quad(fill(area, blend(90., paint_color([255; 3], 1.), hue)));
                let dark = blend(180., paint_color([0; 3], 0.), paint_color([0; 3], 1.));
                window.paint_quad(fill(area, dark));
            },
            pick(|hue, x, y| (hue[1], hue[2]) = (x, 1. - y)),
        );
        let hues = pad(
            (h, 0.5),
            Rc::clone(&self.held[1]),
            paint_hues,
            // The far end is the first color again.
            pick(|hue, x, _| hue[0] = x.min(0.999)),
        );
        let solid = crate::slider::slider(
            f32::from(self.color[3]) / 255.,
            Rc::clone(&self.held[2]),
            Rc::new(move |to, _, cx| {
                this.update(cx, |this, cx| {
                    this.color[3] = (to * 255.).round() as u8;
                    cx.notify();
                });
            }),
        );
        let percent = f32::from(self.color[3]) / 2.55;
        Some(
            div()
                .flex()
                .items_center()
                .gap(theme::s_12())
                .p(theme::s_4())
                .child(square.w(px(160.)).h(px(84.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::s_12())
                        .child(hues.w(px(180.)).h(px(14.)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(theme::s_8())
                                .child(solid.w(px(140.)))
                                .child(format!("{percent:.0} %")),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The end of the second row: undo, redo, clear and "Save as…".
    fn last_controls(&self, cx: &mut Context<Self>) -> [AnyElement; 4] {
        [
            control(
                "qxp-v-undo",
                Icon::Undo,
                format!("{} (Ctrl+Z)", t!("menu.undo")),
                false,
                self.dirty(),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.undo(cx)))
            .into_any_element(),
            control(
                "qxp-v-redo",
                Icon::Redo,
                format!("{} (Ctrl+Y)", t!("qxp.editor.redo")),
                false,
                !self.redo.is_empty(),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.redo(cx)))
            .into_any_element(),
            control(
                "qxp-v-clear",
                Icon::Trash,
                t!("qxp.viewer.clear").into_owned(),
                false,
                !self.marks.is_empty(),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear(cx)))
            .into_any_element(),
            control(
                "qxp-v-save-as",
                Icon::SaveAs,
                t!("qxp.viewer.save_as").into_owned(),
                false,
                true,
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_as(cx)))
            .into_any_element(),
        ]
    }

    pub(super) fn render_dock(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.drawing || !self.ready() {
            return None;
        }
        let this = cx.entity();
        let width = crate::slider::slider(
            self.width.ln() / WIDEST.ln(),
            Rc::clone(&self.held[3]),
            Rc::new(move |to, _, cx| {
                this.update(cx, |this, cx| {
                    this.width = WIDEST.powf(to);
                    cx.notify();
                });
            }),
        );
        let row = || {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(3.))
        };
        let whole = control(
            "qxp-v-fill",
            Icon::DrawFill,
            t!("qxp.viewer.fill").into_owned(),
            self.fill,
            true,
        )
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.fill = !this.fill;
            cx.notify();
        }));
        let more = row()
            .children(self.color_dots(cx))
            .child(divider())
            .child(
                div()
                    .id("qxp-v-width")
                    .tooltip_below(format!("{}: {:.0}", t!("qxp.viewer.width"), self.width))
                    .child(width.w(px(96.))),
            )
            .child(whole)
            .child(divider())
            .children(self.last_controls(cx));
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(theme::s_16())
                .px(theme::s_16())
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("qxp-v-dock")
                        .debug_selector(|| "qxp-v-dock".to_owned())
                        .occlude()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(theme::s_4())
                        .px(theme::s_8())
                        .py(theme::s_6())
                        .rounded(theme::r_8())
                        .bg(theme::overlay())
                        .border_1()
                        .border_color(theme::line())
                        .shadow(theme::elev_float())
                        .text_size(theme::fs_12())
                        .children(self.render_picker(cx))
                        .child(row().children(self.tool_row(cx)))
                        .child(more),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_is_moved_by_its_sides() {
        let most = (100., 50.);
        let all = [0., 0., 100., 50.];
        let corner = hold(all, true, (99., 49.), 3.);
        assert_eq!(corner, Hold::Sides([false, false, true, true]));
        let cut = moved(all, corner, (99., 49.), (60., 30.), most);
        assert_eq!(cut, [0., 0., 60., 30.]);
        // Inside a frame smaller than the picture: it moves, and stops at the edge.
        let all_of_it = hold(cut, false, (30., 15.), 3.);
        assert_eq!(
            moved(cut, all_of_it, (30., 15.), (90., 20.), most),
            [40., 5., 100., 35.]
        );
        let new = hold(all, true, (50., 25.), 3.);
        assert_eq!(
            moved(all, new, (50., 25.), (20., 90.), most),
            [20., 25., 50., 50.]
        );
        // It never closes on itself.
        let left = Hold::Sides([true, false, false, false]);
        assert_eq!(
            moved(cut, left, (0., 0.), (90., 0.), most),
            [60. - LEAST, 0., 60., 30.]
        );
    }

    #[test]
    fn colors_go_to_hues_and_back() {
        for color in COLORS {
            assert_eq!(from_hue(to_hue(color)), color);
        }
        assert_eq!(from_hue([1. / 3., 1., 1.]), [0, 255, 0]);
    }
}
