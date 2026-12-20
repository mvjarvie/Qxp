//! The editor as a tab page, the way Settings or What's new are.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Focusable as _, Window, div};

use super::Workspace;
use super::pages::Owner;
use crate::qxp::EditFile;
use crate::qxp::editor::Editor;
use crate::theme;

pub(crate) struct EditorPage {
    /// The file's name, for the tab and the title row.
    name: String,
    pub(crate) view: gpui::Entity<Editor>,
    pub(crate) owner: Owner,
}

impl EditorPage {
    pub(crate) fn name(&self) -> String {
        self.name.clone()
    }
}

impl Workspace {
    pub(crate) fn qxp_edit(&mut self, _: &EditFile, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.active_view().read(cx).selected_targets();
        let [(path, _)] = targets.as_slice() else {
            return;
        };
        let path = path.clone();
        if path.is_file() {
            self.edit_file(path, window, cx);
        }
    }

    pub(crate) fn edit_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let open = self
            .pages
            .editors
            .iter()
            .find(|p| p.view.read(cx).path == path);
        let existing = open.map(|p| p.owner.clone());
        if self.go_to_page(existing.as_ref(), window, cx) {
            self.focus_editor(window, cx);
            return;
        }
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let view = cx.new(|cx| Editor::new(path, cx));
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        self.open_page_tab(window, cx);
        let owner = self.owner_here(true, cx);
        self.pages.editors.push(EditorPage { name, view, owner });
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn shown_editor(&self) -> Option<&EditorPage> {
        self.pages.editors.iter().find(|p| self.shows(&p.owner))
    }

    pub(crate) fn editor_open(&self) -> bool {
        self.shown_editor().is_some()
    }

    pub(crate) fn editor_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        self.shown_editor().map(|p| p.view.focus_handle(cx))
    }

    fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.editor_focus(cx) {
            window.focus(&focus, cx);
        }
    }

    /// Called before paint: drops the editors whose tab is gone or went elsewhere (their unsaved
    /// text stays in its draft).
    pub(crate) fn editor_follow_navigation(&mut self, cx: &App) {
        let mut editors = std::mem::take(&mut self.pages.editors);
        editors.retain(|p| self.owner_alive(&p.owner, cx));
        self.pages.editors = editors;
    }

    /// Framed like What's new: a title row with the window buttons, the editor on the paper.
    pub(crate) fn render_editor_page(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let page = self.shown_editor()?;
        let top_bar = div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_2())
            .pr(theme::s_8())
            .children(Self::page_lead(cx))
            .child(
                div()
                    .flex_none()
                    .px(theme::s_8())
                    .font_weight(theme::FW_STRONG)
                    .child(page.name()),
            )
            .child(super::drag_area("qxp-editor-drag", cx).flex_1().h_full())
            .children(Self::page_caption(window, cx));
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(top_bar)
                .children(self.tab_strip_under_bar(window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .mr(theme::paper_gap())
                        .mb(theme::paper_gap())
                        .rounded(theme::r_paper())
                        .bg(theme::paper())
                        .shadow(theme::elev_2())
                        .overflow_hidden()
                        .child(page.view.clone()),
                )
                .into_any_element(),
        )
    }
}
