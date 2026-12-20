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
        switch("qxp-line-numbers", p.s.qxp_line_numbers, |st| {
            st.qxp_line_numbers = !st.qxp_line_numbers;
        }),
    )
}
