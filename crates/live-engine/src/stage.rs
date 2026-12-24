//! What is on screen: the active scene (with nested scenes flattened) and the transition between
//! scenes (see the `transitions` and `stinger` modules).

use crate::{
    layout::{Placed, nest, place},
    audio::AudioShared,
    sources::Sources,
    stinger::{Player, Step},
    studio::Transition,
    transitions::{self, Effect},
};
use live_capture::D3dContext;
use live_renderer::{Compositor, Layer, Look, Rect, RenderError, Round, Wipe};
use live_scene::{FilterKind, SceneCollection, SceneId, Source, SourceId, SourceKind, Transform};
use std::time::{Duration, Instant};
use windows::{
    Win32::Graphics::{Direct3D11::*, Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC}},
    core::Interface,
};

const MAX_NESTING: u32 = 8;
/// The longest the old scene stays while the new one loads, e.g. a minimized window that sends
/// no picture.
const LOAD_LIMIT: Duration = Duration::from_millis(400);
/// The same for the preview of studio mode, where a slow change is worse than a source that shows
/// up late. A minimized window never sends a picture, for one.
const EDIT_LIMIT: Duration = Duration::from_millis(250);

struct Draw {
    tex: ID3D11Texture2D,
    placed: Placed,
    opaque: bool,
    wipe: Option<Wipe>,
    look: Look,
}

/// What a source's picture filters add up to, on top of what its container already does.
fn look_of(source: &Source, mut look: Look, opacity: &mut f32) -> Look {
    for filter in source.filters.iter().filter(|f| f.enabled) {
        match filter.kind {
            FilterKind::ColorCorrection { brightness, contrast, saturation, opacity: own } => {
                look.brightness += brightness;
                look.contrast *= contrast;
                look.saturation *= saturation;
                *opacity *= own;
            }
            FilterKind::ChromaKey { color, similarity, smoothness } => look.key = Some((color, similarity, smoothness)),
            _ => {}
        }
    }
    look
}

/// One composed moment, ready to be drawn at any resolution.
pub struct Picture {
    draws: Vec<Draw>,
    /// The scene shown over everything; it does not take part in transitions.
    top: Vec<Draw>,
}

impl Picture {
    pub fn layers(&self, canvas: (u32, u32), target: (u32, u32)) -> Vec<Layer<'_>> {
        let (sx, sy) = (target.0 as f32 / canvas.0 as f32, target.1 as f32 / canvas.1 as f32);
        let layer = |d: &'_ Draw| {
            let r = d.placed.rect;
            let round = d.placed.round.map(|r| Round { radius: r.radius * sx.min(sy), ..r });
            (Rect { x: r.x * sx, y: r.y * sy, w: r.w * sx, h: r.h * sy }, d.placed.opacity, d.placed.uv, d.opaque, d.placed.rotation, d.placed.origin, round)
        };
        fn build<'a>(d: &'a Draw, (dest, opacity, uv, opaque, rotation, origin, round): (Rect, f32, [f32; 4], bool, f32, [f32; 2], [Round; 2])) -> Layer<'a> {
            Layer { texture: &d.tex, dest, opacity, uv, opaque, wipe: d.wipe, look: d.look, rotation, origin, round }
        }
        let mut out: Vec<Layer> = self.draws.iter().map(|d| build(d, layer(d))).collect();
        out.extend(self.top.iter().map(|d| build(d, layer(d))));
        out
    }

    pub fn textures(&self) -> Vec<usize> {
        self.draws.iter().chain(&self.top).map(|d| d.tex.as_raw() as usize).collect()
    }
}

/// A transition drawn by the compositor (a stinger plays through `Player` instead).
struct Running {
    from: SceneId,
    start: Instant,
    duration: Duration,
    /// `None` is the built-in fade.
    effect: Option<Effect>,
}

pub struct Stage {
    shown: SceneId,
    /// The scene to change to once its sources have a picture, and since when it is awaited.
    loading: Option<(SceneId, Instant)>,
    running: Option<Running>,
    /// The two scenes of a running transition, each composed on its own.
    mix: [Option<(ID3D11Texture2D, (u32, u32))>; 2],
    /// A single pixel of the color a transition goes through.
    color: Option<(ID3D11Texture2D, [u8; 3])>,
    stinger: Player,
    /// The outgoing scene, still shown until the stinger reaches its transition point.
    held: Option<SceneId>,
    stinger_tex: Option<(ID3D11Texture2D, (u32, u32))>,
    /// The scenes as they were before the last send of studio mode, while they are still on screen.
    before: Option<SceneCollection>,
    /// A send that has not started its transition yet.
    sent: bool,
}

fn wanted_of(c: &SceneCollection, scene: SceneId, depth: u32, out: &mut Vec<(SourceId, SourceKind)>) {
    let Some(scene) = c.scenes.iter().find(|s| s.id == scene) else { return };
    for item in scene.items.iter().filter(|i| i.visible) {
        let Some(source) = c.sources.get(&item.source) else { continue };
        match &source.kind {
            SourceKind::NestedScene { scene } if depth < MAX_NESTING => wanted_of(c, *scene, depth + 1, out),
            SourceKind::NestedScene { .. } => {}
            SourceKind::LiveCaptions { avatar: Some(avatar), .. }
                if !scene.items.iter().any(|item| item.visible && item.source == *avatar) => {}
            kind => {
                if !out.iter().any(|(id, _)| *id == source.id) {
                    out.push((source.id, kind.clone()));
                }
            }
        }
    }
}

fn draws_of(c: &SceneCollection, scene: SceneId, sources: &Sources, canvas: (u32, u32), depth: u32) -> Vec<Draw> {
    let Some(scene) = c.scenes.iter().find(|s| s.id == scene) else { return vec![] };
    let mut out = Vec::new();
    for item in scene.items.iter().filter(|i| i.visible) {
        let t: &Transform = &item.transform;
        let source = c.sources.get(&item.source);
        // How many draws there were, to filter the ones this item adds.
        let before = out.len();
        match source.map(|s| &s.kind) {
            Some(SourceKind::NestedScene { scene }) if depth < MAX_NESTING => {
                let Some(outer) = place(canvas, canvas, t) else { continue };
                for d in draws_of(c, *scene, sources, canvas, depth + 1) {
                    if let Some(placed) = nest(d.placed, outer, canvas) {
                        out.push(Draw { placed, ..d });
                    }
                }
            }
            Some(kind) => {
                let Some(image) = sources.image(item.source) else { continue };
                if let Some(mut placed) = visual_placement((image.w, image.h), t, item.source, sources, canvas) {
                    if let SourceKind::LiveCaptions { avatar: Some(avatar), .. } = kind {
                        let target = scene.items.iter().rev().find(|item| item.visible && item.source == *avatar);
                        let Some(anchor) = target.and_then(|item| {
                            let avatar = sources.image(item.source)?;
                            visual_placement((avatar.w, avatar.h), &item.transform, item.source, sources, canvas)
                        }) else { continue };
                        let max_x = (canvas.0 as f32 - placed.rect.w).max(0.);
                        let max_y = (canvas.1 as f32 - placed.rect.h).max(0.);
                        placed.rect.x = (anchor.rect.x + (anchor.rect.w - placed.rect.w) * 0.5 + t.x).clamp(0., max_x);
                        placed.rect.y = (anchor.rect.y - placed.rect.h - 8. + t.y).clamp(0., max_y);
                    }
                    if let Some((opacity, scale)) = sources.caption_motion(item.source) {
                        let rect = &mut placed.rect;
                        rect.x += rect.w * (1. - scale) * 0.5;
                        rect.y += rect.h * (1. - scale);
                        rect.w *= scale;
                        rect.h *= scale;
                        placed.opacity *= opacity;
                    }
                    out.push(Draw { tex: image.tex, placed, opaque: image.opaque, wipe: None, look: Look::default() });
                }
            }
            None => {}
        }
        if let Some(source) = source {
            for draw in &mut out[before..] {
                draw.look = look_of(source, draw.look, &mut draw.placed.opacity);
            }
        }
    }
    out
}

/// A scene as it is, without transitions: the editable picture of studio mode.
pub fn still(c: &SceneCollection, scene: SceneId, top: Option<SceneId>, sources: &Sources, canvas: (u32, u32)) -> Picture {
    let top = top.filter(|t| *t != scene).map(|t| draws_of(c, t, sources, canvas, 0)).unwrap_or_default();
    Picture { draws: draws_of(c, scene, sources, canvas, 0), top }
}

/// Add the sources `still` draws to those that must be running.
pub fn wanted_still(c: &SceneCollection, scene: SceneId, top: Option<SceneId>, out: &mut Vec<(SourceId, SourceKind)>) {
    wanted_of(c, scene, 0, out);
    if let Some(top) = top {
        wanted_of(c, top, 0, out);
    }
}

/// Holds back the picture of the scene edited in studio mode while its sources load, as `Stage`
/// does before changing what is on air, but briefly. Whoever watches keeps the last picture
/// meanwhile.
#[derive(Default)]
pub struct Hold {
    scene: Option<SceneId>,
    /// Since when something in that scene has no picture.
    since: Option<Instant>,
}

impl Hold {
    /// Whether to draw `scene` now; `loading` says that a source of it has no picture yet.
    pub fn ready(&mut self, scene: SceneId, loading: bool, now: Instant) -> bool {
        if self.scene != Some(scene) {
            (self.scene, self.since) = (Some(scene), None);
        }
        if !loading {
            self.since = None;
            return true;
        }
        // One that never sends a picture does not hold the rest back for ever.
        now.duration_since(*self.since.get_or_insert(now)) >= EDIT_LIMIT
    }
}

fn visual_placement(native: (u32, u32), t: &Transform, source: SourceId, sources: &Sources, canvas: (u32, u32)) -> Option<Placed> {
    let mut placed = place(native, canvas, t)?;
    if let Some(motion) = sources.motion(source) {
        let r = placed.rect;
        let [x, y, w, h] = motion.apply([r.x, r.y, r.w, r.h]);
        placed.rect = Rect { x, y, w, h };
    }
    Some(placed)
}

impl Stage {
    pub fn new(scene: SceneId) -> Self {
        Self { shown: scene, loading: None, running: None, mix: [None, None], color: None, stinger: Player::default(), held: None, stinger_tex: None, before: None, sent: false }
    }

    /// Studio mode sent new scenes: keep showing `before` until the new pictures are ready, then
    /// change with the transition, even if the scene is the same one.
    pub fn send(&mut self, before: SceneCollection) {
        // While an earlier one is still waiting, what is on screen is older than `before`.
        if !(self.sent || self.held.is_some()) {
            self.before = Some(before);
        }
        self.sent = true;
    }

    /// Whether a change to `active` is still under way: loading, mixing or playing its stinger.
    pub fn busy(&self, active: SceneId) -> bool {
        self.shown != active || self.sent || self.loading.is_some() || self.running.is_some() || self.held.is_some() || self.stinger.playing()
    }

    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Start a transition if the active scene changed. Returns true if the set of sources changed.
    pub fn follow(&mut self, c: &SceneCollection, sources: &Sources, active: SceneId, t: Transition, effect: Option<&Effect>, audio: &AudioShared) -> bool {
        let mut changed = false;
        let stinger = match effect {
            Some(Effect::Stinger { path, point_ms }) => Some((path.as_str(), *point_ms)),
            _ => None,
        };
        self.stinger.prepare(stinger.map(|s| s.0));
        // Load the destination before starting any transition. A stinger can reveal it
        // on the first frame, so its playback time is not enough to prepare the sources.
        let mut change = active != self.shown || self.sent;
        if !change {
            changed |= self.loading.take().is_some();
        } else {
            let since = match self.loading {
                Some((scene, since)) if scene == active => since,
                _ => {
                    let since = Instant::now();
                    self.loading = Some((active, since));
                    changed = true;
                    since
                }
            };
            let mut needed = Vec::new();
            wanted_of(c, active, 0, &mut needed);
            change = since.elapsed() >= LOAD_LIMIT || needed.iter().all(|(id, _)| sources.ready(*id));
        }
        if change {
            self.loading = None;
            self.sent = false;
            if let Some((path, point_ms)) = stinger {
                // A change during a stinger lets it finish with the newest scene.
                if !self.stinger.playing() {
                    self.stinger.start(path, point_ms);
                    self.held = Some(self.shown);
                }
                self.running = None;
            } else {
                self.running = (effect.is_some() || t.fade).then(|| Running {
                    from: self.shown,
                    start: Instant::now(),
                    duration: Duration::from_millis(t.duration_ms as u64),
                    effect: effect.cloned(),
                });
                self.held = None;
            }
            self.shown = active;
            changed = true;
        }
        if self.stinger.playing() && self.stinger.step(audio) != Step::Before && self.held.take().is_some() {
            changed = true;
        }
        if self.running.as_ref().is_some_and(|r| r.start.elapsed() >= r.duration) {
            self.running = None;
            changed = true;
        }
        if !self.sent && self.running.is_none() && self.held.is_none() {
            self.before = None;
        }
        changed
    }

    pub fn wanted(&self, c: &SceneCollection, top: Option<SceneId>) -> Vec<(SourceId, SourceKind)> {
        let mut out = Vec::new();
        let old = self.before.as_ref().unwrap_or(c);
        wanted_of(if self.sent { old } else { c }, self.shown, 0, &mut out);
        if let Some((next, _)) = self.loading {
            wanted_of(c, next, 0, &mut out);
        }
        if let Some(top) = top {
            wanted_of(c, top, 0, &mut out);
        }
        if let Some(from) = self.running.as_ref().map(|r| r.from).or(self.held) {
            wanted_of(old, from, 0, &mut out);
        }
        out
    }

    fn mix_target(&mut self, slot: usize, d3d: &D3dContext, size: (u32, u32)) -> Result<ID3D11Texture2D, RenderError> {
        if let Some((tex, s)) = &self.mix[slot] {
            if *s == size {
                return Ok(tex.clone());
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let mut tex = None;
        // SAFETY: valid descriptor and out pointer.
        unsafe { d3d.device.CreateTexture2D(&desc, None, Some(&mut tex))? };
        let tex = tex.ok_or_else(|| RenderError::Windows("transition texture".into()))?;
        self.mix[slot] = Some((tex.clone(), size));
        Ok(tex)
    }

    fn color_pixel(&mut self, d3d: &D3dContext, color: [u8; 3]) -> Result<ID3D11Texture2D, RenderError> {
        if let Some((tex, c)) = &self.color {
            if *c == color {
                return Ok(tex.clone());
            }
        }
        let bgra = [color[2], color[1], color[0], 255];
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: bgra.as_ptr() as *const _, SysMemPitch: 4, SysMemSlicePitch: 0 };
        let mut tex = None;
        // SAFETY: the data holds the one BGRA pixel the descriptor asks for.
        unsafe { d3d.device.CreateTexture2D(&desc, Some(&data), Some(&mut tex))? };
        let tex = tex.ok_or_else(|| RenderError::Windows("color texture".into()))?;
        self.color = Some((tex.clone(), color));
        Ok(tex)
    }

    /// The stinger's current frame, covering the whole canvas.
    fn stinger_draw(&mut self, d3d: &D3dContext, canvas: (u32, u32)) -> Result<Option<Draw>, RenderError> {
        let Some((w, h, pixels)) = self.stinger.frame() else { return Ok(None) };
        if self.stinger_tex.as_ref().is_none_or(|(_, size)| *size != (w, h)) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            // SAFETY: valid descriptor and out pointer.
            unsafe { d3d.device.CreateTexture2D(&desc, None, Some(&mut tex))? };
            self.stinger_tex = tex.map(|t| (t, (w, h)));
        }
        let Some((tex, _)) = &self.stinger_tex else { return Ok(None) };
        if let Some(px) = pixels {
            // SAFETY: the frame holds exactly w * h BGRA pixels, the size of the texture.
            unsafe { d3d.context.UpdateSubresource(tex, 0, None, px.as_ptr() as *const _, w * 4, 0) };
        }
        let rect = Rect { x: 0.0, y: 0.0, w: canvas.0 as f32, h: canvas.1 as f32 };
        Ok(Some(Draw { tex: tex.clone(), placed: Placed { rect, uv: [0.0, 0.0, 1.0, 1.0], opacity: 1.0, rotation: 0.0, origin: [0.0; 2], round: Default::default() }, opaque: false, wipe: None, look: Look::default() }))
    }

    pub fn picture(&mut self, d3d: &D3dContext, comp: &mut Compositor, c: &SceneCollection, sources: &Sources, canvas: (u32, u32), top: Option<SceneId>) -> Result<Picture, RenderError> {
        let shown = self.held.unwrap_or(self.shown);
        let now = match &self.before {
            Some(before) if self.sent || self.held.is_some() => before,
            _ => c,
        };
        let current = draws_of(now, shown, sources, canvas, 0);
        // Not drawn twice while the overlay scene itself is the active one.
        let mut top = top.filter(|t| *t != shown).map(|t| draws_of(c, t, sources, canvas, 0)).unwrap_or_default();
        top.extend(self.stinger_draw(d3d, canvas)?);
        let Some(running) = &self.running else { return Ok(Picture { draws: current, top }) };
        let t = (running.start.elapsed().as_secs_f32() / running.duration.as_secs_f32()).clamp(0.0, 1.0);
        let parts = transitions::parts(running.effect.as_ref(), t);
        let outgoing = draws_of(self.before.as_ref().unwrap_or(c), running.from, sources, canvas, 0);
        let mut scenes = Vec::with_capacity(2);
        for (slot, draws) in [outgoing, current].into_iter().enumerate() {
            let target = self.mix_target(slot, d3d, canvas)?;
            comp.render(&target, [0.0, 0.0, 0.0, 1.0], &Picture { draws, top: Vec::new() }.layers(canvas, canvas))?;
            scenes.push(target);
        }
        let (w, h) = (canvas.0 as f32, canvas.1 as f32);
        let mut draws = Vec::with_capacity(parts.len());
        for part in parts {
            let tex = match part.picture {
                transitions::Picture::Outgoing => scenes[0].clone(),
                transitions::Picture::Incoming => scenes[1].clone(),
                transitions::Picture::Color(color) => self.color_pixel(d3d, color)?,
            };
            let rect = Rect { x: part.offset.0 * w, y: part.offset.1 * h, w, h };
            let wipe = part.wipe.map(|(shape, softness, invert)| Wipe { shape, progress: t, softness, invert });
            draws.push(Draw { tex, placed: Placed { rect, uv: [0.0, 0.0, 1.0, 1.0], opacity: part.opacity, rotation: 0.0, origin: [0.0; 2], round: Default::default() }, opaque: true, wipe, look: Look::default() });
        }
        Ok(Picture { draws, top })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_scene_waits_for_its_sources() {
        let (a, b) = (SceneId::new_v4(), SceneId::new_v4());
        let start = Instant::now();
        let soon = start + EDIT_LIMIT / 2;
        let mut hold = Hold::default();
        assert!(hold.ready(a, false, start));
        assert!(!hold.ready(b, true, start));
        assert!(!hold.ready(b, true, soon));
        assert!(hold.ready(b, false, soon), "loaded");
        // A source started again, e.g. a video sent to air, holds it again.
        assert!(!hold.ready(b, true, soon));
        assert!(hold.ready(b, true, soon + EDIT_LIMIT), "it is not waited for without end");
        assert!(!hold.ready(a, true, soon + EDIT_LIMIT), "another scene starts its own wait");
    }
}
