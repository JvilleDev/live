//! The virtual camera while it is on: the program drawn 30 times a second into the camera's shared
//! memory, and the virtual audio cable its sound goes to.

use crate::{snapshot::VirtualCamera, stage::Picture};
use live_audio::AudioDevice;
use live_capture::D3dContext;
use live_renderer::{Compositor, PreviewReader, fit_rect};
use std::time::{Duration, Instant};

/// VB-CABLE: what is played on the first is heard on the second.
const CABLE_OUT: &str = "CABLE Input";
const CABLE_MIC: &str = "CABLE Output";

pub(crate) struct Camera {
    sink: live_vcam::Sink,
    reader: Option<PreviewReader>,
    due: Instant,
    /// The end of the cable Live plays on, or why there is no microphone.
    pub microphone: Result<AudioDevice, String>,
}

/// The canvas as large as it fits in the camera's picture, in even numbers.
fn size(canvas: (u32, u32)) -> (u32, u32) {
    let fit = fit_rect(canvas.0, canvas.1, live_vcam::WIDTH, live_vcam::HEIGHT);
    ((fit.w.round() as u32).max(2) & !1, (fit.h.round() as u32).max(2) & !1)
}

impl Camera {
    pub fn start() -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| format!("could not locate Live: {e}"))?;
        live_vcam::register(&exe.with_file_name(live_vcam::DLL))?;
        let microphone = live_audio::devices(false)
            .into_iter()
            .find(|d| d.name.contains(CABLE_OUT))
            .ok_or_else(|| "install VB-CABLE to have a virtual microphone".to_string());
        Ok(Self { sink: live_vcam::Sink::open()?, reader: None, due: Instant::now(), microphone })
    }

    /// Call on every turn of the render loop; it draws when the camera's next picture is due.
    pub fn show(&mut self, d3d: &D3dContext, comp: &mut Compositor, picture: &Picture, canvas: (u32, u32)) {
        let now = Instant::now();
        // A turn that comes a hair early still counts, or every other picture would slip one.
        if now + Duration::from_millis(2) < self.due {
            return;
        }
        self.due = (self.due + Duration::from_secs(1) / live_vcam::FPS).max(now);
        let wanted = size(canvas);
        if self.reader.as_ref().map(|r| (r.width, r.height)) != Some(wanted) {
            self.reader = PreviewReader::new(&d3d.device, &d3d.context, wanted.0, wanted.1).ok();
            comp.clear_caches();
        }
        let Some(reader) = &mut self.reader else { return };
        if comp.render(&reader.target, [0.0, 0.0, 0.0, 1.0], &picture.layers(canvas, wanted)).is_ok() {
            if let Some(bgra) = reader.read_previous(false) {
                self.sink.publish(&bgra, wanted.0, wanted.1);
            }
        }
    }

    pub fn status(&self, playback_error: Option<String>) -> VirtualCamera {
        let microphone = match (&self.microphone, playback_error) {
            (Err(why), _) => Err(why.clone()),
            (_, Some(why)) => Err(why),
            _ => Ok(CABLE_MIC.to_string()),
        };
        VirtualCamera { microphone }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_canvas_keeps_its_shape() {
        assert_eq!(size((1920, 1080)), (1280, 720));
        assert_eq!(size((1080, 1920)), (404, 720));
        assert_eq!(size((2560, 1080)), (1280, 540));
    }
}
