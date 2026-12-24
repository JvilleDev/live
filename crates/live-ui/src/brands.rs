//! The streaming platforms' marks. They are drawn in one color, like every other icon, so each gets
//! its platform's color.

use gpui_kit::component::Icon;
use gpui_kit::{AssetSource, SharedString, prelude::*, px, rgb};
use live_engine::Service;
use std::borrow::Cow;

/// The library's icons plus the marks.
pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        let mark: &'static [u8] = match path {
            "brands/discord.svg" => include_bytes!("../../../assets/brands/discord.svg"),
            "brands/restream.svg" => include_bytes!("../../../assets/brands/restream.svg"),
            "brands/twitch.svg" => include_bytes!("../../../assets/brands/twitch.svg"),
            "brands/youtube.svg" => include_bytes!("../../../assets/brands/youtube.svg"),
            "brands/kick.svg" => include_bytes!("../../../assets/brands/kick.svg"),
            "brands/tiktok.svg" => include_bytes!("../../../assets/brands/tiktok.svg"),
            "brands/facebook.svg" => include_bytes!("../../../assets/brands/facebook.svg"),
            _ => return gpui_kit::assets::AllAssets.load(path),
        };
        Ok(Some(Cow::Borrowed(mark)))
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

fn mark(path: &'static str, color: u32) -> Icon {
    Icon::default().path(path).size(px(16.)).text_color(rgb(color))
}

pub(crate) fn discord() -> Icon {
    mark("brands/discord.svg", 0x8995ff)
}

pub(crate) fn twitch() -> Icon {
    mark("brands/twitch.svg", 0x9146ff)
}

pub(crate) fn logo(service: Service) -> Icon {
    match service {
        Service::Kick => mark("brands/kick.svg", 0x53fc18),
        Service::Youtube => mark("brands/youtube.svg", 0xff0033),
        Service::Tiktok => mark("brands/tiktok.svg", 0xffffff),
        Service::Facebook => mark("brands/facebook.svg", 0x1877f2),
        Service::Restream => mark("brands/restream.svg", 0xff803e),
        Service::Custom => mark("icons/server.svg", 0x9a9ca3),
    }
}
