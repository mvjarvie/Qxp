//! Settings › Qxp: the text editor.

use std::borrow::Cow;

use gpui::{AnyElement, Context};
use rust_i18n::t;

use super::rows::{card, choice, switch};
use super::{Page, SettingsPanel};
use crate::assets::Icon;
use crate::settings::{QxpOnClose, QxpTextSize};

pub(super) fn open_documents(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Explorer,
        t!("qxp.settings.open"),
        Some(t!("qxp.settings.open_desc")),
        switch("qxp-editor-on", p.s.qxp_editor, |st| {
            st.qxp_editor = !st.qxp_editor;
        }),
    )
}

pub(super) fn on_close_options() -> [(QxpOnClose, Cow<'static, str>); 3] {
    [
        (QxpOnClose::Ask, t!("qxp.settings.ask")),
        (QxpOnClose::Save, t!("qxp.settings.autosave")),
        (QxpOnClose::Keep, t!("qxp.settings.keep")),
    ]
}

pub(super) fn on_close(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Close,
        t!("qxp.settings.on_close"),
        Some(t!("qxp.settings.on_close_desc")),
        choice(
            "qxp-on-close",
            &on_close_options(),
            p.s.qxp_on_close,
            |st, v| st.qxp_on_close = v,
            p.ui,
        ),
    )
}

pub(super) fn text_size_options() -> [(QxpTextSize, Cow<'static, str>); 3] {
    [
        (QxpTextSize::Small, t!("qxp.settings.small")),
        (QxpTextSize::Medium, t!("qxp.settings.medium")),
        (QxpTextSize::Large, t!("qxp.settings.large")),
    ]
}

pub(super) fn text_size(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Theme,
        t!("qxp.settings.text_size"),
        None,
        choice(
            "qxp-text-size",
            &text_size_options(),
            p.s.qxp_text_size,
            |st, v| st.qxp_text_size = v,
            p.ui,
        ),
    )
}

pub(super) fn line_numbers(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Menu,
        t!("qxp.settings.line_numbers"),
        None,
        switch("qxp-line-numbers", p.s.qxp_code_numbers, |st| {
            st.qxp_code_numbers = !st.qxp_code_numbers;
        }),
    )
}

pub(super) fn wrap(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::ViewFlow,
        t!("qxp.settings.wrap"),
        None,
        switch("qxp-wrap", p.s.qxp_wrap, |st| st.qxp_wrap = !st.qxp_wrap),
    )
}

pub(super) fn raw(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Preview,
        t!("qxp.settings.pretty"),
        Some(t!("qxp.settings.pretty_desc")),
        switch("qxp-pretty", !p.s.qxp_raw, |st| st.qxp_raw = !st.qxp_raw),
    )
}

pub(super) fn viewer(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Image,
        t!("qxp.settings.viewer"),
        Some(t!("qxp.settings.viewer_desc")),
        switch("qxp-viewer-on", p.s.qxp_viewer, |st| {
            st.qxp_viewer = !st.qxp_viewer;
        }),
    )
}
