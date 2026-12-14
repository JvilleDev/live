//! The one shape of every dialog: it eases in and out over a dimmed window, with a header, a close
//! button, its content and an optional footer. Esc or a click outside closes it.

use crate::components::{Help as _, ACCENT, HOVER,LINE, MUTED, TEXT, heading, icon};
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Context, Div, FocusHandle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, Role, SharedString, Stateful, Window, div, ease_out_quint, prelude::*, px, rgb, rgba,
};
use std::time::Duration;

const OPENING: Duration = Duration::from_millis(220);
const CLOSING: Duration = Duration::from_millis(130);
/// How dark the window behind a dialog gets.
pub const SHADE: u32 = 0x000000a0;

#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    Hidden,
    Open,
    Closing,
}

/// Whether a dialog is on screen. It stays there while it fades out.
#[derive(Default)]
pub struct Motion {
    state: State,
    /// Counts openings, so that each one plays the animation again.
    serial: u64,
    /// The dialog's own focus, so that it hears the keyboard.
    focus: Option<FocusHandle>,
    /// Set on opening; focusing needs a `Window`, so it happens when the dialog is drawn.
    take_focus: bool,
    /// What had the focus before, to give it back.
    previous: Option<FocusHandle>,
}

impl Motion {
    pub fn show(&mut self) {
        if self.state != State::Open {
            self.serial += 1;
            self.state = State::Open;
            self.take_focus = true;
        }
    }

    pub fn visible(&self) -> bool {
        self.state != State::Hidden
    }

    /// Send the keyboard to the dialog.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(focus) = &self.focus {
            window.focus(focus, cx);
        }
    }

    fn follow_focus(&mut self, window: &mut Window, cx: &mut App) -> FocusHandle {
        let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        if self.state == State::Open && std::mem::take(&mut self.take_focus) {
            self.previous = window.focused(cx);
            window.focus(&focus, cx);
        } else if self.state == State::Closing && focus.contains_focused(window, cx) {
            match self.previous.take() {
                Some(previous) => window.focus(&previous, cx),
                None => window.blur(cx),
            }
        }
        focus
    }
}

/// What differs between one dialog and another.
pub struct Frame {
    pub glyph: &'static str,
    pub title: SharedString,
    pub subtitle: SharedString,
    pub width: f32,
    /// `None` is as tall as the content.
    pub height: Option<f32>,
    pub shade: u32,
    pub body: AnyElement,
    pub footer: Option<Div>,
}

pub trait Modal: Sized + 'static {
    fn motion(&mut self) -> &mut Motion;

    /// A key the dialog wants for itself; `true` keeps Esc from closing it.
    fn key_down(&mut self, _: &KeyDownEvent, _: &mut Context<Self>) -> bool {
        false
    }

    /// Called as the dialog starts to close, however it was asked to.
    fn closing(&mut self, _: &mut Context<Self>) {}

    /// Close, once the fade has played.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        let motion = self.motion();
        if motion.state != State::Open {
            return;
        }
        motion.state = State::Closing;
        let serial = motion.serial;
        self.closing(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSING).await;
            let _ = this.update(cx, |this, cx| {
                let motion = this.motion();
                if motion.serial == serial && motion.state == State::Closing {
                    motion.state = State::Hidden;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Draw the dialog.
    fn present(&mut self, frame: Frame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focus = self.motion().follow_focus(window, cx);
        let close = close_button().on_click(cx.listener(|this: &mut Self, _, _, cx| this.dismiss(cx)));
        let mut card = card(frame.width).id("dialog").role(Role::Dialog).aria_label(frame.title.clone())
            .child(header(frame.glyph, frame.title, frame.subtitle, close)).child(frame.body).children(frame.footer);
        if let Some(height) = frame.height {
            card = card.h(px(height));
        }
        // The card hides what is behind it from the mouse, so a click on it is not one outside.
        let card = card.occlude().track_focus(&focus).on_key_down(cx.listener(|this: &mut Self, e: &KeyDownEvent, _, cx| {
            if !this.key_down(e, cx) && e.keystroke.key == "escape" {
                cx.stop_propagation();
                this.dismiss(cx);
            }
        }));
        let outside = cx.listener(|this: &mut Self, _: &MouseDownEvent, _, cx| this.dismiss(cx));
        overlay(self.motion(), frame.shade, card, outside).into_any_element()
    }
}

/// The dimmed window with `card` in the middle: the dimming fades and the card rises into place.
fn overlay(motion: &Motion, shade: u32, card: Stateful<Div>, outside: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> Div {
    let closing = motion.state == State::Closing;
    let key = motion.serial * 2 + closing as u64;
    let timing = move || Animation::new(if closing { CLOSING } else { OPENING }).with_easing(ease_out_quint());
    let shown = move |t: f32| if closing { 1.0 - t } else { t };
    let full = || div().absolute().top_0().left_0().size_full();
    full()
        .occlude()
        .text_size(px(12.))
        .text_color(rgb(TEXT))
        .child(full().bg(rgba(shade)).on_mouse_down(MouseButton::Left, outside).with_animation(("modal-shade", key), timing(), move |d, t| d.opacity(shown(t))))
        .child(
            full().p(px(16.)).flex().items_center().justify_center().child(
                card.relative().with_animation(("modal-card", key), timing(), move |d, t| d.top(px((1.0 - shown(t)) * 24.)).opacity(shown(t))),
            ),
        )
        // A dialog on its way out takes no more clicks.
        .children(closing.then(|| full().occlude()))
}

fn card(width: f32) -> Div {
    div().w(px(width)).max_w_full().max_h_full().flex().flex_col().bg(rgb(0x1e1f22)).border_1().border_color(rgb(0x3b3c42)).rounded(px(10.)).shadow_lg().overflow_hidden()
}

fn header(glyph: &'static str, title: impl Into<SharedString>, subtitle: impl Into<SharedString>, close: Stateful<Div>) -> Div {
    div()
        .flex_shrink_0()
        .px(px(16.))
        .py(px(12.))
        .flex()
        .items_center()
        .gap(px(12.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(div().w(px(34.)).h(px(34.)).flex_shrink_0().rounded(px(8.)).flex().items_center().justify_center().bg(rgba(0xe5484d26)).text_color(rgb(ACCENT)).child(icon(glyph).size(px(17.))))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(heading(title).text_size(px(14.)).overflow_hidden().whitespace_nowrap())
                .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(subtitle.into())),
        )
        .child(close)
}

fn close_button() -> Stateful<Div> {
    div().id("dialog-close").w(px(26.)).h(px(26.)).flex_shrink_0().rounded(px(6.)).flex().items_center().justify_center().cursor_pointer().text_color(rgb(MUTED)).hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT))).child(icon("x")).help("Close (Esc)")
}

/// The bar of buttons at the bottom.
pub fn footer() -> Div {
    div().flex_shrink_0().px(px(16.)).py(px(12.)).flex().items_center().justify_end().gap(px(8.)).border_t_1().border_color(rgb(LINE))
}
