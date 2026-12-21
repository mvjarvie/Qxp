//! The editor as a tab page, the way Settings or What's new are.

use std::path::PathBuf;

use arke_core::archive_path::{ArchivePath, in_archive};
use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Context, EntityId, Focusable as _, Window, div};
use rust_i18n::t;

use super::Workspace;
use super::pages::Owner;
use crate::components::{Button, Dialog, DialogButtons, IconButton, IconButtonSize};
use crate::qxp::EditFile;
use crate::qxp::editor::{Editor, Find, OpenFile};
use crate::qxp::packed::{Keeper, Packed};
use crate::qxp::viewer::{self, StepPacked, Viewer};
use crate::settings::QxpOnClose;
use crate::theme;
use crate::workspace::TooltipBelowExt as _;

/// A close held until the user says what to do with a file's unsaved changes.
pub(crate) struct Unsaved {
    /// The pane whose editor is asked about.
    view: EntityId,
    /// The side of a split tab being closed; `None` for the whole tab.
    side: Option<usize>,
    /// The folder to go to instead of closing.
    to: Option<PathBuf>,
    focus: gpui::FocusHandle,
}

/// What shows the file: text to edit, or a picture or PDF.
#[derive(Clone)]
pub(crate) enum DocView {
    Text(gpui::Entity<Editor>),
    Sheet(gpui::Entity<Viewer>),
}

impl DocView {
    fn path(&self, cx: &App) -> PathBuf {
        match self {
            Self::Text(e) => e.read(cx).path.clone(),
            Self::Sheet(v) => v.read(cx).path.clone(),
        }
    }

    fn id(&self) -> EntityId {
        match self {
            Self::Text(e) => e.entity_id(),
            Self::Sheet(v) => v.entity_id(),
        }
    }

    fn dirty(&self, cx: &App) -> bool {
        match self {
            Self::Text(e) => e.read(cx).dirty(),
            Self::Sheet(v) => v.read(cx).dirty(),
        }
    }

    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        match self {
            Self::Text(e) => e.focus_handle(cx),
            Self::Sheet(v) => v.focus_handle(cx),
        }
    }

    /// False: it wasn't saved (changed outside, or it can't be written).
    fn save_unasked(&self, cx: &mut App) -> bool {
        match self {
            Self::Text(e) => e.update(cx, Editor::save_unasked),
            // It would ask for another place.
            Self::Sheet(v) if v.read(cx).fixed() => !v.read(cx).dirty(),
            Self::Sheet(v) => v.update(cx, Viewer::save),
        }
    }

    fn keep_in(&self, packed: &Packed, cx: &mut App) {
        match self {
            Self::Text(e) => e.update(cx, |e, _| e.keep_in(packed)),
            Self::Sheet(v) => v.update(cx, |v, _| v.keep_in(packed)),
        }
    }

    /// Tells something in the document. False: it is closed.
    fn teller(&self) -> Teller {
        match self {
            Self::Text(e) => {
                let e = e.downgrade();
                Box::new(move |said, cx| e.update(cx, |e, cx| e.say(said, cx)).is_ok())
            }
            Self::Sheet(v) => {
                let v = v.downgrade();
                Box::new(move |said, cx| v.update(cx, |v, cx| v.say(said, cx)).is_ok())
            }
        }
    }

    /// "Save" was asked for.
    fn save(&self, cx: &mut App) -> bool {
        match self {
            Self::Text(e) => e.update(cx, |e, cx| {
                // A change made outside refuses once; "Save" asked for it, so write over it.
                if !e.save_unasked(cx) {
                    e.save(cx);
                    e.save(cx);
                }
                !e.dirty()
            }),
            Self::Sheet(v) => v.update(cx, Viewer::save),
        }
    }

    fn discard(&self, cx: &mut App) {
        match self {
            Self::Text(e) => e.update(cx, |e, cx| e.discard(cx)),
            Self::Sheet(v) => v.update(cx, |v, _| v.discard()),
        }
    }
}

/// Says something in a document; false once that is closed.
type Teller = Box<dyn Fn(String, &mut App) -> bool>;

pub(crate) struct EditorPage {
    pub(crate) view: DocView,
    pub(crate) owner: Owner,
    /// The file's name, for the tab: another picture of the folder may take the first's place.
    name: std::rc::Rc<std::cell::RefCell<String>>,
    /// What puts it back in its archive, for a file of one.
    keeper: Option<gpui::Entity<Keeper>>,
}

impl EditorPage {
    pub(crate) fn name(&self) -> String {
        self.name.borrow().clone()
    }

    /// Where the file is: in its archive, for the copy of one.
    fn place(&self, cx: &App) -> PathBuf {
        let path = self.view.path(cx);
        let packed = self.keeper.as_ref().map(|k| &k.read(cx).packed);
        match packed.filter(|packed| packed.file == path) {
            Some(packed) => packed.place.clone(),
            None => path,
        }
    }
}

fn name_of(path: &std::path::Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

impl Workspace {
    pub(crate) fn qxp_edit(&mut self, _: &EditFile, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.active_view().read(cx).selected_targets();
        let [(path, _)] = targets.as_slice() else {
            return;
        };
        let path = path.clone();
        if in_archive(&path) || path.is_file() {
            self.edit_file(path, window, cx);
        }
    }

    pub(crate) fn edit_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // One spelling for a place in an archive.
        let path = arke_core::site::canonical(path);
        let open = self.pages.editors.iter().find(|p| p.place(cx) == path);
        let existing = open.map(|p| p.owner.clone());
        if self.go_to_page(existing.as_ref(), window, cx) {
            self.focus_editor(window, cx);
            return;
        }
        if in_archive(&path) {
            // It comes back to `edit_packed` once it is unpacked.
            let pane = self.active_view().clone();
            pane.update(cx, |pane, cx| pane.edit_packed(path, None, cx));
            return;
        }
        self.show_file(path, None, window, cx);
    }

    /// The copy of a file in an archive is there: in a tab, or in the place of the picture that
    /// the pane `over` shows.
    pub(super) fn edit_packed(
        &mut self,
        packed: Packed,
        over: Option<EntityId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = packed.file.clone();
        if over.is_none() {
            self.show_file(file, Some(packed), window, cx);
            return;
        }
        let page = self
            .pages
            .editors
            .iter()
            .position(|p| Some(p.owner.view) == over);
        let Some(page) = page else { return };
        let view = self.pages.editors[page].view.clone();
        let keeper = self.keeper(packed, &view, cx);
        self.pages.editors[page].keeper = Some(keeper);
        if let DocView::Sheet(sheet) = view {
            sheet.update(cx, |v, cx| v.open(file, cx));
        }
    }

    fn keeper(
        &self,
        packed: Packed,
        view: &DocView,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<Keeper> {
        view.keep_in(&packed, cx);
        let pane = self.active_view().downgrade();
        let services = &self.active_view().read(cx).services;
        let fs = std::sync::Arc::clone(&services.fs);
        let shell = std::sync::Arc::clone(&services.shell);
        let teller = view.teller();
        let tell = Box::new(move |said: String, failed: bool, cx: &mut App| {
            if !teller(said.clone(), cx) && failed {
                let _ = pane.update(cx, |pane, _| pane.ask_shell("qxp-unsaved", |_| Err(said)));
            }
        });
        cx.new(|cx| Keeper::new(packed, fs, shell, tell, cx))
    }

    /// The picture `view` shows is in an archive: the one `by` places on takes its place.
    fn step_packed(&self, view: EntityId, by: isize, cx: &Context<Self>) {
        let Some(page) = self.pages.editors.iter().find(|p| p.view.id() == view) else {
            return;
        };
        let (place, over) = (page.place(cx), page.owner.view);
        let under = self.active_view().clone();
        let fs = std::sync::Arc::clone(&under.read(cx).services.fs);
        cx.spawn(async move |_, cx| {
            let next = cx
                .background_executor()
                .spawn(async move {
                    let folder = ArchivePath::from_path(&place)?.parent_inside()?;
                    let files = fs.read_dir(&folder.to_path()).ok()?.flatten();
                    let files = files
                        .filter(|e| !e.is_dir_like())
                        .map(|e| folder.join(&e.name).to_path())
                        .collect();
                    viewer::beside(&place, files, by)
                })
                .await;
            if let Some(next) = next {
                under.update(cx, |pane, cx| pane.edit_packed(next, Some(over), cx));
            }
        })
        .detach();
    }

    /// `view` may have been saved: its archive gets it.
    fn keep_packed(&self, view: EntityId, cx: &mut Context<Self>) {
        let page = self.pages.editors.iter().find(|p| p.view.id() == view);
        if let Some(keeper) = page.and_then(|p| p.keeper.clone()) {
            keeper.update(cx, Keeper::send);
        }
    }

    fn show_file(
        &mut self,
        path: PathBuf,
        packed: Option<Packed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = std::rc::Rc::new(std::cell::RefCell::new(name_of(&path)));
        let view = if viewer::shows(&path) {
            let shell = std::sync::Arc::clone(&self.active_view().read(cx).services.shell);
            let view = cx.new(|cx| Viewer::new(path, shell, cx));
            let shown = std::rc::Rc::clone(&name);
            cx.observe(&view, move |this, view, cx| {
                *shown.borrow_mut() = name_of(&view.read(cx).path);
                this.keep_packed(view.entity_id(), cx);
                cx.notify();
            })
            .detach();
            cx.subscribe(&view, |this, view, step: &StepPacked, cx| {
                this.step_packed(view.entity_id(), step.0, cx);
            })
            .detach();
            DocView::Sheet(view)
        } else {
            let view = cx.new(|cx| Editor::new(path, cx));
            cx.observe(&view, |this, view, cx| {
                this.keep_packed(view.entity_id(), cx);
                cx.notify();
            })
            .detach();
            // A link to another document was followed.
            cx.subscribe_in(&view, window, |this, _, open: &OpenFile, window, cx| {
                this.edit_file(open.0.clone(), window, cx);
            })
            .detach();
            DocView::Text(view)
        };
        let keeper = packed.map(|packed| self.keeper(packed, &view, cx));
        self.open_page_tab(window, cx);
        let owner = self.owner_here(true, cx);
        let id = view.id();
        self.pages.editors.push(EditorPage {
            view,
            owner,
            name,
            keeper,
        });
        // What an earlier run couldn't put in the archive.
        self.keep_packed(id, cx);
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

    /// Opens the search of the file shown with `text` looked for already, from the top.
    pub(super) fn find_text_in_file(
        &self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.shown_editor().map(|p| &p.view) {
            Some(DocView::Text(e)) => e.update(cx, |e, cx| e.find_text(text, window, cx)),
            Some(DocView::Sheet(v)) => v.update(cx, |v, cx| v.find_text(text, window, cx)),
            None => {}
        }
    }

    /// Opens the search of the file shown, in its path box. False: there is no file.
    pub(super) fn find_in_file(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.shown_editor() else {
            return false;
        };
        match &page.view {
            DocView::Text(e) => e.update(cx, |e, cx| e.open_find(&Find, window, cx)),
            DocView::Sheet(v) => v.update(cx, |v, cx| v.open_find(&Find, window, cx)),
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn picture_zoom(&self, cx: &App) -> Option<f32> {
        match &self.shown_editor()?.view {
            DocView::Sheet(v) => Some(v.read(cx).scale()),
            DocView::Text(_) => None,
        }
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
            if !alive && (autosave || p.keeper.is_some()) {
                // Navigated away: deferred, as nothing may be updated while painting.
                let (view, keeper) = (p.view.clone(), p.keeper.clone());
                cx.defer(move |cx| {
                    if autosave {
                        view.save_unasked(cx);
                    }
                    if let Some(keeper) = keeper {
                        keeper.update(cx, Keeper::send);
                    }
                });
            }
            alive
        });
        self.pages.editors = editors;
    }

    /// Closes the file shown to go to the folder `to`: saved, asked about or left as closing its
    /// tab does. Its own folder is shown where the file was opened, else here. False: there is
    /// nothing left to do, or it waits for the user's answer.
    pub(super) fn leave_file(
        &mut self,
        to: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ix) = self.pages.editors.iter().position(|p| self.shows(&p.owner)) else {
            return true;
        };
        let view = self.pages.editors[ix].owner.view;
        if self.hold_unsaved(&[view], None, window, cx) {
            if let Some(asked) = self.pages.unsaved.as_mut().filter(|u| u.view == view) {
                asked.to = Some(to.to_path_buf());
            }
            return false;
        }
        let left = self.pages.editors.remove(ix);
        if let Some(keeper) = left.keeper {
            keeper.update(cx, Keeper::send);
        }
        let pane = self.active_view().clone();
        pane.update(cx, |pane, _| pane.file_left());
        let same = pane
            .read(cx)
            .display_path()
            .is_some_and(|here| crate::explorer::same_folder(here, to));
        if same && self.opener_has_folder(&left.owner, cx) {
            self.dismiss_page(&left.owner, window, cx);
            return false;
        }
        cx.notify();
        true
    }

    /// Back from the file shown to its folder.
    fn back_to_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.active_view().read(cx).display_path();
        if let Some(folder) = folder.map(std::path::Path::to_path_buf) {
            self.navigate_active(folder, window, cx);
        }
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
            .filter(|p| views.contains(&p.owner.view) && p.view.dirty(cx))
            .map(|p| (p.owner.view, p.view.clone()))
            .collect();
        for (view, editor) in unsaved {
            let ask = match mode {
                // What is drawn on a picture has no draft to be kept in.
                QxpOnClose::Keep => matches!(editor, DocView::Sheet(_)),
                QxpOnClose::Ask => true,
                // Changed outside, or it can't be written: the user decides.
                QxpOnClose::Save => !editor.save_unasked(cx),
            };
            if ask {
                // One question at a time: the other tabs stay open.
                if self.pages.unsaved.is_none() {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    self.pages.unsaved = Some(Unsaved {
                        view,
                        side,
                        to: None,
                        focus,
                    });
                    cx.notify();
                }
                return true;
            }
        }
        false
    }

    /// The dialog's answer: `save` of `None` cancels the close.
    fn answer_unsaved(&mut self, save: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Unsaved { view, side, to, .. }) = self.pages.unsaved.take() else {
            return;
        };
        cx.notify();
        let editor = self.pages.editors.iter().find(|p| p.owner.view == view);
        let (Some(save), Some(editor)) = (save, editor.map(|p| p.view.clone())) else {
            self.focus_active(window, cx);
            self.focus_editor(window, cx);
            return;
        };
        let done = if save {
            editor.save(cx)
        } else {
            editor.discard(cx);
            true
        };
        if let Some(to) = to.filter(|_| done) {
            self.navigate_active(to, window, cx);
            return;
        }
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

    /// The right end of a document's row: what moves the window, and what closes it or, with the
    /// tabs as icons, goes back to the folder.
    fn file_corner(window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let buttons = if crate::qxp::bar::enabled() && theme::sidebar_collapsed() {
            // The tabs are only icons: what closes the window is the way back.
            crate::explorer::ghost_button(
                "qxp-leave",
                crate::assets::Icon::ArrowLeft,
                true,
                t!("nav.back"),
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    crate::qxp::bar::hold_close();
                    this.back_to_folder(window, cx);
                }),
            )
            .into_any_element()
        } else if crate::qxp::bar::enabled() {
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
        let trailing = (!Self::tabs_in_title(cx)).then(|| Self::file_corner(window, cx));
        // Back closes the file: it saves, asks or leaves the text, as Ctrl+W does.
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
                    this.back_to_folder(window, cx);
                }),
            ))
            .into_any_element();
        let (can_find, search, tools, shown) = match &page.view {
            DocView::Text(e) => (
                e.read(cx).searchable(),
                e.update(cx, |e, cx| e.render_search(window, cx)),
                e.update(cx, |e, cx| e.render_tools(window, cx)),
                e.clone().into_any_element(),
            ),
            DocView::Sheet(v) => (
                v.read(cx).searchable(),
                v.update(cx, |v, cx| v.render_search(window, cx)),
                v.update(cx, |v, cx| v.render_tools(window, cx)),
                v.clone().into_any_element(),
            ),
        };
        let finder = can_find.then(|| {
            let tip = crate::commands::with_key(t!("qxp.editor.find"), "focus_filter", cx);
            IconButton::new("path-search", crate::assets::Icon::Search, tip.clone())
                .size(IconButtonSize::Compact)
                .into_div()
                .tooltip_below(tip)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    // Not a click on the bar, which would start editing the path.
                    cx.stop_propagation();
                    this.find_in_file(window, cx);
                }))
                .into_any_element()
        });
        let file = page.place(cx);
        let row = under.update(cx, |e, cx| {
            e.set_file_finder(finder);
            e.render_editor_path_row(file, back, search, tools, trailing, window, cx)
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
                        .child(div().flex_1().min_h_0().child(shown)),
                )
                .into_any_element(),
        )
    }
}
