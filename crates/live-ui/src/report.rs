//! The summary of a stream, shown when it ends, with the ones before it to compare.

use crate::components::{Help as _, ACCENT, GREEN, HOVER, LINE, RAISED, heading, muted_text};
use crate::modal::{self, Frame, Modal, Motion};
use gpui_kit::{App, Context, Div, FontWeight, Global, IntoElement, Render, Window, div, prelude::*, px, rgb};
use live_engine::{Engine, StreamReport, StreamState, stream_history};
use std::{sync::Arc, time::Duration};

/// Bumped by whoever wants the history open.
#[derive(Default)]
struct ReportRequest(u64);
impl Global for ReportRequest {}

pub fn request(cx: &mut App) {
    let next = cx.try_global::<ReportRequest>().map_or(0, |r| r.0) + 1;
    cx.set_global(ReportRequest(next));
}

pub struct ReportDialog {
    engine: Arc<Engine>,
    motion: Motion,
    /// Oldest first.
    history: Vec<StreamReport>,
    selected: usize,
    /// The last stream already shown, and the last request answered.
    seen: Option<u64>,
    asked: u64,
}

impl ReportDialog {
    pub fn new(engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                if this.update(cx, |this, cx| this.follow(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { engine, motion: Motion::default(), history: Vec::new(), selected: 0, seen: None, asked: 0 }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let asked = cx.try_global::<ReportRequest>().map_or(0, |r| r.0);
        let snap = self.engine.snapshot();
        let ended = snap.last_stream.as_ref().filter(|r| matches!(snap.stream, StreamState::Idle) && self.seen != Some(r.started));
        if asked == self.asked && ended.is_none() {
            return;
        }
        self.asked = asked;
        self.history = stream_history();
        if let Some(report) = ended {
            self.seen = Some(report.started);
            // Shown even if it could not be saved.
            if self.history.last().is_none_or(|r| r.started != report.started) {
                self.history.push(report.clone());
            }
        }
        self.selected = self.history.len().saturating_sub(1);
        self.motion.show();
        cx.notify();
    }
}

impl Modal for ReportDialog {
    fn motion(&mut self) -> &mut Motion {
        &mut self.motion
    }
}

fn duration(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// A number, and how it compares with the stream before.
fn stat(label: &'static str, value: String, change: Option<i64>) -> Div {
    let change = change.filter(|c| *c != 0).map(|c| div().text_size(px(11.)).text_color(rgb(if c > 0 { GREEN } else { ACCENT })).child(format!("{c:+}")));
    div().w(px(130.)).flex().flex_col().gap(px(2.)).p(px(10.)).rounded(px(6.)).bg(rgb(RAISED))
        .child(muted_text(label).text_size(px(11.)))
        .child(div().flex().items_baseline().gap(px(6.)).child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child(value)).children(change))
}

fn group(title: &'static str) -> (Div, Div) {
    (div().flex().flex_col().gap(px(6.)).child(heading(title)), div().flex().flex_wrap().gap(px(8.)))
}

fn summary(r: &StreamReport, before: Option<&StreamReport>) -> Div {
    let change = |now: u64, of: fn(&StreamReport) -> u64| before.map(|b| now as i64 - of(b) as i64);
    let viewers = |now: Option<u32>, of: fn(&StreamReport) -> Option<u32>| now.zip(before.and_then(of)).map(|(a, b)| i64::from(a) - i64::from(b));
    let or_dash = |v: Option<u32>| v.map_or_else(|| "\u{2014}".to_string(), |v| v.to_string());
    let (audience, row) = group("Audience");
    let audience = audience.child(
        row.child(stat("Duration", duration(r.secs), None))
            .child(stat("Peak viewers", or_dash(r.peak_viewers), viewers(r.peak_viewers, |r| r.peak_viewers)))
            .child(stat("Average viewers", or_dash(r.average_viewers), viewers(r.average_viewers, |r| r.average_viewers)))
            .child(stat("Chat messages", r.total_messages().to_string(), change(r.total_messages(), StreamReport::total_messages))),
    );
    let (community, row) = group("Community");
    let community = community.child(
        row.child(stat("Follows", r.follows.to_string(), change(r.follows, |r| r.follows)))
            .child(stat("Subscriptions", r.subscriptions.to_string(), change(r.subscriptions, |r| r.subscriptions)))
            .child(stat("Gifted subs", r.gifted.to_string(), change(r.gifted, |r| r.gifted)))
            .child(stat("Bits", r.bits.to_string(), change(r.bits, |r| r.bits))),
    );
    let mut body = div().flex().flex_col().gap(px(14.)).child(audience).child(community);
    if r.tiktok_gifts > 0 || r.shares > 0 {
        body = body.child(muted_text(format!("TikTok: {} gifts, {} shares", r.tiktok_gifts, r.shares)));
    }
    if r.raids > 0 {
        body = body.child(muted_text(format!("{} raids, {} viewers", r.raids, r.raid_viewers)));
    }
    if !r.messages.is_empty() {
        let by = r.messages.iter().map(|(name, n)| format!("{name} {n}")).collect::<Vec<_>>().join(" \u{00b7} ");
        let top = r.top_chatters.iter().map(|(name, n)| format!("{name} ({n})")).collect::<Vec<_>>().join(", ");
        body = body.child(div().flex().flex_col().gap(px(4.)).child(heading("Chat")).child(muted_text(by)).child(muted_text(format!("Wrote the most: {top}"))));
    }
    let mut technical = div().flex().flex_col().gap(px(4.)).child(heading("Technical"))
        .child(muted_text(format!("Sent to {}", r.destinations.join(", "))))
        .child(muted_text(format!("Dropped frames: {} encoder, {} network \u{00b7} {} reconnects", r.dropped_encoder, r.dropped_network, r.reconnects)));
    if let Some(path) = &r.recording {
        technical = technical.child(muted_text(format!("Recording: {path}")));
    }
    body.child(technical)
}

impl Render for ReportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.motion.visible() {
            return div().into_any_element();
        }
        let shown = self.history.get(self.selected);
        let subtitle = shown.map_or_else(|| "No streams yet".to_string(), |r| r.date.clone());
        let body = match shown {
            Some(r) => summary(r, self.selected.checked_sub(1).and_then(|i| self.history.get(i))),
            None => div().child(muted_text("The summary of each stream appears here when it ends.")),
        };
        let mut list = div().id("report-history").w(px(190.)).flex_shrink_0().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(2.)).p(px(8.)).border_r_1().border_color(rgb(LINE));
        for (i, r) in self.history.iter().enumerate().rev() {
            list = list.child(
                div().id(("report", i)).flex_shrink_0().px(px(8.)).py(px(6.)).rounded(px(6.)).cursor_pointer()
                    .when(i == self.selected, |d| d.bg(rgb(HOVER))).hover(|d| d.bg(rgb(HOVER)))
                    .child(r.date.clone())
                    .child(muted_text(duration(r.secs)).text_size(px(11.)))
                    .help("Show this stream, compared with the one before it")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = i;
                        cx.notify();
                    })),
            );
        }
        let body = div().flex().flex_1().min_h(px(0.)).child(list)
            .child(div().id("report-body").flex_1().min_w(px(0.)).min_h(px(0.)).overflow_y_scroll().p(px(14.)).child(body));
        let frame = Frame {
            glyph: "radio",
            title: "Stream summary".into(),
            subtitle: subtitle.into(),
            width: 780.0,
            height: Some(520.0),
            shade: modal::SHADE,
            body: body.into_any_element(),
            footer: None,
        };
        self.present(frame, window, cx)
    }
}
