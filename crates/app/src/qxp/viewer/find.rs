//! Searching in a PDF: goes to the pages that have the text.

use gpui::{AnyElement, ClickEvent, Context, Entity, Focusable as _, Window, prelude::*};
use rust_i18n::t;

use super::super::bar::{self, small_tool};
use super::super::editor::{Find, FindNext, FindPrevious};
use super::Viewer;
use crate::assets::Icon;
use crate::text_input::{InputEvent, TextInput};

pub(super) struct Finding {
    input: Entity<TextInput>,
    _events: gpui::Subscription,
    /// Each page's text as [`plain`]; `None` while the file is read.
    texts: Option<Vec<String>>,
    /// The pages with what is looked for, and which of them is shown.
    hits: Vec<usize>,
    at: usize,
}

/// Small letters with no spaces: a PDF may place its words apart without writing any.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn pages_with(texts: &[String], needle: &str) -> Vec<usize> {
    let needle = plain(needle);
    if needle.is_empty() {
        return Vec::new();
    }
    let pages = texts.iter().enumerate();
    pages
        .filter(|(_, text)| text.contains(&needle))
        .map(|(i, _)| i)
        .collect()
}

/// Reads the text of every page. Background thread.
fn read(path: &std::path::Path) -> Vec<String> {
    // A broken file may make its reader panic.
    let texts = std::panic::catch_unwind(|| {
        let file = std::fs::File::open(path).ok()?;
        arke_core::pdf_text::page_texts(file)
    });
    let texts = texts.ok().flatten().unwrap_or_default();
    texts.iter().map(|text| plain(text)).collect()
}

impl Viewer {
    /// A picture has no text to search. A PDF can be searched while it opens (a search of its
    /// contents opened it), and goes to the page once shown ([`Self::look`]).
    pub(crate) fn searchable(&self) -> bool {
        self.is_pdf()
            || matches!(self.doc, super::Doc::Loading)
                && self
                    .path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    }

    pub(crate) fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if !self.searchable() {
            return;
        }
        if self.find.is_none() {
            let input = cx.new(|cx| TextInput::new(t!("qxp.editor.find").into_owned(), cx));
            let events =
                cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                    InputEvent::Changed => this.look(cx),
                    InputEvent::Confirm => this.next_hit(1, cx),
                    InputEvent::Cancel => this.close_find(window, cx),
                });
            self.find = Some(Finding {
                input,
                _events: events,
                texts: None,
                hits: Vec::new(),
                at: 0,
            });
            let path = self.path.clone();
            cx.spawn(async move |this, cx| {
                let from = path.clone();
                let texts = cx
                    .background_executor()
                    .spawn(async move { read(&from) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.path == path
                        && let Some(find) = &mut this.find
                    {
                        find.texts = Some(texts);
                        this.look(cx);
                    }
                });
            })
            .detach();
        }
        if let Some(find) = &self.find {
            find.input.update(cx, TextInput::select_all_text);
            window.focus(&find.input.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Qxp: the PDF was found by a search of its contents. Its search opens with that text; the
    /// first page with it is shown once the text is read.
    pub(crate) fn find_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(&Find, window, cx);
        if let Some(find) = &self.find {
            find.input
                .update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        }
        self.look(cx);
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Looks for what is written now, from the page in view.
    pub(super) fn look(&mut self, cx: &mut Context<Self>) {
        let here = self.current();
        let Some(find) = &mut self.find else { return };
        let texts = find.texts.as_deref().unwrap_or_default();
        find.hits = pages_with(texts, find.input.read(cx).text());
        find.at = find.hits.iter().position(|&p| p >= here).unwrap_or(0);
        self.next_hit(0, cx);
    }

    fn next_hit(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(find) = &mut self.find
            && let Some(last) = find.hits.len().checked_sub(1)
        {
            find.at = match find.at.checked_add_signed(by) {
                None => last,
                Some(at) if at > last => 0,
                Some(at) => at,
            };
            let page = find.hits[find.at];
            self.go_to(page, cx);
        }
        cx.notify();
    }

    /// The search in the place of the path, in the window's bar.
    pub(crate) fn render_search(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let mut tools = Vec::new();
        if !find.input.read(cx).text().is_empty() {
            tools.push(bar::found(match (&find.texts, find.hits.len()) {
                (None, _) => "…".to_owned(),
                (_, 0) => "0".to_owned(),
                (_, n) => format!("{} / {n}", find.at + 1),
            }));
        }
        let previous = t!("qxp.editor.previous");
        tools.extend([
            small_tool("qxp-previous", Icon::ArrowLeft, previous, false)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.next_hit(-1, cx)))
                .into_any_element(),
            small_tool("qxp-next", Icon::ArrowRight, t!("qxp.editor.next"), false)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.next_hit(1, cx)))
                .into_any_element(),
            small_tool("qxp-close-find", Icon::Close, t!("qxp.editor.close"), false)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_find(window, cx);
                }))
                .into_any_element(),
        ]);
        Some(
            bar::search_box(&find.input, tools, window, cx)
                .key_context("QxpViewer")
                .on_action(cx.listener(Self::open_find))
                .on_action(cx.listener(|this, _: &FindNext, _, cx| this.next_hit(1, cx)))
                .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.next_hit(-1, cx)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_found_whatever_the_spaces_and_the_case() {
        let texts = ["Uno dos", "nada", "UNODOS\ntres"].map(plain);
        assert_eq!(pages_with(&texts, "uno Dos"), [0, 2]);
        assert!(pages_with(&texts, " ").is_empty());
    }
}
