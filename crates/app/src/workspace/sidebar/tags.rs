//! Qxp: the color tags under the tabs, as in Finder's sidebar; a row lists everything with its
//! color. Only the colors in use are listed, and with none there is no section.

use std::rc::Rc;

use gpui::{AnyElement, ClickEvent, Context, SharedString, Window, div, prelude::*};

use super::super::Workspace;
use super::super::sidebar_keys::NavRow;
use super::Sidebar;
use super::sections::section_label;
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::qxp::colors;
use crate::theme;

impl Sidebar {
    pub(super) fn render_tags(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !crate::qxp::bar::enabled() {
            return None;
        }
        let used = colors::used(cx);
        if used.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = used.into_iter().map(|tag| self.tag_row(tag)).collect();
        Some(
            div()
                .debug_selector(|| "sidebar-tags".to_owned())
                .flex()
                .flex_col()
                .flex_none()
                .gap(theme::s_2())
                .child(section_label(
                    "tags-header",
                    Icon::Rename,
                    rust_i18n::t!("qxp.color.tags"),
                ))
                .children(rows)
                .into_any_element(),
        )
    }

    fn tag_row(&self, tag: usize) -> AnyElement {
        let label: SharedString = colors::label(tag).into();
        let row = div()
            .id(("qxp-tag", tag))
            .a11y(gpui::Role::TreeItem, label.clone())
            .flex_none()
            .h(theme::h_row_side())
            .px(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .hover(|s| s.bg(theme::wash()))
            .child(
                div()
                    .size(theme::icon())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::explorer::tag_bar(&[tag], theme::icon())),
            )
            .child(div().text_size(theme::fs_13()).truncate().child(label))
            .on_click(
                self.on_window(move |ws, _: &ClickEvent, window, cx| ws.show_tag(tag, window, cx)),
            );
        self.nav_row(
            row,
            SharedString::from(format!("qxp-tag-{tag}")),
            false,
            move || NavRow {
                depth: 0,
                expanded: None,
                open: Rc::new(move |ws, window, cx| ws.show_tag(tag, window, cx)),
                expand: None,
                menu: None,
                pin: None,
                section: None,
            },
            self.workspace.clone(),
        )
        .into_any_element()
    }
}

impl Workspace {
    /// Lists everything tagged `tag` in the active pane, closing the page over it.
    fn show_tag(&mut self, tag: usize, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(owner) = self.take_shown_page() {
            self.dismiss_page(&owner, window, cx);
        }
        let view = self.active_view().clone();
        view.update(cx, |e, cx| e.show_tag(tag, window, cx));
        cx.notify();
    }
}
