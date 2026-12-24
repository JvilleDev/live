//! OBS's "Edit Transform" dialog and the properties of an added transition.

use crate::components::{self, Help as _, MUTED,chip, error_text, primary_button};
use crate::modal::{self, Frame, Modal, Motion};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{App, Context,Div, Entity, Global, IntoElement, PathPromptOptions, Render, Subscription, Window, div, prelude::*, px, rgb};
use live_engine::{
    Custom, Direction, Effect, Engine, Grip, GripKeys, ItemPatch, Shape, drag, item_rect,
    scene::{ItemId, SourceKind},
};
use std::sync::Arc;

#[derive(Clone)]
enum Which {
    Transform(ItemId),
    /// The transition being changed, by name, or the kind being added.
    Transition(Option<String>, Effect),
}

struct Request {
    serial: u64,
    which: Which,
}
impl Global for Request {}

fn open(which: Which, cx: &mut App) {
    let serial = cx.try_global::<Request>().map_or(0, |r| r.serial) + 1;
    cx.set_global(Request { serial, which });
}

pub fn transform(item: ItemId, cx: &mut App) {
    open(Which::Transform(item), cx);
}

pub fn new_transition(kind: Effect, cx: &mut App) {
    open(Which::Transition(None, kind), cx);
}

pub fn edit_transition(name: String, cx: &mut App) {
    let kind = Effect::kinds()[0].clone();
    open(Which::Transition(Some(name), kind), cx);
}

const SHORT: [&str; 10] = ["X", "Y", "W", "H", "L", "R", "T", "B", "px", "\u{00b0}"];

pub struct Dialogs {
    engine: Arc<Engine>,
    /// What the dialog is about; it stays while the dialog fades out.
    open: Option<Which>,
    motion: Motion,
    /// X, Y, width, height, the four crops, the corner radius and the rotation, and what they were last filled with.
    fields: Vec<(Entity<InputState>, Subscription)>,
    filled: Option<[i32; 10]>,
    /// The settings being edited.
    effect: Effect,
    name: Option<Entity<InputState>>,
    point: Option<Entity<InputState>>,
    refill: bool,
    error: Option<String>,
    _watch: Subscription,
}

impl Dialogs {
    pub fn new(engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe_global::<Request>(|this, cx| {
            let which = cx.global::<Request>().which.clone();
            if let Which::Transition(old, kind) = &which {
                let studio = this.engine.studio();
                let found = studio.custom_transitions.iter().find(|c| Some(&c.name) == old.as_ref());
                this.effect = found.map_or_else(|| kind.clone(), |c| c.effect.clone());
            }
            this.open = Some(which);
            this.motion.show();
            this.filled = None;
            this.error = None;
            this.refill = true;
            cx.notify();
        });
        Self { engine, open: None, motion: Motion::default(), fields: Vec::new(), filled: None, effect: Effect::kinds()[0].clone(), name: None, point: None, refill: false, error: None, _watch: watch }
    }

    /// The item being transformed: its source's size and where it is drawn.
    fn measured(&self, id: ItemId) -> Option<((u32, u32), [f32; 4])> {
        let studio = self.engine.studio();
        let canvas = (studio.video.canvas_width, studio.video.canvas_height);
        let item = studio.active().items.iter().find(|i| i.id == id)?;
        let native = match studio.collection.sources.get(&item.source)?.kind {
            SourceKind::NestedScene { .. } => canvas,
            _ => self.engine.snapshot().sources.iter().find(|s| s.source == item.source)?.size?,
        };
        Some((native, item_rect(canvas, native, &item.transform)?))
    }

    fn apply(&mut self, field: usize, value: f32, cx: &mut Context<Self>) {
        let (Some(&Which::Transform(id)), Some(shown)) = (self.open.as_ref(), self.filled) else { return };
        if !value.is_finite() || value.round() as i32 == shown[field] || ((2..4).contains(&field) && value < 1.0) {
            return;
        }
        let result = if field == 9 {
            self.engine.edit(|s| s.update_item(id, &ItemPatch { rotation: Some(value), ..Default::default() }))
        } else if field >= 4 {
            let v = Some(value.max(0.0) as u32);
            let mut patch = ItemPatch::default();
            *[&mut patch.crop_left, &mut patch.crop_right, &mut patch.crop_top, &mut patch.crop_bottom, &mut patch.crop_radius][field - 4] = v;
            self.engine.edit(|s| s.update_item(id, &patch))
        } else {
            let Some((native, [x, y, w, h])) = self.measured(id) else { return };
            let studio = self.engine.studio();
            let Some(item) = studio.active().items.iter().find(|i| i.id == id) else { return };
            let canvas = (studio.video.canvas_width, studio.video.canvas_height);
            let (grip, delta) = match field {
                0 => (Grip::MOVE, (value - x, 0.0)),
                1 => (Grip::MOVE, (0.0, value - y)),
                2 => (Grip { x: 1, y: 0 }, (value - w, 0.0)),
                _ => (Grip { x: 0, y: 1 }, (0.0, value - h)),
            };
            let t = drag(canvas, native, &item.transform, grip, delta, GripKeys { free: true, crop: false }, 0.0);
            self.engine.edit(|s| s.set_transform(id, t))
        };
        self.error = result.err();
        self.filled = None;
        cx.notify();
    }

    fn transform_body(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.fields.is_empty() {
            for field in 0..SHORT.len() {
                let input = cx.new(|cx| InputState::new(window, cx));
                // Enter or leaving the field applies it.
                let watch = cx.subscribe_in(&input, window, move |this, input, event, _, cx| {
                    if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        return;
                    }
                    let Ok(value) = input.read(cx).value().trim().parse::<f32>() else { return };
                    this.apply(field, value, cx);
                });
                self.fields.push((input, watch));
            }
        }
        let item = self.engine.studio().active().items.iter().find(|i| i.id == id).map(|i| (i.transform.crop, i.transform.rotation));
        let (Some((c, turned)), Some((_, rect))) = (item, self.measured(id)) else {
            return div().text_color(rgb(MUTED)).child("This source has no picture to place right now.");
        };
        let r = rect.map(|v| v.round() as i32);
        let now = [r[0], r[1], r[2], r[3], c.left as i32, c.right as i32, c.top as i32, c.bottom as i32, c.radius as i32, turned.round() as i32];
        if self.filled != Some(now) {
            self.filled = Some(now);
            for ((input, _), value) in self.fields.iter().zip(now) {
                input.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
            }
        }
        let boxed = |at: usize| div().flex_1().min_w(px(0.)).flex().items_center().gap(px(6.)).child(components::note(SHORT[at])).children(self.fields.get(at).map(|(input, _)| div().flex_1().child(Input::new(input))));
        let pair = |a: usize, b: usize| div().flex().gap(px(8.)).child(boxed(a)).child(boxed(b));
        let place = components::section("Place").child(components::row("Position", pair(0, 1))).child(components::row("Size", pair(2, 3))).child(components::row("Rotation", div().flex().child(boxed(9))));
        let cropped = components::section("Crop").child(components::row("Sides", pair(4, 5))).child(components::row("Top, bottom", pair(6, 7))).child(components::row("Corner radius", div().flex().child(boxed(8))));
        let act = |this: &mut Self, f: &dyn Fn(&Arc<Engine>) -> Result<(), String>, cx: &mut Context<Self>| {
            this.error = f(&this.engine).err();
            this.filled = None;
            cx.notify();
        };
        let buttons = div()
            .flex()
            .gap(px(6.))
            .child(chip("tr-fit", "Fit to screen").help("Scale it to fit inside the canvas").on_click(cx.listener(move |this, _, _, cx| {
                act(this, &|e| e.edit(|s| s.update_item(id, &ItemPatch { fit_to_canvas: Some(true), ..Default::default() })), cx)
            })))
            .child(chip("tr-center", "Center").help("Move it to the middle of the canvas, keeping its size").on_click(cx.listener(move |this, _, _, cx| {
                act(
                    this,
                    &|e| {
                        crate::menu::center(e, id);
                        Ok(())
                    },
                    cx,
                )
            })))
            .child(chip("tr-reset", "Reset").help("Its own size at the top left corner, with no crop or rotation").on_click(cx.listener(move |this, _, _, cx| act(this, &|e| e.edit(|s| s.set_transform(id, crate::menu::reset())), cx))));
        div().flex().flex_col().gap(px(10.)).child(place).child(cropped).child(buttons)
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    if let (Effect::Stinger { path, .. }, Some(chosen)) = (&mut this.effect, paths.first()) {
                        *path = chosen.to_string_lossy().into_owned();
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn save_transition(&mut self, cx: &mut Context<Self>) {
        let read = |i: &Option<Entity<InputState>>| i.as_ref().map(|p| p.read(cx).value().trim().to_string()).unwrap_or_default();
        let (name, point) = (read(&self.name), read(&self.point));
        let Some(Which::Transition(old, _)) = self.open.clone() else { return };
        let mut effect = self.effect.clone();
        if let Effect::Stinger { point_ms, .. } = &mut effect {
            match point.parse() {
                Ok(v) => *point_ms = v,
                Err(_) => {
                    self.error = Some("Write the transition point in milliseconds.".into());
                    return cx.notify();
                }
            }
        }
        match self.engine.edit(|s| s.save_custom(old.as_deref(), Custom { name, effect })) {
            Ok(()) => self.dismiss(cx),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    /// Joined choices; picking one changes the settings being edited.
    fn choose<V: Copy + PartialEq + 'static>(&self, id: &'static str, choices: &[(V, &'static str)], current: V, set: fn(&mut Effect, V), cx: &mut Context<Self>) -> Div {
        let mut row = components::segments();
        for (i, &(value, label)) in choices.iter().enumerate() {
            row = row.child(components::segment((id, i), label, current == value).on_click(cx.listener(move |this, _, _, cx| {
                set(&mut this.effect, value);
                cx.notify();
            })));
        }
        row
    }

    fn toggle(&self, id: &'static str, on: bool, flip: fn(&mut Effect), cx: &mut Context<Self>) -> Div {
        div().flex().child(components::switch(id, on).on_click(cx.listener(move |this, _, _, cx| {
            flip(&mut this.effect);
            cx.notify();
        })))
    }

    fn transition_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let name = self.name.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx))).clone();
        let point = self.point.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx))).clone();
        if std::mem::take(&mut self.refill) {
            let current = match &self.open {
                Some(Which::Transition(Some(old), _)) => old.clone(),
                _ => {
                    // "Swipe", "Swipe 2", ...
                    let studio = self.engine.studio();
                    let base = self.effect.label();
                    let taken = |n: &str| studio.custom_transitions.iter().any(|c| c.name == n);
                    std::iter::once(base.to_string()).chain((2..).map(|i| format!("{base} {i}"))).find(|n| !taken(n)).unwrap_or_default()
                }
            };
            name.update(cx, |s, cx| s.set_value(current, window, cx));
            let ms = match &self.effect {
                Effect::Stinger { point_ms, .. } => *point_ms,
                _ => 0,
            };
            point.update(cx, |s, cx| s.set_value(ms.to_string(), window, cx));
        }
        let named = components::section("").child(components::row("Name", Input::new(&name)));
        let set_direction: fn(&mut Effect, Direction) = |e, v| {
            if let Effect::Swipe { direction, .. } | Effect::Slide { direction } = e {
                *direction = v;
            }
        };
        let options = match self.effect.clone() {
            Effect::Swipe { direction, swipe_in } => {
                let toggle = self.toggle("swipe-in", swipe_in, |e| {
                    if let Effect::Swipe { swipe_in, .. } = e {
                        *swipe_in = !*swipe_in;
                    }
                }, cx);
                components::section("Swipe")
                    .child(components::row("Direction", self.choose("dir", &Direction::ALL, direction, set_direction, cx)))
                    .child(components::row("Swipe in", toggle))
                    .child(components::note("On: the new scene comes over the old one."))
            }
            Effect::Slide { direction } => components::section("Slide").child(components::row("Direction", self.choose("dir", &Direction::ALL, direction, set_direction, cx))),
            Effect::FadeToColor { color, point_pct } => {
                let choices: [[u8; 3]; 5] = [[0, 0, 0], [255, 255, 255], [29, 30, 36], [229, 72, 77], [145, 70, 255]];
                let mut colors = div().flex().gap(px(8.));
                for (i, value) in choices.into_iter().enumerate() {
                    let [r, g, b] = value;
                    colors = colors.child(components::swatch(("color", i), u32::from_be_bytes([0, r, g, b]), color == value).on_click(cx.listener(move |this, _, _, cx| {
                        if let Effect::FadeToColor { color, .. } = &mut this.effect {
                            *color = value;
                        }
                        cx.notify();
                    })));
                }
                let points = self.choose("point", &[(25u8, "25%"), (50, "50%"), (75, "75%")], point_pct, |e, v| {
                    if let Effect::FadeToColor { point_pct, .. } = e {
                        *point_pct = v;
                    }
                }, cx);
                components::section("Fade to color").child(components::row("Color", colors)).child(components::row("Scene changes", points))
            }
            Effect::LumaWipe { shape, softness_pct, invert } => {
                let current = Shape::ALL.iter().find(|s| s.0 == shape).map_or("", |s| s.1);
                let me = cx.entity().downgrade();
                let shapes = crate::menu::dropdown(components::select("shape", current), move |_| {
                    Shape::ALL
                        .into_iter()
                        .map(|(value, label)| {
                            let me = me.clone();
                            crate::menu::item(label, move |_, cx| {
                                let _ = me.update(cx, |this, cx| {
                                    if let Effect::LumaWipe { shape, .. } = &mut this.effect {
                                        *shape = value;
                                    }
                                    cx.notify();
                                });
                            })
                        })
                        .collect()
                });
                let edge = self.choose("soft", &[(0u8, "Hard"), (3, "Slight"), (15, "Soft"), (50, "Very soft")], softness_pct, |e, v| {
                    if let Effect::LumaWipe { softness_pct, .. } = e {
                        *softness_pct = v;
                    }
                }, cx);
                let flip = self.toggle("invert", invert, |e| {
                    if let Effect::LumaWipe { invert, .. } = e {
                        *invert = !*invert;
                    }
                }, cx);
                components::section("Wipe").child(components::row("Shape", shapes)).child(components::row("Edge", edge)).child(components::row("Invert", flip))
            }
            Effect::Stinger { path, .. } => {
                let file = if path.is_empty() {
                    "WebM or MOV with transparency".to_string()
                } else {
                    std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or(&path).to_string()
                };
                let picker = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_color(rgb(MUTED)).child(file))
                    .child(chip("st-file", "Browse\u{2026}").on_click(cx.listener(|this, _, _, cx| this.browse(cx))));
                let at = div().flex().items_center().gap(px(8.)).child(div().w(px(100.)).child(Input::new(&point))).child(components::note("ms into the video"));
                components::section("Stinger")
                    .child(components::row("Video", picker))
                    .child(components::row("Scene changes", at))
                    .child(components::note("Its sound goes to the \"Media\" channel (viewers hear it, you do not)."))
            }
        };
        div().flex().flex_col().gap(px(10.)).child(named).child(options)
    }
}

impl Modal for Dialogs {
    fn motion(&mut self) -> &mut Motion {
        &mut self.motion
    }
}

impl Render for Dialogs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(which) = self.open.clone().filter(|_| self.motion.visible()) else { return div().into_any_element() };
        let saves = matches!(which, Which::Transition(..));
        let (glyph, title, subtitle, body) = match which {
            Which::Transform(id) => {
                let studio = self.engine.studio();
                let name = studio.active().items.iter().find(|i| i.id == id).and_then(|i| studio.collection.sources.get(&i.source)).map(|s| s.name.clone()).unwrap_or_default();
                ("move", name, "Edit transform".to_string(), self.transform_body(id, window, cx))
            }
            Which::Transition(old, _) => {
                let label = self.effect.label();
                let (title, subtitle) = match old {
                    Some(name) => (name, format!("{label} transition \u{00b7} Properties")),
                    None => (format!("New {label}"), "Scene transition".to_string()),
                };
                ("blend", title, subtitle, self.transition_body(window, cx))
            }
        };
        let mut footer = modal::footer().child(components::button("dg-close", if saves { "Cancel" } else { "Close" }).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))));
        if saves {
            footer = footer.child(primary_button("dg-save", "Save").on_click(cx.listener(|this, _, _, cx| this.save_transition(cx))));
        }
        let content = div()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(body)
            .children(self.error.clone().map(error_text));
        let frame = Frame {
            glyph,
            title: title.into(),
            subtitle: subtitle.into(),
            width: 480.,
            height: None,
            // Lighter, so the preview stays visible while placing a source.
            shade: 0x00000066,
            body: content.into_any_element(),
            footer: Some(footer),
        };
        self.present(frame, window, cx)
    }
}
