//! The single top bar: with the tabs on the side there is no title row. Each pane's bar is the top
//! of the window, its path box doubles as the search box, and the rightmost one ends with the
//! window buttons. Close is the one in view; minimize and maximize come out over what is left of
//! it while the pointer is there.
//!
//! With the tabs on top they are in the title bar, Arke's own mode for it, with the same buttons.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    Bounds, DispatchPhase, IntoElement, MouseExitEvent, MouseMoveEvent, Pixels, Rgba, Window,
    canvas, div, point, prelude::*, px,
};

use crate::settings::{Settings, TabLayout};
use crate::theme;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Minimize and maximize are out.
static OPEN: AtomicBool = AtomicBool::new(false);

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
                .child(crate::explorer::window_controls(window, open)),
        )
}

/// Opens on Close and stays while the pointer is on any of the three.
fn watch(close: Bounds<Pixels>, (): (), window: &mut Window, _: &mut gpui::App) {
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
        if phase == DispatchPhase::Capture {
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
