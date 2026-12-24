//! The widgets and colors every panel and dialog is built from. Change them here.

use gpui_kit::component::{Icon, tooltip::Tooltip};
use gpui_kit::{Div, ElementId, FontWeight, IntoElement, SharedString, Stateful, StatefulInteractiveElement, div, prelude::*, px, rgb, rgba};
use live_engine::fonts;

/// A text shown while the pointer rests on a control, saying what it does. Once per element.
pub(crate) trait Help: StatefulInteractiveElement + Sized {
    fn help(self, tip: impl Into<SharedString>) -> Self {
        let tip: SharedString = tip.into();
        self.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    }
}
impl<E: StatefulInteractiveElement> Help for E {}

// ---- palette (mirrors docs/ui-mockup.html)
pub(crate) const PANEL: u32 = 0x1e1f22;
pub(crate) const RAISED: u32 = 0x2e2f34;
pub(crate) const HOVER: u32 = 0x37383e;
pub(crate) const LINE: u32 = 0x34353a;
pub(crate) const TEXT: u32 = 0xe3e4e7;
pub(crate) const MUTED: u32 = 0x9a9ca3;
pub(crate) const ACCENT: u32 = 0xe5484d;
pub(crate) const GREEN: u32 = 0x3fb950;
pub(crate) const AMBER: u32 = 0xd29922;

// ---- type
/// A heading or a big figure.
pub(crate) fn heading(text: impl Into<SharedString>) -> Div {
    div().font_family(fonts::TITLE).font_weight(FontWeight::SEMIBOLD).child(text.into())
}

/// Text to be read character by character: addresses and sign-in codes.
pub(crate) fn code_text(text: impl Into<SharedString>) -> Div {
    div().font_family(fonts::MONO).child(text.into())
}

// ---- buttons, icons and rows
pub(crate) fn muted_text(s: impl Into<SharedString>) -> Div {
    div().text_color(rgb(MUTED)).child(s.into())
}

/// The one red call-to-action style (it owns its hover; do not add another).
pub(crate) fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(30.))
        .px(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(4.))
        .bg(rgb(ACCENT))
        .text_color(rgb(0xffffff))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0xf0585d)))
        .child(label.into())
}

/// The wide buttons of the Controls panel: filled red, outlined red, or neutral.
pub(crate) fn control_button(id: &'static str, label: impl Into<SharedString>, primary: bool, outline: bool) -> Stateful<Div> {
    let (bg, fg) = if primary { (ACCENT, 0xffffff) } else { (RAISED, TEXT) };
    let mut b = div()
        .id(id)
        .h(px(32.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(if primary { 0xf0585d } else { HOVER })))
        .child(label.into());
    if outline {
        b = b.bg(rgb(PANEL)).border_1().border_color(rgb(ACCENT)).text_color(rgb(ACCENT));
    }
    b
}

/// A Lucide icon from the bundled catalog (`icons/<name>.svg`).
pub(crate) fn icon(name: &'static str) -> Icon {
    Icon::default().path(SharedString::from(format!("icons/{name}.svg"))).size(px(14.))
}

/// Square icon-only button.
pub(crate) fn icon_button(id: impl Into<ElementId>, name: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(22.))
        .h(px(22.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .text_color(rgb(MUTED))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
        .child(icon(name))
}

/// Small clickable chip.
pub(crate) fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(22.))
        .px(px(8.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .bg(rgb(RAISED))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(HOVER)))
        .child(label.into())
}

/// Full-width list row.
pub(crate) fn disabled_when(content: Div, disabled: bool) -> Div {
    if !disabled {
        return content;
    }
    // Cover descendants as well: opacity alone would leave their mouse handlers active.
    content.relative().opacity(0.42).child(
        div().absolute().inset_0().occlude().cursor(gpui_kit::CursorStyle::OperationNotAllowed),
    )
}

pub(crate) fn list_row(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .min_h(px(26.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .border_l_2()
        .border_color(if active { rgb(ACCENT) } else { rgb(PANEL) })
        .bg(if active { rgba(0xe5484d2e) } else { rgba(0x00000000) })
        .hover(|s| s.bg(rgb(HOVER)))
}

// ---- form fields
pub(crate) fn button(id: &'static str, label: &'static str) -> Stateful<Div> {
    chip(id, label).h(px(30.)).px(px(14.)).rounded(px(4.))
}

/// The name of a field, above it.
pub(crate) fn label(text: impl Into<SharedString>) -> Div {
    div().text_size(px(11.)).text_color(rgb(0xc4c6cc)).child(text.into())
}

/// A name above its control, with an optional explanation below.
pub(crate) fn field(name: &'static str, control: impl IntoElement) -> Div {
    group(name).child(control)
}

/// A name above several controls, added as children.
pub(crate) fn group(name: &'static str) -> Div {
    div().flex().flex_col().gap(px(6.)).child(label(name))
}

/// Controls side by side, wrapping when they do not fit.
pub(crate) fn wrap_row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(6.))
}

/// Why something did not work.
pub(crate) fn error_text(text: impl Into<SharedString>) -> Div {
    div().text_size(px(11.)).text_color(rgb(ACCENT)).child(text.into())
}

pub(crate) fn note(text: impl Into<SharedString>) -> Div {
    div().text_size(px(11.)).text_color(rgb(MUTED)).child(text.into())
}

/// A titled block of related fields. An empty title leaves just the block.
pub(crate) fn section(title: &'static str) -> Div {
    let block = div().flex_shrink_0().flex().flex_col().gap(px(10.)).p(px(12.)).rounded(px(8.)).bg(rgb(0x25262a));
    if title.is_empty() { block } else { block.child(heading(title).text_size(px(11.)).text_color(rgb(MUTED))) }
}

/// One setting: its name on the left, its control on the right.
pub(crate) fn row(name: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(28.))
        .child(div().w(px(104.)).flex_shrink_0().text_color(rgb(0xc4c6cc)).child(name))
        .child(div().flex_1().min_w(px(0.)).child(control))
}

/// The track of a set of joined options.
pub(crate) fn segments() -> Div {
    div().flex().gap(px(2.)).p(px(2.)).rounded(px(6.)).bg(rgb(0x17181a))
}

pub(crate) fn segment(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let s = div().id(id).flex_1().h(px(24.)).px(px(6.)).flex().items_center().justify_center().whitespace_nowrap().rounded(px(4.)).font_weight(FontWeight::MEDIUM).cursor_pointer();
    let s = if on { s.bg(rgb(0x404148)).text_color(rgb(0xffffff)) } else { s.text_color(rgb(MUTED)).hover(|s| s.bg(rgb(0x2e2f34))) };
    s.child(label.into())
}

/// A box showing the current choice, to be opened with a click.
pub(crate) fn select(id: impl Into<ElementId>, current: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(0x17181a))
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(0x55565e)))
        .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(current))
        .child(icon("chevron-down").text_color(rgb(MUTED)))
}

pub(crate) fn switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let track = div().id(id).w(px(34.)).h(px(20.)).p(px(3.)).flex().rounded_full().cursor_pointer().bg(rgb(if on { ACCENT } else { 0x45464d }));
    let track = if on { track.justify_end() } else { track.justify_start() };
    track.child(div().w(px(14.)).h(px(14.)).rounded_full().bg(rgb(0xffffff)))
}

pub(crate) fn step_button(id: impl Into<ElementId>, glyph: &'static str) -> Stateful<Div> {
    div().id(id).w(px(28.)).h(px(26.)).flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().hover(|s| s.bg(rgb(0x37383e))).child(icon(glyph))
}

/// A value between its minus and plus buttons.
pub(crate) fn stepper(minus: Stateful<Div>, value: impl Into<SharedString>, plus: Stateful<Div>) -> Div {
    let value = div().min_w(px(72.)).flex().justify_center().child(value.into());
    div().flex().child(div().flex().items_center().p(px(1.)).rounded(px(6.)).bg(rgb(0x17181a)).child(minus).child(value).child(plus))
}

/// A round color choice.
pub(crate) fn swatch(id: impl Into<ElementId>, color: u32, on: bool) -> Stateful<Div> {
    div().id(id).w(px(22.)).h(px(22.)).flex_shrink_0().rounded_full().cursor_pointer().bg(rgb(color)).border_2().border_color(rgb(if on { ACCENT } else { 0x4a4b52 }))
}
