//! The single top bar: with the tabs on the side there is no title row. Each pane's bar is the top
//! of the window, its path box doubles as the search box, and the rightmost one ends with the
//! window buttons. Close is the one in view; minimize and maximize come out over what is left of
//! it while the pointer is there.
//!
//! With the tabs on top they are in the title bar, Arke's own mode for it, with the same buttons.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Entity, Focusable as _, IntoElement, MouseExitEvent,
    MouseMoveEvent, Pixels, Rgba, Stateful, Window, canvas, div, point, prelude::*, px, svg,
};

use crate::assets::Icon;
use crate::components::{IconButton, IconButtonSize};
use crate::settings::{Settings, TabLayout};
use crate::text_input::TextInput;
use crate::theme;
use crate::workspace::TooltipBelowExt as _;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Minimize and maximize are out.
static OPEN: AtomicBool = AtomicBool::new(false);
/// The way back out of a file was just clicked where Close comes in: Close waits for the pointer
/// to move, so a double click there doesn't close the window.
static HELD: AtomicBool = AtomicBool::new(false);

/// After a click on the way back that sits where Close appears.
pub(crate) fn hold_close() {
    HELD.store(true, Ordering::Relaxed);
}

/// Set by the app. Left unset by upstream's tests, which expect its title row.
pub(crate) fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Whether the pane bar is the window's top. Tabs on top have them there instead,, and a window with no sidebar keeps a title
/// row for what the sidebar had.
pub(crate) fn compact(settings: &Settings) -> bool {
    enabled() && settings.tab_layout != TabLayout::Horizontal && !theme::sidebar_gone()
}

pub(crate) fn compact_in(cx: &gpui::App) -> bool {
    cx.try_global::<crate::settings::GlobalSettings>()
        .is_some_and(|g| compact(&g.0.read(cx).settings))
}

/// The room Close takes at the bar's end; the other two are drawn over what precedes it.
pub(crate) fn window_corner(window: &Window, over: Rgba) -> impl IntoElement {
    let open = OPEN.load(Ordering::Relaxed);
    div()
        .relative()
        .flex_none()
        .size(theme::h_ctl())
        .child(canvas(|_, _, _| {}, watch).absolute().size_full())
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .rounded(theme::r_8())
                .when(open, |d| d.occlude().bg(over))
                .when(!HELD.load(Ordering::Relaxed), |d| {
                    d.child(crate::explorer::window_controls(window, open))
                }),
        )
}

/// Opens on Close and stays while the pointer is on any of the three.
fn watch(close: Bounds<Pixels>, (): (), window: &mut Window, _: &mut gpui::App) {
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
        if phase == DispatchPhase::Capture {
            if HELD.swap(false, Ordering::Relaxed) {
                window.refresh();
            }
            // Maximized, the corner above and right of Close is Close too.
            let edge = px(16.);
            let open = OPEN.load(Ordering::Relaxed);
            let wide = if open {
                (theme::h_ctl() + theme::s_2()) * 2.
            } else {
                Pixels::ZERO
            };
            let area = Bounds::from_corners(
                point(close.left() - wide, close.top() - edge),
                point(close.right() + edge, close.bottom()),
            );
            set_open(area.contains(&e.position), window);
        }
    });
    window.on_mouse_event(move |_: &MouseExitEvent, _, window, _| set_open(false, window));
}

fn set_open(open: bool, window: &mut Window) {
    if OPEN.swap(open, Ordering::Relaxed) != open {
        window.refresh();
    }
}

/// The box to search in a file, in the place of its path: where a folder has its own.
pub(crate) fn search_box(
    input: &Entity<TextInput>,
    tools: Vec<AnyElement>,
    window: &Window,
    cx: &App,
) -> Stateful<gpui::Div> {
    let focused = input.focus_handle(cx).is_focused(window);
    let typed = !input.read(cx).text().is_empty();
    div()
        .id("qxp-search")
        .debug_selector(|| "qxp-search".to_owned())
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .child(
            crate::components::search_frame(focused, typed)
                .flex_1()
                .min_w_0()
                .child(
                    svg()
                        .path(Icon::Search.path())
                        .size(theme::icon())
                        .flex_none()
                        .text_color(theme::text_muted()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(input.clone()),
                )
                .children(tools),
        )
}

/// A button in [`search_box`], or another small one, with its name as a tooltip.
pub(crate) fn small_tool(
    id: &'static str,
    icon: Icon,
    label: std::borrow::Cow<'static, str>,
    lit: bool,
) -> Stateful<gpui::Div> {
    let label = label.into_owned();
    IconButton::new(id, icon, label.clone())
        .size(IconButtonSize::Compact)
        .selected(lit)
        .into_div()
        .debug_selector(move || id.to_owned())
        .tooltip_below(label)
}

/// How many matches there are, beside what is searched for.
pub(crate) fn found(text: String) -> AnyElement {
    div()
        .flex_none()
        .px(theme::s_4())
        .text_size(theme::fs_12())
        .text_color(theme::text_muted())
        .child(text)
        .into_any_element()
}
