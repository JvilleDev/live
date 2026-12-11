//! What can be changed from this computer: the phone's own camera controls, and picture
//! adjustments applied here.

use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The camera controls a phone may offer, by their name in the browser.
pub const CONTROLS: [&str; 11] =
    ["zoom", "exposureCompensation", "exposureTime", "iso", "focusDistance", "colorTemperature", "brightness", "contrast", "saturation", "sharpness", "torch"];

/// One control the connected phone offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub name: String,
    pub min: f64,
    pub max: f64,
    /// 0 when the phone does not say.
    pub step: f64,
    /// Where the camera had it when it reported.
    pub value: f64,
}

/// Picture adjustments made on this computer, each -100..=100; 0 changes nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub brightness: i16,
    pub contrast: i16,
    pub saturation: i16,
}

/// Everything chosen for a camera.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tune {
    /// The selfie camera instead of the back one.
    pub front: bool,
    /// Controls set by hand; the others stay automatic.
    pub settings: BTreeMap<String, f64>,
    pub look: Look,
}

impl Tune {
    /// What the page needs to know.
    pub(crate) fn message(&self) -> String {
        json!({ "front": self.front, "set": self.settings }).to_string()
    }
}

/// The page's list of controls. Anything unknown or senseless is left out.
pub(crate) fn controls(message: &[u8]) -> Option<Vec<Control>> {
    let value: Value = serde_json::from_slice(message).ok()?;
    let list = value["controls"].as_array()?;
    Some(
        list.iter()
            .filter_map(|c| {
                let name = c["name"].as_str().filter(|n| CONTROLS.contains(n))?.to_string();
                let (min, max) = (c["min"].as_f64()?, c["max"].as_f64()?);
                let step = c["step"].as_f64().unwrap_or(0.0).max(0.0);
                let value = c["value"].as_f64().unwrap_or(min);
                (max > min).then_some(Control { name, min, max, step, value })
            })
            .take(CONTROLS.len())
            .collect(),
    )
}

/// Adjust BGRA pixels in place.
pub(crate) fn apply(look: Look, bgra: &mut [u8]) {
    if look == Look::default() {
        return;
    }
    let percent = |v: i16| i32::from(v.clamp(-100, 100));
    let contrast = 100 + percent(look.contrast);
    let offset = percent(look.brightness) * 128 / 100;
    let table: [u8; 256] = std::array::from_fn(|v| ((v as i32 - 128) * contrast / 100 + 128 + offset).clamp(0, 255) as u8);
    // In 256ths.
    let saturation = (100 + percent(look.saturation)) * 256 / 100;
    for pixel in bgra.chunks_exact_mut(4) {
        if saturation != 256 {
            let gray = (i32::from(pixel[0]) * 19 + i32::from(pixel[1]) * 183 + i32::from(pixel[2]) * 54) >> 8;
            for channel in &mut pixel[..3] {
                *channel = (gray + (((i32::from(*channel) - gray) * saturation) >> 8)).clamp(0, 255) as u8;
            }
        }
        for channel in &mut pixel[..3] {
            *channel = table[usize::from(*channel)];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_usable_controls() {
        let got = controls(br#"{"controls":[{"name":"zoom","min":1,"max":8,"value":2},{"name":"other","min":0,"max":1},{"name":"iso","min":5,"max":5}]}"#).unwrap();
        assert_eq!(got, [Control { name: "zoom".into(), min: 1.0, max: 8.0, step: 0.0, value: 2.0 }]);
    }

    #[test]
    fn adjusts_pixels() {
        let mut gray = [0, 0, 255, 255];
        apply(Look { saturation: -100, ..Look::default() }, &mut gray);
        assert!(gray[0] == gray[1] && gray[1] == gray[2] && gray[3] == 255);
        let mut bright = [10, 10, 10, 255];
        apply(Look { brightness: 50, ..Look::default() }, &mut bright);
        assert_eq!(bright, [74, 74, 74, 255]);
    }
}
