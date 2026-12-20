//! The editor as a tab page, the way Settings or What's new are.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Context, EntityId, Focusable as _, Window, div};
use rust_i18n::t;

use super::Workspace;
use super::pages::Owner;
use crate::components::{Button, Dialog, DialogButtons};
use crate::qxp::EditFile;
use crate::qxp::editor::{Editor, OpenFile};
use crate::settings::QxpOnClose;
use crate::theme;

/// A close held until the user says what to do with a file's unsaved changes.
pub(crate) struct Unsaved {
    /// The pane whose editor is asked about.
    view: EntityId,
    /// The side of a split tab being closed; `None` for the whole tab.
    side: Option<usize>,
    focus: gpui::FocusHandle,
}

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
        // A link to another document was followed.
        cx.subscribe_in(&view, window, |this, _, open: &OpenFile, window, cx| {
            this.edit_file(open.0.clone(), window, cx);
        })
        .detach();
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
    pub(crate) fn editor_follow_navigation(&mut self, cx: &mut Context<Self>) {
        let mut editors = std::mem::take(&mut self.pages.editors);
        let autosave = Self::on_close(cx) == QxpOnClose::Save;
        editors.retain(|p| {
            let alive = self.owner_alive(&p.owner, cx);
            if !alive && autosave {
                // Navigated away: deferred, as nothing may be updated while painting.
                let view = p.view.clone();
                cx.defer(move |cx| {
                    view.update(cx, Editor::save_unasked);
                });
            }
            alive
        });
        self.pages.editors = editors;
    }

    fn on_close(cx: &App) -> QxpOnClose {
        crate::qxp::setting(cx, |s| s.qxp_on_close)
    }

    /// Asked before the panes `views` close. True when the close must wait for the user's
    /// answer; the dialog then runs it again.
    pub(super) fn hold_unsaved(
        &mut self,
        views: &[EntityId],
        side: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mode = Self::on_close(cx);
        let unsaved: Vec<_> = self
            .pages
            .editors
            .iter()
            .filter(|p| views.contains(&p.owner.view) && p.view.read(cx).dirty())
            .map(|p| (p.owner.view, p.view.clone()))
            .collect();
        for (view, editor) in unsaved {
            let ask = match mode {
                QxpOnClose::Keep => false,
                QxpOnClose::Ask => true,
                // Changed outside, or it can't be written: the user decides.
                QxpOnClose::Save => !editor.update(cx, Editor::save_unasked),
            };
            if ask {
                // One question at a time: the other tabs stay open.
                if self.pages.unsaved.is_none() {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    self.pages.unsaved = Some(Unsaved { view, side, focus });
                    cx.notify();
                }
                return true;
            }
        }
        false
    }

    /// The dialog's answer: `save` of `None` cancels the close.
    fn answer_unsaved(&mut self, save: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Unsaved { view, side, .. }) = self.pages.unsaved.take() else {
            return;
        };
        cx.notify();
        let editor = self.pages.editors.iter().find(|p| p.owner.view == view);
        let (Some(save), Some(editor)) = (save, editor.map(|p| p.view.clone())) else {
            self.focus_active(window, cx);
            self.focus_editor(window, cx);
            return;
        };
        let done = editor.update(cx, |e, cx| {
            if save {
                // A change made outside refuses once; "Save" asked for it, so write over it.
                if !e.save_unasked(cx) {
                    e.save(cx);
                    e.save(cx);
                }
                !e.dirty()
            } else {
                e.discard();
                true
            }
        });
        let tab = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.view.entity_id() == view));
        match tab {
            // The editor's status says why it wasn't saved; the tab stays.
            Some(ix) if done => match side {
                Some(side) => self.close_pane(ix, side, window, cx),
                None => self.close_tab(ix, window, cx),
            },
            _ => self.focus_active(window, cx),
        }
    }

    pub(super) fn render_unsaved(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let asked = self.pages.unsaved.as_ref()?;
        let name = self
            .pages
            .editors
            .iter()
            .find(|p| p.owner.view == asked.view)?
            .name();
        let button = |id: &'static str, label: std::borrow::Cow<'static, str>, save| {
            Button::new(id, label.into_owned()).on_click(cx.listener(
                move |this, _: &ClickEvent, window, cx| this.answer_unsaved(save, window, cx),
            ))
        };
        Some(
            Dialog::new("qxp-unsaved", t!("qxp.unsaved.title").into_owned())
                .message(t!("qxp.unsaved.body", name = name).into_owned())
                .focus_scope(&asked.focus)
                .track_focus(&asked.focus)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    // On a button, Enter presses that one.
                    let on_panel = this
                        .pages
                        .unsaved
                        .as_ref()
                        .is_some_and(|u| u.focus.is_focused(window));
                    match event.keystroke.key.as_str() {
                        "escape" => this.answer_unsaved(None, window, cx),
                        "enter" if on_panel => this.answer_unsaved(Some(true), window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .buttons(
                    DialogButtons::new(
                        button("qxp-unsaved-cancel", t!("confirm.cancel"), None),
                        button("qxp-unsaved-save", t!("qxp.unsaved.save"), Some(true)),
                    )
                    .between(button(
                        "qxp-unsaved-discard",
                        t!("qxp.unsaved.discard"),
                        Some(false),
                    )),
                )
                .into_any_element(),
        )
    }

    /// The paper holds it all: the pane's own path bar with the file as its last piece (Back,
    /// where a folder has Up, and the file's tools beside it), then the editor.
    pub(crate) fn render_editor_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let page = self.shown_editor()?;
        let under = self
            .tabs
            .iter()
            .flat_map(|t| t.panes.iter())
            .find(|p| p.view.entity_id() == page.owner.view)?
            .view
            .clone();
        // With the tabs in the title bar, its row has the window buttons.
        let trailing = (!Self::tabs_in_title(cx)).then(|| {
            let buttons = if crate::qxp::bar::enabled() {
                crate::qxp::bar::window_corner(window, theme::surface()).into_any_element()
            } else {
                crate::explorer::caption_buttons(window).into_any_element()
            };
            div()
                .flex_none()
                .flex()
                .items_center()
                .child(
                    super::drag_area("qxp-editor-drag", cx)
                        .w(theme::s_32())
                        .h_full(),
                )
                .child(buttons)
                .into_any_element()
        });
        // Back is closing: it saves, asks or leaves the text, as Ctrl+W does.
        let back = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .children(Self::page_lead(cx))
            .child(crate::explorer::ghost_button(
                "qxp-back",
                crate::assets::Icon::ArrowUp,
                true,
                t!("nav.up"),
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_active(&super::CloseTab, window, cx);
                }),
            ))
            .into_any_element();
        let tools = page.view.update(cx, |e, cx| e.render_tools(window, cx));
        let file = page.view.read(cx).path.clone();
        let row = under.update(cx, |e, cx| {
            e.render_editor_path_row(file, back, tools, trailing, window, cx)
        });
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .children(self.tab_strip_under_bar(window, cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .mr(theme::paper_gap())
                        .mb(theme::paper_gap())
                        .rounded(theme::r_paper())
                        .bg(theme::paper())
                        .shadow(theme::elev_2())
                        .overflow_hidden()
                        .child(row)
                        .child(div().flex_1().min_h_0().child(page.view.clone())),
                )
                .into_any_element(),
        )
    }
}
