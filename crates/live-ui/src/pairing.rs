//! The question asked on this computer when a phone wants to control Live. It comes up by itself,
//! whatever else is open, and closing it in any way is a refusal.

use crate::components::{MUTED, chip, primary_button};
use crate::modal::{self, Frame, Modal, Motion};
use crate::panels::LAN;
use gpui_kit::{Context, FontWeight, IntoElement, Render, Window, div, prelude::*, px, rgb};
use live_mcp::Pending;
use std::time::Duration;

pub struct PairPrompt {
    motion: Motion,
    /// The request on screen; it stays here while the dialog fades out.
    shown: Option<Pending>,
}

impl PairPrompt {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                if this.update(cx, |this, cx| this.follow(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { motion: Motion::default(), shown: None }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        match LAN.get().and_then(|lan| lan.pending()) {
            Some(request) if self.shown.as_ref().map(|s| &s.id) != Some(&request.id) => {
                self.shown = Some(request);
                self.motion.show();
                cx.notify();
            }
            Some(_) => {}
            // Answered, or the phone gave up waiting.
            None => self.dismiss(cx),
        }
    }

    fn answer(&mut self, accept: bool, cx: &mut Context<Self>) {
        if let (Some(lan), Some(request)) = (LAN.get(), &self.shown) {
            lan.decide(&request.id, accept);
        }
        self.dismiss(cx);
    }
}

impl Modal for PairPrompt {
    fn motion(&mut self) -> &mut Motion {
        &mut self.motion
    }

    /// Ignored once the request has been answered.
    fn closing(&mut self, _: &mut Context<Self>) {
        if let (Some(lan), Some(request)) = (LAN.get(), &self.shown) {
            lan.decide(&request.id, false);
        }
    }
}

impl Render for PairPrompt {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.motion.visible() {
            return div().into_any_element();
        }
        let Some(request) = self.shown.clone() else { return div().into_any_element() };
        let reject = chip("pair-reject", "Reject").h(px(34.)).px(px(14.)).rounded(px(6.)).on_click(cx.listener(|this, _, _, cx| this.answer(false, cx)));
        let accept = primary_button("pair-accept", "Accept").on_click(cx.listener(|this, _, _, cx| this.answer(true, cx)));
        let code = format!("{} {}", &request.code[..3], &request.code[3..]);
        let body = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .p(px(20.))
            .text_size(px(13.))
            .child(div().font_weight(FontWeight::MEDIUM).child(format!("{} wants to control Live", request.device)))
            .child(div().text_size(px(32.)).font_weight(FontWeight::BOLD).child(code))
            .child(div().text_color(rgb(MUTED)).child("Accept only if the phone shows this same code. It will see the picture and the chat, and control scenes, sound and recording."));
        let frame = Frame {
            glyph: "radio",
            title: "Connection request".into(),
            subtitle: "Local network".into(),
            width: 420.0,
            height: None,
            shade: modal::SHADE,
            body: body.into_any_element(),
            footer: Some(modal::footer().child(reject).child(accept)),
        };
        self.present(frame, window, cx)
    }
}
