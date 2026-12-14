//! The filters of one source, as in OBS: added from a list, applied from the top down.

use crate::components::{self, Help as _, LINE,MUTED, icon_button, primary_button, switch};
use crate::modal::{self, Frame, Modal, Motion};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::{App, ClickEvent, Context, Div, Entity, Global, IntoElement, Render, SharedString, Subscription, Window, div, prelude::*, px, rgb};
use live_engine::{
    Engine, Studio,
    scene::{Filter, FilterKind, SourceId},
};
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
struct FiltersRequest {
    serial: u64,
    source: Option<SourceId>,
}
impl Global for FiltersRequest {}

pub fn request(source: SourceId, cx: &mut App) {
    let serial = cx.try_global::<FiltersRequest>().map_or(0, |r| r.serial) + 1;
    cx.set_global(FiltersRequest { serial, source: Some(source) });
}

/// One value of a filter that a slider changes.
struct Param {
    name: &'static str,
    range: (f32, f32, f32),
    value: f32,
    shown: String,
    set: fn(&mut FilterKind, f32),
}

fn params(kind: FilterKind) -> Vec<Param> {
    let p = |name, range, value: f32, shown: String, set| Param { name, range, value, shown, set };
    let db = |v: f32| format!("{v:.0} dB");
    let percent = |v: f32| format!("{:.0}%", v * 100.0);
    match kind {
        FilterKind::Gain { db: gain } => vec![p("Gain", (-30.0, 30.0, 0.5), gain, format!("{gain:+.1} dB"), |k, v| {
            if let FilterKind::Gain { db } = k {
                *db = v;
            }
        })],
        FilterKind::NoiseSuppression => vec![],
        FilterKind::NoiseGate { threshold_db } => vec![p("Threshold", (-90.0, 0.0, 1.0), threshold_db, db(threshold_db), |k, v| {
            if let FilterKind::NoiseGate { threshold_db } = k {
                *threshold_db = v;
            }
        })],
        FilterKind::Compressor { threshold_db, ratio } => vec![
            p("Threshold", (-60.0, 0.0, 1.0), threshold_db, db(threshold_db), |k, v| {
                if let FilterKind::Compressor { threshold_db, .. } = k {
                    *threshold_db = v;
                }
            }),
            p("Ratio", (1.0, 20.0, 0.5), ratio, format!("{ratio:.1}:1"), |k, v| {
                if let FilterKind::Compressor { ratio, .. } = k {
                    *ratio = v;
                }
            }),
        ],
        FilterKind::Limiter { threshold_db } => vec![p("Ceiling", (-30.0, 0.0, 0.5), threshold_db, format!("{threshold_db:.1} dB"), |k, v| {
            if let FilterKind::Limiter { threshold_db } = k {
                *threshold_db = v;
            }
        })],
        FilterKind::ColorCorrection { brightness, contrast, saturation, opacity } => vec![
            p("Brightness", (-1.0, 1.0, 0.01), brightness, percent(brightness), |k, v| {
                if let FilterKind::ColorCorrection { brightness, .. } = k {
                    *brightness = v;
                }
            }),
            p("Contrast", (0.0, 2.0, 0.01), contrast, percent(contrast), |k, v| {
                if let FilterKind::ColorCorrection { contrast, .. } = k {
                    *contrast = v;
                }
            }),
            p("Saturation", (0.0, 2.0, 0.01), saturation, percent(saturation), |k, v| {
                if let FilterKind::ColorCorrection { saturation, .. } = k {
                    *saturation = v;
                }
            }),
            p("Opacity", (0.0, 1.0, 0.01), opacity, percent(opacity), |k, v| {
                if let FilterKind::ColorCorrection { opacity, .. } = k {
                    *opacity = v;
                }
            }),
        ],
        FilterKind::ChromaKey { similarity, smoothness, .. } => vec![
            p("Similarity", (0.01, 1.0, 0.01), similarity, percent(similarity), |k, v| {
                if let FilterKind::ChromaKey { similarity, .. } = k {
                    *similarity = v;
                }
            }),
            p("Smoothness", (0.001, 0.5, 0.005), smoothness, percent(smoothness), |k, v| {
                if let FilterKind::ChromaKey { smoothness, .. } = k {
                    *smoothness = v;
                }
            }),
        ],
    }
}

fn find(studio: &Studio, source: SourceId, filter: uuid::Uuid) -> Option<Filter> {
    studio.collection.sources.get(&source)?.filters.iter().find(|f| f.id == filter).copied()
}

pub struct FiltersDialog {
    engine: Arc<Engine>,
    motion: Motion,
    source: Option<SourceId>,
    sliders: HashMap<(uuid::Uuid, &'static str), (Entity<SliderState>, Subscription)>,
    error: Option<String>,
    _watch: Subscription,
}

impl FiltersDialog {
    pub fn new(engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe_global::<FiltersRequest>(|this, cx| {
            this.source = cx.global::<FiltersRequest>().source;
            this.sliders.clear();
            this.error = None;
            this.motion.show();
            cx.notify();
        });
        Self { engine, motion: Motion::default(), source: None, sliders: HashMap::new(), error: None, _watch: watch }
    }

    fn apply(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Studio) -> Result<(), String>) {
        self.error = self.engine.edit(change).err();
        cx.notify();
    }

    fn slider(&mut self, source: SourceId, filter: uuid::Uuid, param: &Param, cx: &mut Context<Self>) -> Entity<SliderState> {
        let (name, (min, max, step), value, set) = (param.name, param.range, param.value, param.set);
        self.sliders
            .entry((filter, name))
            .or_insert_with(|| {
                let state = cx.new(|_| SliderState::new().min(min).max(max).step(step).default_value(value));
                let watch = cx.subscribe(&state, move |this: &mut Self, _, event: &SliderEvent, cx| {
                    let (SliderEvent::Change(v) | SliderEvent::Release(v)) = event;
                    let value = v.end();
                    let Some(mut found) = find(&this.engine.studio(), source, filter) else { return };
                    set(&mut found.kind, value);
                    this.apply(cx, |s| s.set_filter(source, found));
                });
                (state, watch)
            })
            .0
            .clone()
    }

    fn filter(&mut self, source: SourceId, at: usize, filter: Filter, cx: &mut Context<Self>) -> Div {
        let id = filter.id;
        let on = switch(("filter-on", at), filter.enabled).help(if filter.enabled { "Turn this filter off" } else { "Turn this filter on" }).on_click(cx.listener(move |this, _, _, cx| {
            this.apply(cx, |s| s.set_filter(source, Filter { enabled: !filter.enabled, ..filter }));
        }));
        let step = |name: &'static str, glyph: &'static str, up: bool, cx: &mut Context<Self>| {
            let tip = if up { "Move up: apply this filter earlier" } else { "Move down: apply this filter later" };
            icon_button((name, at), glyph).help(tip).on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |s| s.move_filter(source, id, up))))
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(on)
            .child(div().flex_1().min_w(px(0.)).child(filter.kind.label()))
            .child(step("filter-up", "chevron-up", true, cx))
            .child(step("filter-down", "chevron-down", false, cx))
            .child(icon_button(("filter-remove", at), "trash").help("Remove this filter").on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |s| s.remove_filter(source, id)))));
        let mut card = div().flex_shrink_0().flex().flex_col().gap(px(8.)).p(px(10.)).rounded(px(8.)).bg(rgb(0x25262a)).border_1().border_color(rgb(LINE)).child(header);
        if let FilterKind::ChromaKey { color, similarity, smoothness } = filter.kind {
            let mut colors = components::segments();
            for (i, (name, choice)) in [("Green", [0, 255, 0]), ("Blue", [0, 0, 255]), ("Magenta", [255, 0, 255])].into_iter().enumerate() {
                colors = colors.child(components::segment(("filter-key", at * 3 + i), name, color == choice).on_click(cx.listener(move |this, _, _, cx| {
                    let kind = FilterKind::ChromaKey { color: choice, similarity, smoothness };
                    this.apply(cx, |s| s.set_filter(source, Filter { kind, ..filter }));
                })));
            }
            card = card.child(components::row("Color to remove", colors));
        }
        for param in params(filter.kind) {
            let state = self.slider(source, id, &param, cx);
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().w(px(84.)).flex_shrink_0().text_color(rgb(MUTED)).child(param.name))
                    .child(div().flex_1().min_w(px(0.)).child(Slider::new(&state)))
                    .child(div().w(px(64.)).flex_shrink_0().flex().justify_end().child(SharedString::from(param.shown.clone()))),
            );
        }
        card
    }
}

impl Modal for FiltersDialog {
    fn motion(&mut self) -> &mut Motion {
        &mut self.motion
    }
}

impl Render for FiltersDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.motion.visible() {
            return div().into_any_element();
        }
        let found = self.source.and_then(|id| self.engine.studio().collection.sources.get(&id).map(|s| (id, s.name.clone(), (!s.kind.is_audio(), s.kind.has_sound()), s.filters.clone())));
        let Some((source, name, (seen, heard), filters)) = found else {
            // The source was removed while its filters were open.
            self.dismiss(cx);
            return div().into_any_element();
        };
        let mut body = div().id("filters-body").flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(8.)).p(px(16.));
        if filters.is_empty() {
            body = body.child(components::note("No filters yet. Add one and it applies to this source in every scene."));
        }
        for (at, filter) in filters.into_iter().enumerate() {
            body = body.child(self.filter(source, at, filter, cx));
        }
        if let Some(e) = &self.error {
            body = body.child(components::note(e.clone()));
        }
        let engine = self.engine.clone();
        let add = primary_button("filter-add", "Add filter\u{2026}").on_click(move |e: &ClickEvent, _, cx| {
            let video = FilterKind::VIDEO.iter().filter(|_| seen);
            let audio = FilterKind::AUDIO.iter().filter(|_| heard);
            let entries = video.chain(audio).map(|&kind| crate::menu::change(kind.label(), &engine, move |s| s.add_filter(source, kind))).collect();
            crate::menu::open(e.position(), entries, cx);
        });
        let frame = Frame {
            glyph: "sliders-horizontal",
            title: format!("Filters \u{00b7} {name}").into(),
            subtitle: "Applied from the top down".into(),
            width: 460.0,
            height: Some(520.0),
            // Light, so the preview behind still shows what a picture filter does.
            shade: 0x00000050,
            body: body.into_any_element(),
            footer: Some(modal::footer().child(add)),
        };
        self.present(frame, window, cx)
    }
}
