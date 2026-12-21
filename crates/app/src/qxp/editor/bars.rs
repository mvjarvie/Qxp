//! What goes around the text: its tools in the window's bar, search and replace, the headings,
//! the notices and a script's output.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable as _, MouseButton, Pixels, Point,
    Render, Window, canvas, div, prelude::*, px,
};
use rust_i18n::t;

use super::super::bar::{self, small_tool};
use super::super::family::Family;
use super::super::markdown;
use super::run::State;
use super::{Editor, Find, FindNext, FindPrevious, GoToLine, Replace, Strip, TOOLS_H, ToggleView};
use crate::assets::Icon;
use crate::components::{Button, ButtonVariant, IconButton, field};
use crate::qxp::setting;
use crate::settings::{QxpOnClose, Settings};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::workspace::TooltipBelowExt as _;

/// Where the search goes on from: what is chosen (also looked at), after it or before it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Seek {
    Here,
    Next,
    Back,
}

type Look = fn(gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div>;

impl Editor {
    /// What the bar says before the tools: the encoding, where the caret is or how many words
    /// there are, and what is going on.
    pub(crate) fn note(&self) -> String {
        let format = self.format.map_or("", |f| f.encoding.label());
        let place = if self.grid_shown() || self.format.is_none() {
            String::new()
        } else if self.family.prose() {
            t!("qxp.editor.words", n = self.words).into_owned()
        } else {
            let caret = self.buffer.caret();
            let line = self.line_of(caret);
            let start = self.layout.lines.get(line).map_or(0, |l| l.start);
            let column = self.buffer.text()[start..caret].chars().count() + 1;
            format!("{}:{column}", line + 1)
        };
        let state = if self.read_only {
            t!("qxp.editor.read_only").into_owned()
        } else if self.dirty() {
            t!("qxp.editor.unsaved").into_owned()
        } else {
            String::new()
        };
        if self.read_only {
            // Why nothing can be typed, before what a narrow bar cuts.
            return [state, self.status.clone()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("  ·  ");
        }
        [format, &place, &state, &self.status]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ")
    }

    /// One button of the bar, with its name as a tooltip.
    fn tool(
        id: &'static str,
        icon: Icon,
        label: std::borrow::Cow<'static, str>,
        lit: bool,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let label = label.into_owned();
        IconButton::new(id, icon, label.clone())
            .selected(lit)
            .into_div()
            .tooltip_below(label)
            .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
            .into_any_element()
    }

    fn set(change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| s.update(change, cx));
        cx.notify();
    }

    /// The tools only this kind of file has.
    #[expect(clippy::too_many_lines, reason = "one short piece for each kind")]
    fn own_tools(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let can = self.editable();
        match self.family {
            Family::Markdown | Family::Table => {
                out.push(Self::tool(
                    "qxp-pretty",
                    if self.family == Family::Table {
                        Icon::ViewGrid
                    } else {
                        Icon::Preview
                    },
                    t!("qxp.editor.pretty"),
                    self.pretty,
                    cx,
                    |this, window, cx| this.toggle_view(&ToggleView, window, cx),
                ));
                if self.family == Family::Markdown {
                    out.push(Self::tool(
                        "qxp-contents",
                        Icon::Menu,
                        t!("qxp.editor.contents"),
                        self.contents,
                        cx,
                        |this, _, cx| {
                            this.contents = !this.contents;
                            cx.notify();
                        },
                    ));
                } else if self.grid_shown() && can {
                    out.push(Self::tool(
                        "qxp-add-row",
                        Icon::Plus,
                        t!("qxp.editor.add_row"),
                        false,
                        cx,
                        |this, _, cx| this.add_row(cx),
                    ));
                    out.push(Self::tool(
                        "qxp-delete-row",
                        Icon::Trash,
                        t!("qxp.editor.delete_row"),
                        false,
                        cx,
                        |this, _, cx| this.delete_row(cx),
                    ));
                }
            }
            Family::Script => {
                let (icon, label) = if self.running() {
                    (Icon::Pause, t!("qxp.run.stop"))
                } else {
                    (Icon::PlayBadge, t!("qxp.run.run"))
                };
                let running = self.running();
                out.push(Self::tool(
                    "qxp-run",
                    icon,
                    label,
                    running,
                    cx,
                    |this, window, cx| this.run_script(&super::Run, window, cx),
                ));
            }
            Family::Data if self.is_json() && can => {
                out.push(Self::tool(
                    "qxp-format",
                    Icon::Density,
                    t!("qxp.editor.format"),
                    false,
                    cx,
                    |this, _, cx| this.format_json(cx),
                ));
                out.push(Self::tool(
                    "qxp-compact",
                    Icon::Zip,
                    t!("qxp.editor.compact"),
                    false,
                    cx,
                    |this, _, cx| this.compact_json(cx),
                ));
            }
            Family::Log => out.push(Self::tool(
                "qxp-follow",
                Icon::History,
                t!("qxp.editor.follow"),
                self.tail,
                cx,
                |this, _, cx| {
                    this.tail = !this.tail;
                    this.to_end = this.tail;
                    cx.notify();
                },
            )),
            _ => {}
        }
        if self.env {
            out.push(Self::tool(
                "qxp-secrets",
                Icon::EyeOff,
                t!("qxp.editor.hide_values"),
                !self.secrets,
                cx,
                |this, _, cx| {
                    this.secrets = !this.secrets;
                    cx.notify();
                },
            ));
        }
        if !self.family.prose() && !self.grid_shown() {
            let wrap = setting(cx, |s| s.qxp_wrap);
            out.push(Self::tool(
                "qxp-wrap",
                Icon::ViewFlow,
                t!("qxp.settings.wrap"),
                wrap,
                cx,
                |_, _, cx| Self::set(|s| s.qxp_wrap = !s.qxp_wrap, cx),
            ));
        }
        out
    }

    /// The file's tools, at the end of the pane row where a folder has its own (the path bar,
    /// with the file as its last piece, is the folder's: `Explorer::render_editor_path_row`).
    pub(crate) fn render_tools(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let can = self.editable();
        // Saved by itself: no button for it.
        // Only while there is something to save: its going away says it was saved.
        let saves = can && setting(cx, |s| s.qxp_on_close) != QxpOnClose::Save && self.dirty();
        // A narrow window keeps the path and the tools.
        let roomy = window.viewport_size().width > theme::scaled_px(900.);
        let note = div()
            .max_w(theme::scaled_px(if roomy { 260. } else { 90. }))
            .truncate()
            .text_size(theme::fs_12())
            .text_color(theme::text_muted())
            .child(self.note());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .child(note)
            .children(
                self.format
                    .is_some()
                    .then(|| self.own_tools(cx))
                    .into_iter()
                    .flatten(),
            )
            .when(saves, |d| {
                d.child(Self::tool(
                    "qxp-save",
                    Icon::Check,
                    t!("qxp.unsaved.save"),
                    false,
                    cx,
                    |this, _, cx| this.save(cx),
                ))
            })
            .when(can, |d| {
                d.child(Self::tool(
                    "qxp-undo",
                    Icon::Undo,
                    t!("menu.undo"),
                    false,
                    cx,
                    |this, _, cx| this.undo(false, cx),
                ))
                .child(Self::tool(
                    "qxp-redo",
                    Icon::Redo,
                    t!("qxp.editor.redo"),
                    false,
                    cx,
                    |this, _, cx| this.undo(true, cx),
                ))
            })
            .into_any_element()
    }

    /// Between the document as it reads and its text, the caret in the same place.
    fn toggle_view(&mut self, _: &ToggleView, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.family, Family::Markdown | Family::Table) {
            return;
        }
        if self.grid_shown() {
            self.grid_step(0, 0, window, cx);
        }
        self.pretty = !self.pretty;
        self.strip = None;
        self.needle = None;
        self.follow = true;
        let raw = !self.pretty;
        Self::set(|s| s.qxp_raw = raw, cx);
        window.focus(&self.focus, cx);
    }

    // --- Search, replace and going to a line ---

    pub(super) fn close_strip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.strip = None;
        self.needle = None;
        self.follow = true;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Only the lines with this text are shown.
    pub(super) fn filtering(&self, _: &App) -> Option<String> {
        match &self.strip {
            Some(Strip::Find { filter: true, .. }) => self.needle.clone().filter(|n| !n.is_empty()),
            _ => None,
        }
    }

    pub(crate) const fn searchable(&self) -> bool {
        self.format.is_some()
    }

    pub(crate) fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.searchable() {
            self.open_search(false, window, cx);
        }
    }

    /// Qxp: the file was found by a search of its contents. Its search opens with that text, at
    /// the first place it is, from the top.
    pub(crate) fn find_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.searchable() {
            return;
        }
        self.open_search(false, window, cx);
        if let Some(Strip::Find { find, .. }) = &self.strip {
            find.update(cx, |input, cx| {
                input.set_text(text.to_owned(), cx);
                input.select_all_text(cx);
            });
        }
        self.needle = Some(text.to_owned());
        self.buffer.select(0..0);
        self.search(Seek::Here, cx);
    }

    fn open_replace(&mut self, _: &Replace, window: &mut Window, cx: &mut Context<Self>) {
        if !self.grid_shown() && self.editable() {
            self.open_search(true, window, cx);
        }
    }

    fn open_search(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buffer.selected();
        let selected =
            (!selected.contains('\n') && !selected.is_empty()).then(|| selected.to_owned());
        if !matches!(self.strip, Some(Strip::Find { .. })) {
            let find = cx.new(|cx| TextInput::new(t!("qxp.editor.find").into_owned(), cx));
            let events = cx.subscribe_in(&find, window, Self::on_find);
            self.strip = Some(Strip::Find {
                find,
                replace: None,
                filter: false,
                _events: vec![events],
            });
        }
        let Some(Strip::Find {
            find,
            replace,
            _events: events,
            ..
        }) = &mut self.strip
        else {
            return;
        };
        if replacing && replace.is_none() {
            let input = cx.new(|cx| TextInput::new(t!("qxp.editor.replace").into_owned(), cx));
            events.push(cx.subscribe_in(&input, window, Self::on_replace));
            *replace = Some(input);
        }
        let find = find.clone();
        find.update(cx, |input, cx| {
            if let Some(selected) = selected {
                input.set_text(selected, cx);
            }
            input.select_all_text(cx);
        });
        self.needle = Some(find.read(cx).text().to_owned());
        window.focus(&find.focus_handle(cx), cx);
        cx.notify();
    }

    fn on_find(
        &mut self,
        input: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // What is typed is looked for from where the last match starts.
            InputEvent::Changed => {
                self.needle = Some(input.read(cx).text().to_owned());
                self.search(Seek::Here, cx);
            }
            InputEvent::Confirm => self.search(Seek::Next, cx),
            InputEvent::Cancel => self.close_strip(window, cx),
        }
    }

    fn on_replace(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed => {}
            InputEvent::Confirm => self.replace_one(cx),
            InputEvent::Cancel => self.close_strip(window, cx),
        }
    }

    fn search(&mut self, way: Seek, cx: &mut Context<Self>) {
        let Some(needle) = &self.needle else { return };
        if self.grid_shown() {
            let needle = needle.clone();
            self.find_cell(&needle, way);
            cx.notify();
            return;
        }
        let at = self.buffer.selection();
        let (from, back) = match way {
            Seek::Here => (at.start, false),
            Seek::Next => (at.end, false),
            Seek::Back => (at.start, true),
        };
        if let Some(found) = self.buffer.find(needle, from, back) {
            self.buffer.one_caret();
            self.buffer.select(found);
            self.follow = true;
            self.centre = true;
            self.unfold_caret();
        }
        cx.notify();
    }

    fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.search(Seek::Next, cx);
    }

    fn find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.search(Seek::Back, cx);
    }

    /// What to write in place of the matches.
    fn replacement(&self, cx: &App) -> Option<String> {
        match &self.strip {
            Some(Strip::Find {
                replace: Some(input),
                ..
            }) if self.editable() => Some(input.read(cx).text().to_owned()),
            _ => None,
        }
    }

    /// The chosen match is replaced and the next one chosen.
    fn replace_one(&mut self, cx: &mut Context<Self>) {
        let (Some(new), Some(needle)) = (self.replacement(cx), self.needle.clone()) else {
            return;
        };
        let at = self.buffer.selection();
        if self.buffer.matches(&needle, at.clone()).first() == Some(&at) {
            self.buffer.insert(&new);
            self.edited(cx);
        }
        self.search(Seek::Next, cx);
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let (Some(new), Some(needle)) = (self.replacement(cx), self.needle.clone()) else {
            return;
        };
        let n = self.buffer.replace_all(&needle, &new);
        if n > 0 {
            self.edited(cx);
        }
        self.status = t!("qxp.editor.replaced", n = n).into_owned();
        cx.notify();
    }

    fn go_to_line(&mut self, _: &GoToLine, window: &mut Window, cx: &mut Context<Self>) {
        if self.grid_shown() || self.format.is_none() {
            return;
        }
        let input = cx.new(|cx| TextInput::new(t!("qxp.editor.go_line").into_owned(), cx));
        let events = cx.subscribe_in(
            &input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Changed => {}
                InputEvent::Cancel => this.close_strip(window, cx),
                InputEvent::Confirm => {
                    let line = input.read(cx).text().trim().parse::<usize>();
                    this.close_strip(window, cx);
                    if let Ok(line) = line {
                        this.go_line(line.saturating_sub(1), cx);
                    }
                }
            },
        );
        window.focus(&input.focus_handle(cx), cx);
        self.strip = Some(Strip::Go {
            input,
            _events: events,
        });
        cx.notify();
    }

    /// The caret at the start of a line (from 0), with the line at the window's top.
    fn go_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let last = self.layout.lines.len().saturating_sub(1);
        let Some(range) = self.layout.lines.get(line.min(last)) else {
            return;
        };
        let at = range.start;
        self.buffer.one_caret();
        self.go(&[at], false);
        if let Some(row) = self.layout.rows.get(self.row_of(at)) {
            self.scroll_y = (row.y - 4. * f64::from(self.sizes.row)).max(0.);
        }
        cx.notify();
    }

    /// How many matches there are: all of the text is read once for each change.
    fn count_found(&self) -> usize {
        let needle = self.needle.as_deref().unwrap_or_default();
        let mut last = self.count.borrow_mut();
        let rev = self.buffer.rev();
        if last.0 != rev || last.1 != needle {
            let all = 0..self.buffer.text().len();
            *last = (
                rev,
                needle.to_owned(),
                self.buffer.matches(needle, all).len(),
            );
        }
        last.2
    }

    /// The search (or the line to go to) in the place of the path, in the window's bar.
    pub(crate) fn render_search(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (input, finding) = match self.strip.as_ref()? {
            Strip::Go { input, .. } => (input, None),
            Strip::Find {
                find,
                replace,
                filter,
                ..
            } => (find, Some((replace.is_some(), *filter))),
        };
        let mut tools = Vec::new();
        if let Some((replacing, filter)) = finding {
            let typed = !input.read(cx).text().is_empty();
            if typed {
                tools.push(bar::found(self.count_found().to_string()));
            }
            tools.push(
                small_tool(
                    "qxp-previous",
                    Icon::ArrowLeft,
                    t!("qxp.editor.previous"),
                    false,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.find_previous(&FindPrevious, window, cx);
                }))
                .into_any_element(),
            );
            tools.push(
                small_tool("qxp-next", Icon::ArrowRight, t!("qxp.editor.next"), false)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.find_next(&FindNext, window, cx);
                    }))
                    .into_any_element(),
            );
            if !self.grid_shown() {
                tools.push(
                    small_tool(
                        "qxp-filter",
                        Icon::ViewList,
                        t!("qxp.editor.filter"),
                        filter,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(Strip::Find { filter, .. }) = &mut this.strip {
                            *filter = !*filter;
                        }
                        this.follow = true;
                        cx.notify();
                    }))
                    .into_any_element(),
                );
                if self.editable() {
                    tools.push(
                        small_tool(
                            "qxp-open-replace",
                            Icon::Rename,
                            t!("qxp.editor.replace"),
                            replacing,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_replace(&Replace, window, cx);
                        }))
                        .into_any_element(),
                    );
                }
            }
        }
        tools.push(
            small_tool("qxp-close-find", Icon::Close, t!("qxp.editor.close"), false)
                .on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.close_strip(window, cx)),
                )
                .into_any_element(),
        );
        Some(
            bar::search_box(input, tools, window, cx)
                // Out of the editor, its keys go on working from here.
                .key_context("QxpEditor")
                .on_action(cx.listener(Self::open_find))
                .on_action(cx.listener(Self::open_replace))
                .on_action(cx.listener(Self::go_to_line))
                .on_action(cx.listener(Self::find_next))
                .on_action(cx.listener(Self::find_previous))
                .into_any_element(),
        )
    }

    /// What to write in place of the matches, under the bar.
    fn render_replace(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Strip::Find {
            replace: Some(input),
            ..
        }) = &self.strip
        else {
            return None;
        };
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(theme::s_4())
                .px(theme::s_12())
                .py(theme::s_4())
                .border_b_1()
                .border_color(theme::line())
                .child(
                    div()
                        .w(theme::scaled_px(220.))
                        .child(field(input, window, cx)),
                )
                .child(
                    Button::new("qxp-replace", t!("qxp.editor.replace").into_owned())
                        .variant(ButtonVariant::Subtle)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.replace_one(cx))),
                )
                .child(
                    Button::new("qxp-replace-all", t!("qxp.editor.replace_all").into_owned())
                        .variant(ButtonVariant::Subtle)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.replace_all(cx))),
                )
                .into_any_element(),
        )
    }

    // --- Around the text ---

    /// The document's headings: a click goes to one.
    fn render_contents(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.contents || self.family != Family::Markdown {
            return None;
        }
        let text = self.buffer.text();
        let headings = markdown::headings(text, &self.layout.lines, &self.layout.parts);
        let here = self.line_of(self.buffer.caret());
        let current = headings.iter().rposition(|h| h.line <= here);
        let rows = headings.into_iter().enumerate().map(|(i, heading)| {
            let line = heading.line;
            div()
                .id(("qxp-heading", i))
                .flex_none()
                .pl(theme::s_8() + theme::s_12() * (heading.level - 1) as f32)
                .pr(theme::s_8())
                .py(theme::s_4())
                .rounded(theme::r_4())
                .truncate()
                .cursor_pointer()
                .when(current == Some(i), |d| d.bg(theme::wash_strong()))
                .when(heading.level == 1, |d| d.font_weight(theme::FW_STRONG))
                .when(heading.level > 2, |d| d.text_color(theme::text_muted()))
                .hover(|d| d.bg(theme::wash()))
                .child(heading.text)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.go_line(line, cx);
                }))
        });
        Some(
            div()
                .id("qxp-contents")
                .flex_none()
                .w(theme::scaled_px(220.))
                .h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .p(theme::s_8())
                .border_r_1()
                .border_color(theme::line())
                .text_size(theme::fs_13())
                .children(rows)
                .into_any_element(),
        )
    }

    /// Under the text: what is wrong in it, and what can be done.
    fn render_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = div()
            .id("qxp-notice")
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_8())
            .px(theme::s_12())
            .py(theme::s_4())
            .border_t_1()
            .border_color(theme::line())
            .text_size(theme::fs_13());
        if let Some(problem) = &self.problem {
            let line = problem.line;
            let text = t!(
                "qxp.editor.problem",
                line = line + 1,
                error = problem.message
            );
            return Some(
                row.text_color(theme::danger())
                    .cursor_pointer()
                    .child(text.into_owned())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.go_line(line, cx);
                    }))
                    .into_any_element(),
            );
        }
        (self.accents && self.editable()).then(|| {
            row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(t!("qxp.run.accents").into_owned()),
            )
            .child(
                Button::new("qxp-fix-accents", t!("qxp.run.fix").into_owned())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fix_accents(cx))),
            )
            .into_any_element()
        })
    }

    /// What the script printed, and how it ended.
    fn render_output(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let job = self.run.as_ref()?;
        let state = match job.state {
            State::Running => t!("qxp.run.running"),
            State::Ended(code) => t!("qxp.run.ended", code = code),
            State::Stopped => t!("qxp.run.stopped"),
        };
        let fine = matches!(job.state, State::Running | State::Ended(0));
        Some(
            div()
                .flex_none()
                .h(gpui::relative(0.38))
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(theme::line_strong())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .px(theme::s_12())
                        .text_size(theme::fs_12())
                        .text_color(if fine {
                            theme::text_muted()
                        } else {
                            theme::danger()
                        })
                        .child(div().flex_1().child(state.into_owned()))
                        .child(Self::tool(
                            "qxp-close-output",
                            Icon::Close,
                            t!("qxp.editor.close"),
                            false,
                            cx,
                            |this, window, cx| {
                                this.run = None;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            },
                        )),
                )
                .child(div().flex_1().min_h_0().child(job.out.clone()))
                .into_any_element(),
        )
    }

    /// The tools of a selected text: bold, italic, code, heading, lists and link.
    fn render_selection_tools(at: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let tool = |id: &'static str,
                    mark: &'static str,
                    name: std::borrow::Cow<'static, str>,
                    look: Look,
                    run: fn(&mut Self, &mut Context<Self>)| {
            look(div().id(id))
                .w(px(30.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::r_4())
                .cursor_pointer()
                .hover(|s| s.bg(theme::wash_strong()))
                .child(mark)
                .tooltip_below(name.into_owned())
                // Pressed, not clicked: the editor keeps its selection and its focus.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        run(this, cx);
                    }),
                )
        };
        div()
            .absolute()
            .left(at.x)
            .top(at.y)
            .h(px(TOOLS_H))
            .px(theme::s_4())
            .flex()
            .items_center()
            .gap(theme::s_2())
            .rounded(theme::r_8())
            .occlude()
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line())
            .shadow(theme::elev_2())
            .text_color(theme::text())
            .child(tool(
                "qxp-b",
                "B",
                t!("qxp.format.bold"),
                |d| d.font_weight(gpui::FontWeight::BOLD),
                |e, cx| e.wrap_selection("**", cx),
            ))
            .child(tool(
                "qxp-i",
                "I",
                t!("qxp.format.italic"),
                gpui::Styled::italic,
                |e, cx| e.wrap_selection("*", cx),
            ))
            .child(tool(
                "qxp-s",
                "S",
                t!("qxp.format.strike"),
                gpui::Styled::line_through,
                |e, cx| e.wrap_selection("~~", cx),
            ))
            .child(tool(
                "qxp-c",
                "</>",
                t!("qxp.format.code"),
                |d| d.text_size(theme::fs_12()),
                |e, cx| e.wrap_selection("`", cx),
            ))
            .child(tool(
                "qxp-h",
                "H",
                t!("qxp.format.heading"),
                |d| d.font_weight(theme::FW_STRONG),
                |e, cx| e.prefix_lines("## ", cx),
            ))
            .child(tool(
                "qxp-l",
                "\u{2022}",
                t!("qxp.format.list"),
                |d| d,
                |e, cx| e.prefix_lines("- ", cx),
            ))
            .child(tool(
                "qxp-t",
                "\u{2610}",
                t!("qxp.format.task"),
                |d| d,
                |e, cx| e.prefix_lines("- [ ] ", cx),
            ))
            .child(tool(
                "qxp-k",
                "\u{1f517}",
                t!("qxp.format.link"),
                |d| d,
                Self::link_selection,
            ))
            .into_any_element()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this: Entity<Self> = cx.entity();
        let grid = self.grid_shown();
        let cell = self.cell_input().filter(|_| grid).map(|(input, at)| {
            div()
                .absolute()
                .left(at.left())
                .top(at.top())
                .w(at.size.width.max(theme::scaled_px(160.)))
                .h(at.size.height)
                .occlude()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::signal())
                .px(theme::s_4())
                .flex()
                .items_center()
                .child(input)
        });
        let text = div()
            .id("qxp-editor")
            .debug_selector(|| "qxp-editor".to_owned())
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .map(|d| if grid { d } else { d.cursor_text() })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll(cx.listener(Self::wheel))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        this.update(cx, |editor, cx| {
                            if grid {
                                editor.paint_grid(bounds, window, cx);
                            } else {
                                editor.paint(bounds, window, cx);
                            }
                        });
                    },
                )
                .size_full(),
            )
            .children(
                self.tools_at
                    .filter(|_| !grid && !self.buffer.selection().is_empty() && !self.dragging)
                    .map(|at| Self::render_selection_tools(at, cx)),
            )
            .children(cell);
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(theme::text())
            .text_size(theme::fs_14())
            .key_context("QxpEditor")
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::comment))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::open_replace))
            .on_action(cx.listener(Self::go_to_line))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::add_next))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::copy_up))
            .on_action(cx.listener(Self::copy_down))
            .on_action(cx.listener(Self::caret_up))
            .on_action(cx.listener(Self::caret_down))
            .on_action(cx.listener(Self::delete_line))
            .on_action(cx.listener(Self::toggle_fold))
            .on_action(cx.listener(Self::toggle_view))
            .on_action(cx.listener(Self::run_script))
            .children(self.render_replace(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .children(self.render_contents(cx))
                    .child(text),
            )
            .children(self.render_notice(cx))
            .children(self.render_output(cx))
    }
}
