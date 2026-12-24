//! Right-click, button and selector menus, drawn over the whole window.

use gpui_kit::{Animation, AnimationExt as _, App, Bounds, Context, Div, Global, IntoElement, MouseButton, Pixels, Point, Render, SharedString, Stateful, Subscription, Window, canvas, div, ease_in_out, ease_out_quint, prelude::*, px, rgb};
use live_engine::{Engine, ItemPatch, Grip, GripKeys, Studio, drag, item_rect, scene::{ItemId, SourceKind, Transform}};
use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

/// A selector's list unfolds from its field and folds back into it.
const OPENING: Duration = Duration::from_millis(180);
const CLOSING: Duration = Duration::from_millis(160);

pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

pub enum Entry {
    Item(SharedString, Action),
    Custom(Rc<dyn Fn() -> Div>, Action),
    /// An item with a square of its color (RGB) before the label.
    Swatch(u32, SharedString, Action),
    /// Who or what the menu is about; not clickable.
    Header(SharedString),
    /// Asks once more on the spot: the first click turns the row into `sure`, the second does it.
    Confirm { label: SharedString, sure: SharedString, action: Action },
    /// A label with several short choices on one row.
    Row(SharedString, Vec<(SharedString, Action)>),
    Separator,
}

/// Colors that can mark a source in the list.
const SOURCE_COLORS: [(&str, [u8; 3]); 8] = [
    ("Red", [229, 72, 77]),
    ("Orange", [247, 107, 21]),
    ("Yellow", [245, 191, 36]),
    ("Green", [48, 164, 108]),
    ("Blue", [62, 123, 250]),
    ("Purple", [142, 78, 198]),
    ("Pink", [214, 64, 159]),
    ("Gray", [139, 141, 152]),
];

/// The choices of "Color…" for one source.
fn color_entries(engine: &Arc<Engine>, source: live_engine::scene::SourceId) -> Vec<Entry> {
    let mut entries: Vec<Entry> = SOURCE_COLORS
        .iter()
        .map(|&(name, [r, g, b])| match change(name, engine, move |s| s.set_source_color(source, Some([r, g, b]))) {
            Entry::Item(label, action) => Entry::Swatch(u32::from_be_bytes([0, r, g, b]), label, action),
            other => other,
        })
        .collect();
    entries.push(Entry::Separator);
    entries.push(change("No color", engine, move |s| s.set_source_color(source, None)));
    entries
}

pub fn item(label: impl Into<SharedString>, f: impl Fn(&mut Window, &mut App) + 'static) -> Entry {
    Entry::Item(label.into(), Rc::new(f))
}

/// A menu entry that changes the document.
pub fn change(label: impl Into<SharedString>, engine: &Arc<Engine>, f: impl Fn(&mut Studio) -> Result<(), String> + 'static) -> Entry {
    let engine = engine.clone();
    item(label, move |window, _| {
        if let Err(e) = engine.edit(&f) {
            tracing::warn!("{e}");
        }
        window.refresh();
    })
}

#[derive(Default)]
struct Request {
    serial: u64,
    at: Point<Pixels>,
    /// The selector the menu belongs to; it opens beside it instead of at `at`.
    trigger: Option<Bounds<Pixels>>,
    entries: Rc<Vec<Entry>>,
    /// Takes the place of the menu just used, where it was.
    follow: bool,
}
impl Global for Request {}

pub fn open(at: Point<Pixels>, entries: Vec<Entry>, cx: &mut App) {
    request(at, None, false, entries, cx);
}

fn request(at: Point<Pixels>, trigger: Option<Bounds<Pixels>>, follow: bool, entries: Vec<Entry>, cx: &mut App) {
    let serial = cx.try_global::<Request>().map_or(0, |r| r.serial) + 1;
    cx.set_global(Request { serial, at, trigger, follow, entries: Rc::new(entries) });
}

/// The next step of the menu just used, drawn where that one was.
pub fn follow(entries: Vec<Entry>, cx: &mut App) {
    request(Point::default(), None, true, entries, cx);
}

/// A selector: a click on `trigger` lists its choices right under it, as wide as it is.
pub fn dropdown(trigger: Stateful<Div>, entries: impl Fn(&mut App) -> Vec<Entry> + 'static) -> Div {
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let seen = bounds.clone();
    let trigger = trigger.on_click(move |_, _, cx| {
        let entries = entries(cx);
        request(Point::default(), Some(bounds.get()), false, entries, cx);
    });
    div()
        .relative()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(trigger)
        // Only measures; it takes no clicks.
        .child(canvas(move |b, _, _| seen.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
}

/// Move an item so that it sits in the middle of the canvas.
pub fn center(engine: &Arc<Engine>, id: ItemId) {
    let studio = engine.studio();
    let canvas = (studio.video.canvas_width, studio.video.canvas_height);
    let Some(item) = studio.active().items.iter().find(|i| i.id == id) else { return };
    let native = match studio.collection.sources.get(&item.source).map(|s| &s.kind) {
        Some(SourceKind::NestedScene { .. }) => Some(canvas),
        _ => engine.snapshot().sources.iter().find(|s| s.source == item.source).and_then(|s| s.size),
    };
    let Some((native, [x, y, w, h])) = native.and_then(|n| item_rect(canvas, n, &item.transform).map(|r| (n, r))) else { return };
    let delta = ((canvas.0 as f32 - w) / 2.0 - x, (canvas.1 as f32 - h) / 2.0 - y);
    let t = drag(canvas, native, &item.transform, Grip::MOVE, delta, GripKeys { free: true, crop: false }, 0.0);
    if let Err(e) = engine.edit(|s| s.set_transform(id, t)) {
        tracing::warn!("{e}");
    }
}

/// The source's own size at the top left corner, not cropped.
pub fn reset() -> Transform {
    Transform { native_scale: true, ..Transform::default() }
}

/// What a right click on a source offers, in the list or in the preview.
pub fn item_entries(engine: &Arc<Engine>, id: ItemId) -> Vec<Entry> {
    let studio = engine.studio();
    let items = &studio.active().items;
    let Some(at) = items.iter().position(|i| i.id == id) else { return vec![] };
    let (source, visible, locked) = (items[at].source, items[at].visible, items[at].locked);
    // A sound has no place on the canvas.
    let sound = studio.collection.sources.get(&source).is_some_and(|s| s.kind.is_audio());
    let centered = engine.clone();
    let quarter = items[at].transform.rotation + 90.0;
    let patch = |label: &'static str, p: ItemPatch| change(label, engine, move |s| s.update_item(id, &p));
    let mut entries = vec![
        item("Properties\u{2026}", move |_, cx| crate::add_source::edit(source, cx)),
        item("Transform\u{2026}", move |_, cx| crate::dialogs::transform(id, cx)),
        Entry::Separator,
        patch("Fit to screen", ItemPatch { fit_to_canvas: Some(true), ..Default::default() }),
        patch("Rotate 90\u{00b0}", ItemPatch { rotation: Some(quarter), ..Default::default() }),
        item("Center on screen", move |window, _| {
            center(&centered, id);
            window.refresh();
        }),
        change("Reset transform", engine, move |s| s.set_transform(id, reset())),
        Entry::Separator,
        patch(if visible { "Hide" } else { "Show" }, ItemPatch { visible: Some(!visible), ..Default::default() }),
        patch(if locked { "Unlock" } else { "Lock" }, ItemPatch { locked: Some(!locked), ..Default::default() }),
        change("Move up", engine, move |s| s.reorder_item(id, at + 1)),
        change("Move down", engine, move |s| s.reorder_item(id, at.saturating_sub(1))),
        Entry::Separator,
        {
            let engine = engine.clone();
            item("Color\u{2026}", move |_, cx| follow(color_entries(&engine, source), cx))
        },
        Entry::Separator,
        change("Remove", engine, move |s| s.remove_item(id)),
    ];
    if sound {
        // Everything between "Properties" and "Hide" is about its place on the canvas.
        entries.drain(1..7);
        entries.insert(1, Entry::Separator);
    }
    entries.insert(1, item("Filters\\u{2026}", move |_, cx| crate::filters::request(source, cx)));
    entries
}

pub struct ContextMenu {
    open: bool,
    /// Still drawn while it folds away.
    closing: bool,
    /// The `Confirm` row clicked once.
    armed: Option<usize>,
    /// Where the last menu was drawn.
    drawn: (f32, f32),
    _watch: Subscription,
}

impl ContextMenu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let watch = cx.observe_global::<Request>(|this, cx| {
            this.open = true;
            this.closing = false;
            this.armed = None;
            cx.notify();
        });
        Self { open: false, closing: false, armed: None, drawn: (0.0, 0.0), _watch: watch }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let Some((serial, selector)) = cx.try_global::<Request>().map(|r| (r.serial, r.trigger.is_some())) else { return };
        cx.notify();
        // Only a selector's list has a way out to play.
        if !selector {
            self.open = false;
            return;
        }
        self.closing = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSING).await;
            let _ = this.update(cx, |this, cx| {
                if this.closing && cx.try_global::<Request>().is_some_and(|r| r.serial == serial) {
                    this.open = false;
                    this.closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

const WIDTH: f32 = 220.0;
const ROW: f32 = 26.0;

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(request) = cx.try_global::<Request>().filter(|_| self.open) else { return div().into_any_element() };
        let (at, trigger, follow, entries, serial) = (request.at, request.trigger, request.follow, request.entries.clone(), request.serial);
        let closing = self.closing;
        let height: f32 = entries.iter().map(|e| if matches!(e, Entry::Separator) { 9.0 } else { ROW }).sum::<f32>() + 10.0;
        // Kept inside the window.
        let view = window.viewport_size();
        let (left, top, width, height, down) = match trigger {
            // Under the selector, or above it when there is more room there; never over it. A
            // list longer than the room scrolls.
            Some(t) => {
                let below = f32::from(view.height) - f32::from(t.bottom()) - 6.0;
                let above = f32::from(t.top()) - 6.0;
                let down = height <= below || below >= above;
                let height = height.min(if down { below } else { above });
                let top = if down { f32::from(t.bottom()) + 2.0 } else { f32::from(t.top()) - 2.0 - height };
                (f32::from(t.left()), top, f32::from(t.size.width), height, down)
            }
            None => {
                // A list longer than the window scrolls.
                let height = height.min(f32::from(view.height) - 8.0);
                let (x, y) = if follow { self.drawn } else { (f32::from(at.x), f32::from(at.y)) };
                let left = x.min(f32::from(view.width) - WIDTH - 4.0).max(0.0);
                let top = y.min(f32::from(view.height) - height - 4.0).max(0.0);
                self.drawn = (left, top);
                (left, top, WIDTH, height, true)
            }
        };
        let mut list = div()
            .id("menu-list")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .max_h(px(height))
            .overflow_y_scroll()
            .py(px(4.))
            .flex()
            .flex_col()
            .bg(rgb(0x26272b))
            .border_1()
            .border_color(rgb(0x45464d))
            .rounded(px(5.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (i, entry) in entries.iter().enumerate() {
            list = match entry {
                Entry::Separator => list.child(div().h(px(1.)).flex_shrink_0().my(px(4.)).bg(rgb(0x45464d))),
                Entry::Header(name) => list.child(div().h(px(ROW)).flex_shrink_0().px(px(12.)).flex().items_center().text_color(rgb(0x9a9ca5)).child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(name.clone()))),
                Entry::Confirm { label, sure, action } => {
                    let action = action.clone();
                    let armed = self.armed == Some(i);
                    list.child(
                        div()
                            .id(("menu-entry", i))
                            .h(px(ROW))
                            .flex_shrink_0()
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .when(armed, |s| s.bg(rgb(0xc93a3f)))
                            .hover(|s| s.bg(rgb(0xe5484d)))
                            .child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(if armed { sure.clone() } else { label.clone() }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.closing {
                                    return;
                                }
                                if this.armed != Some(i) {
                                    this.armed = Some(i);
                                    cx.notify();
                                    return;
                                }
                                this.close(cx);
                                action(window, cx);
                            })),
                    )
                }
                Entry::Row(label, choices) => {
                    let mut row = div().h(px(ROW)).flex_shrink_0().px(px(12.)).flex().items_center().gap(px(2.)).child(div().flex_1().min_w(px(0.)).whitespace_nowrap().child(label.clone()));
                    for (j, (choice, action)) in choices.iter().enumerate() {
                        let action = action.clone();
                        row = row.child(
                            div()
                                .id(("menu-choice", i * 16 + j))
                                .h(px(20.))
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .bg(rgb(0x35363c))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0xe5484d)))
                                .child(choice.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if this.closing {
                                        return;
                                    }
                                    this.close(cx);
                                    action(window, cx);
                                })),
                        );
                    }
                    list.child(row)
                }
                Entry::Item(_, action) | Entry::Swatch(_, _, action) | Entry::Custom(_, action) => {
                    let action = action.clone();
                    let content = match entry {
                        Entry::Custom(render, _) => render(),
                        Entry::Item(label, _) | Entry::Swatch(_, label, _) => {
                            let mut row = div().flex().items_center().min_w(px(0.));
                            if let Entry::Swatch(color, ..) = entry {
                                row = row.child(div().size(px(12.)).mr(px(8.)).flex_shrink_0().rounded(px(3.)).bg(rgb(*color)));
                            }
                            row.child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(label.clone()))
                        }
                        _ => unreachable!(),
                    };
                    let hover = if matches!(entry, Entry::Custom(..)) { 0x393b42 } else { 0xe5484d };
                    list.child(
                        div()
                            .id(("menu-entry", i))
                            .h(px(ROW))
                            .flex_shrink_0()
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(hover)))
                            .child(content)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.closing {
                                    return;
                                }
                                this.close(cx);
                                action(window, cx);
                            })),
                    )
                }
            };
        }
        let list = if trigger.is_some() {
            // Closing needs a curve that starts gently: one that eases out is nearly done in the
            // first few frames and reads as the list just vanishing.
            let timing = if closing { Animation::new(CLOSING).with_easing(ease_in_out) } else { Animation::new(OPENING).with_easing(ease_out_quint()) };
            list.with_animation(("menu-motion", serial * 2 + closing as u64), timing, move |list, t| {
                let shown = if closing { 1.0 - t } else { t };
                // The edge next to the field stays put, so the list never covers it.
                let top = if down { top } else { top + height * (1.0 - shown) };
                list.top(px(top)).max_h(px(height * shown)).opacity(shown)
            })
            .into_any_element()
        } else {
            list.into_any_element()
        };
        let backdrop = div().absolute().top_0().left_0().size_full().text_size(px(12.)).text_color(rgb(0xe3e4e7));
        // A list on its way out takes no more clicks: they go to what is behind it.
        let backdrop = if closing {
            backdrop
        } else {
            backdrop
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close(cx)))
        };
        backdrop.child(list).into_any_element()
    }
}
