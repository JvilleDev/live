//! The preview picture, edited with the pointer as in OBS: click to select, drag to move, drag a
//! handle to resize (Shift: free proportions, Alt: crop), Ctrl to stop snapping, arrows to nudge.
//! Sides resize around the middle of the other axis.

use crate::components::{Help as _, ACCENT, GREEN,MUTED, RAISED, muted_text, primary_button};
use crate::panels::{LivePanel, SelectedItem, selected};
use gpui_kit::{
    AnyElement, Bounds, Context, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, Role, Window, canvas, div, img, prelude::*,
    px, rgb,
};
use live_engine::{
    Grip, GripKeys, ItemPatch, PreviewFrame, drag, item_rect, pick,
    scene::{ItemId, SourceKind, Transform},
};
use std::{cell::Cell, rc::Rc, sync::Arc};

/// Half the side of a resize handle, and how close the pointer must be to take it.
const HANDLE: f32 = 4.0;
const REACH: f32 = 9.0;
/// Snapping distance on screen.
const SNAP: f32 = 8.0;
const GRIPS: [(i8, i8); 8] = [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];

/// A drag in progress.
#[derive(Clone, Copy)]
pub(crate) struct Dragging {
    item: ItemId,
    grip: Grip,
    from: Point<Pixels>,
    start: Transform,
    native: (u32, u32),
    moved: bool,
    /// Selected instead of `item` if the button comes up without the pointer having moved.
    click: ItemId,
}

/// Where the canvas is drawn inside the panel: origin and screen pixels per canvas pixel.
#[derive(Clone, Copy)]
struct View {
    x: f32,
    y: f32,
    scale: f32,
}

impl View {
    fn fit(bounds: Bounds<Pixels>, canvas: (u32, u32)) -> View {
        let (w, h) = (f32::from(bounds.size.width) - 16.0, f32::from(bounds.size.height) - 16.0);
        let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
        let scale = (w / cw).min(h / ch).max(0.01);
        View { x: 8.0 + (w - cw * scale) / 2.0, y: 8.0 + (h - ch * scale) / 2.0, scale }
    }

    /// Canvas rectangle to panel coordinates.
    fn place(&self, r: [f32; 4]) -> [f32; 4] {
        [self.x + r[0] * self.scale, self.y + r[1] * self.scale, r[2] * self.scale, r[3] * self.scale]
    }
}

fn grip_point(r: [f32; 4], g: (i8, i8)) -> (f32, f32) {
    (r[0] + r[2] * (g.0 + 1) as f32 / 2.0, r[1] + r[3] * (g.1 + 1) as f32 / 2.0)
}

fn contains(r: [f32; 4], p: (f32, f32)) -> bool {
    p.0 >= r[0] && p.1 >= r[1] && p.0 <= r[0] + r[2] && p.1 <= r[1] + r[3]
}

/// The corners of `r` once turned as the item is, in the same coordinates.
fn corners(r: [f32; 4], t: &Transform) -> [(f32, f32); 4] {
    let (ox, oy) = (r[0] + t.origin.0 * r[2], r[1] + t.origin.1 * r[3]);
    let (sin, cos) = t.rotation.to_radians().sin_cos();
    [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(u, v)| {
        let (dx, dy) = (r[0] + u * r[2] - ox, r[1] + v * r[3] - oy);
        (ox + dx * cos - dy * sin, oy + dx * sin + dy * cos)
    })
}

/// The upright box around the turned item.
fn bounds_of(r: [f32; 4], t: &Transform) -> [f32; 4] {
    let points = corners(r, t);
    let (x0, y0) = points.iter().fold((f32::MAX, f32::MAX), |a, p| (a.0.min(p.0), a.1.min(p.1)));
    let (x1, y1) = points.iter().fold((f32::MIN, f32::MIN), |a, p| (a.0.max(p.0), a.1.max(p.1)));
    [x0, y0, x1 - x0, y1 - y0]
}

/// Whether the pointer is on the item, turned or not.
fn on_item(r: [f32; 4], t: &Transform, p: (f32, f32)) -> bool {
    let (ox, oy) = (r[0] + t.origin.0 * r[2], r[1] + t.origin.1 * r[3]);
    let (sin, cos) = t.rotation.to_radians().sin_cos();
    let (dx, dy) = (p.0 - ox, p.1 - oy);
    contains(r, (ox + dx * cos + dy * sin, oy - dx * sin + dy * cos))
}

/// Turn the engine's newest picture into one GPUI can draw, releasing the previous one.
fn upload(shown: &mut Option<(u64, Arc<RenderImage>)>, frame: Option<&PreviewFrame>, window: &mut Window, cx: &mut Context<LivePanel>) {
    let Some(p) = frame else {
        if let Some((_, old)) = shown.take() {
            cx.drop_image(old, Some(window));
        }
        return;
    };
    if shown.as_ref().map(|(s, _)| *s) == Some(p.seq) {
        return;
    }
    let Some(rgba) = image::RgbaImage::from_raw(p.width, p.height, p.bgra.clone()) else { return };
    let new = Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]));
    if let Some((_, old)) = shown.replace((p.seq, new)) {
        cx.drop_image(old, Some(window));
    }
}

/// One of the two halves of studio mode: its name above its picture.
fn half(title: &'static str, content: impl IntoElement) -> gpui_kit::Div {
    div().flex_1().min_w(px(0.)).h_full().flex().flex_col()
        .child(div().flex_shrink_0().h(px(20.)).flex().justify_center().items_center().child(muted_text(title)))
        .child(content)
}

impl LivePanel {
    /// Items of the active scene that are on screen, bottom first, with their canvas rectangles.
    fn placed_items(&self) -> Vec<(ItemId, [f32; 4], bool, (u32, u32), Transform)> {
        let studio = self.engine.studio();
        let snap = self.engine.snapshot();
        let canvas = (studio.video.canvas_width, studio.video.canvas_height);
        studio
            .active()
            .items
            .iter()
            .filter(|i| i.visible)
            .filter_map(|i| {
                let native = match studio.collection.sources.get(&i.source)?.kind {
                    SourceKind::NestedScene { .. } => canvas,
                    SourceKind::LiveCaptions { avatar: Some(_), .. } => return None,
                    _ => snap.sources.iter().find(|s| s.source == i.source)?.size?,
                };
                Some((i.id, item_rect(canvas, native, &i.transform)?, i.locked, native, i.transform))
            })
            .collect()
    }

    fn view(&self) -> View {
        let studio = self.engine.studio();
        View::fit(self.preview_bounds.get(), (studio.video.canvas_width, studio.video.canvas_height))
    }

    /// Pointer position relative to the panel.
    fn local(&self, p: Point<Pixels>) -> (f32, f32) {
        let o = self.preview_bounds.get().origin;
        (f32::from(p.x - o.x), f32::from(p.y - o.y))
    }

    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (view, at) = (self.view(), self.local(e.position));
        let items = self.placed_items();
        let current = selected(cx).and_then(|id| items.iter().find(|i| i.0 == id));
        // A handle of the selected item first, then what `pick` says of the items under the pointer.
        // A turned item has no handles: its size is changed in the Transform dialog.
        let handle = current.filter(|i| !i.2 && i.4.rotation == 0.0).and_then(|i| {
            let r = view.place(i.1);
            GRIPS.into_iter().find(|g| {
                let (x, y) = grip_point(r, *g);
                (x - at.0).abs() <= REACH && (y - at.1).abs() <= REACH
            })
            .map(|g| (i, Grip { x: g.0, y: g.1 }, i.0))
        });
        let hit = handle.or_else(|| {
            let under: Vec<_> = items.iter().filter(|i| !i.2 && on_item(view.place(i.1), &i.4, at)).map(|i| (i.0, (i.1[2] * i.1[3]).abs())).collect();
            let (held, click) = pick(&under, current.map(|i| i.0))?;
            Some((items.iter().find(|i| i.0 == held)?, Grip::MOVE, click))
        });
        cx.set_global(SelectedItem(hit.map(|(i, _, _)| i.0)));
        self.dragging = hit.map(|(i, grip, click)| Dragging { item: i.0, grip, from: e.position, start: i.4, native: i.3, moved: false, click });
        cx.notify();
    }

    fn pointer(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut d) = self.dragging else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            return self.release(cx);
        }
        let view = self.view();
        let delta = (f32::from(e.position.x - d.from.x), f32::from(e.position.y - d.from.y));
        // A click that wobbles a pixel or two is not a move.
        if !d.moved && delta.0.abs() < 3.0 && delta.1.abs() < 3.0 {
            return;
        }
        if !d.moved {
            self.engine.begin_drag();
        }
        d.moved = true;
        self.dragging = Some(d);
        let keys = GripKeys { free: e.modifiers.shift, crop: e.modifiers.alt };
        let studio = self.engine.studio();
        let canvas = (studio.video.canvas_width, studio.video.canvas_height);
        let reach = if e.modifiers.control || d.start.rotation != 0.0 { 0.0 } else { SNAP / view.scale };
        let t = drag(canvas, d.native, &d.start, d.grip, (delta.0 / view.scale, delta.1 / view.scale), keys, reach);
        self.engine.drag_item(d.item, t);
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.dragging.take() else { return };
        if d.moved {
            self.message = self.engine.save().err();
            cx.notify();
        } else if d.click != d.item {
            cx.set_global(SelectedItem(Some(d.click)));
            cx.notify();
        }
    }

    /// Right click: the menu of the source under the pointer.
    fn context(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let (view, at) = (self.view(), self.local(e.position));
        let items = self.placed_items();
        let under = |i: &&(ItemId, [f32; 4], bool, (u32, u32), Transform)| on_item(view.place(i.1), &i.4, at);
        // The same one a drag would take.
        let below: Vec<_> = items.iter().filter(under).map(|i| (i.0, (i.1[2] * i.1[3]).abs())).collect();
        let hit = pick(&below, selected(cx)).map(|(held, _)| held);
        if let Some(id) = hit {
            cx.set_global(SelectedItem(Some(id)));
            crate::menu::open(e.position, crate::menu::item_entries(&self.engine, id), cx);
            cx.notify();
        }
    }

    /// Arrow keys move the selected item by 1 pixel, or 10 with Shift.
    fn nudge(&mut self, key: &str, modifiers: Modifiers, cx: &mut Context<Self>) {
        let step = if modifiers.shift { 10.0 } else { 1.0 };
        let (dx, dy) = match key {
            "left" => (-step, 0.0),
            "right" => (step, 0.0),
            "up" => (0.0, -step),
            "down" => (0.0, step),
            _ => return,
        };
        let studio = self.engine.studio();
        let Some(item) = selected(cx).and_then(|id| studio.active().items.iter().find(|i| i.id == id && !i.locked)) else { return };
        let (id, x, y) = (item.id, item.transform.x + dx, item.transform.y + dy);
        self.edit(cx, |s| s.update_item(id, &ItemPatch { x: Some(x), y: Some(y), ..Default::default() }));
    }

    pub(crate) fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.engine.snapshot();
        let studio = self.engine.studio();
        upload(&mut self.image, snap.preview.as_deref(), window, cx);
        let studio_mode = studio.program.is_some();
        upload(&mut self.program_image, snap.program.as_deref().filter(|_| studio_mode), window, cx);
        let bounds: Rc<Cell<Bounds<Pixels>>> = self.preview_bounds.clone();
        let measure = canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full();
        let view = self.view();
        let full = view.place([0.0, 0.0, studio.video.canvas_width as f32, studio.video.canvas_height as f32]);
        let at = |r: [f32; 4]| div().absolute().left(px(r[0])).top(px(r[1])).w(px(r[2])).h(px(r[3]));
        let mut area = div()
            .id("preview")
            .role(Role::Group)
            .aria_label("Scene preview")
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(RAISED))
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| this.context(e, cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.pointer(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.release(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.release(cx)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.nudge(&e.keystroke.key, e.keystroke.modifiers, cx)))
            .child(measure);
        let mut canvas_frame = at(full).bg(rgb(0x000000));
        if studio.active().items.is_empty() {
            canvas_frame = canvas_frame.flex().items_center().justify_center().child(muted_text("Empty scene \u{2014} add a source in Sources"));
        } else if let Some((_, picture)) = &self.image {
            canvas_frame = canvas_frame.child(img(picture.clone()).size_full());
        }
        area = area.child(canvas_frame).child(at(full).border_1().border_color(rgb(0x666971)));
        // Captions have no picture while nobody speaks: mark where they will appear. This is drawn
        // over the preview only, never into what viewers see.
        let silent = self.placed_items().into_iter().filter(|item| {
            studio.active().items.iter().find(|i| i.id == item.0).is_some_and(|i| snap.sources.iter().any(|s| s.source == i.source && s.idle))
        });
        for (_, rect, _, _, t) in silent {
            area = area.child(at(bounds_of(view.place(rect), &t)).flex().items_center().justify_center().overflow_hidden().border_1().border_dashed().border_color(rgb(MUTED)).child(muted_text("Live captions")));
        }
        // Outline and handles of the selected item; cropped sides and their handles are green, as in OBS.
        if let Some((id, rect, locked, native, t)) = selected(cx).and_then(|id| self.placed_items().into_iter().find(|i| i.0 == id)) {
            // Where the picture on screen has it, so the box does not run ahead while dragging.
            let size = (studio.video.canvas_width, studio.video.canvas_height);
            let seen = snap.preview.as_ref().and_then(|p| p.items.iter().find(|i| i.0 == id));
            let (rect, t) = seen.and_then(|(_, then)| Some((item_rect(size, native, then)?, *then))).unwrap_or((rect, t));
            let r = view.place(rect);
            let color = rgb(if locked { MUTED } else { ACCENT });
            let upright = t.rotation == 0.0;
            area = area.child(at(bounds_of(r, &t)).border_1().border_color(color));
            let c = t.crop;
            let [x, y, w, h] = r;
            for (cut, side) in [(c.left, [x - 1.0, y, 3.0, h]), (c.right, [x + w - 2.0, y, 3.0, h]), (c.top, [x, y - 1.0, w, 3.0]), (c.bottom, [x, y + h - 2.0, w, 3.0])] {
                if cut > 0 && upright {
                    area = area.child(at(side).bg(rgb(GREEN)));
                }
            }
            if !locked && upright {
                for g in GRIPS {
                    let (x, y) = grip_point(r, g);
                    // A corner is green when either of its two sides is cropped.
                    let cut = (g.0 < 0 && c.left > 0) || (g.0 > 0 && c.right > 0) || (g.1 < 0 && c.top > 0) || (g.1 > 0 && c.bottom > 0);
                    area = area.child(at([x - HANDLE, y - HANDLE, HANDLE * 2.0, HANDLE * 2.0]).bg(if cut { rgb(GREEN) } else { color }));
                }
            }
        }
        if !studio_mode {
            return div().size_full().flex().flex_col().child(area).into_any_element();
        }
        // As OBS's studio mode: what is edited on the left, what viewers see on the right.
        let mut program = div().flex_1().min_h(px(0.)).w_full().p(px(8.)).bg(rgb(RAISED));
        if let Some((_, picture)) = &self.program_image {
            program = program.child(img(picture.clone()).size_full());
        }
        let send = primary_button("studio-transition", "Transition").help("Send the Preview scene to viewers; the one they were seeing moves to Preview").on_click(cx.listener(|this, _, _, cx| {
            this.edit(cx, |s| s.studio_transition())
        }));
        let send = crate::components::disabled_when(div().child(send), studio.transitioning);
        let halves = div().flex_1().min_h(px(0.)).w_full().flex()
            .child(half("Preview", area))
            .child(div().flex_shrink_0().flex().flex_col().justify_center().px(px(6.)).child(send))
            .child(half("Program", program));
        div().size_full().flex().flex_col().child(halves).into_any_element()
    }
}
