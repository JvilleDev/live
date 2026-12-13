//! Dark theme inspired by OBS's "Yami": neutral dark grays, low-contrast borders, compact
//! controls. The accent is red per the project spec (Yami itself uses blue).

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, rgb};
use live_engine::fonts;
use std::borrow::Cow;

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn apply(cx: &mut App) {
    if let Err(e) = cx.text_system().add_fonts(fonts::files().map(Cow::Borrowed).collect()) {
        tracing::warn!("bundled fonts not loaded: {e}");
    }
    // gpui-component initialises in light mode; force dark before overriding colors.
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.radius = gpui_kit::px(3.);
        t.radius_lg = gpui_kit::px(4.);
        t.shadow = false;
        // Things jump to where they belong. The dock's drop indicator trailed the pointer badly.
        t.motion.spring_move = t.motion.spring_move.with_travel(false);
        t.font_family = fonts::TEXT.into();
        t.mono_font_family = fonts::MONO.into();
        t.mono_font_size = gpui_kit::px(12.);

        let bg = c(0x1c1d20); // panels
        let bg_alt = c(0x232427); // tab bars, headers
        let bg_raised = c(0x2b2c30); // inputs, buttons
        let bg_hover = c(0x34353a);
        let border = c(0x303136);
        let fg = c(0xd9dadd);
        let fg_muted = c(0x8d8f96);
        let accent = c(0xe5484d);
        let accent_hover = c(0xf0585d);
        let accent_active = c(0xc93a3f);

        let k = &mut t.colors;
        k.background = bg;
        k.foreground = fg;
        k.border = border;
        k.window_border = border;
        k.muted = bg_alt;
        k.muted_foreground = fg_muted;
        k.secondary = bg_raised;
        k.secondary_hover = bg_hover;
        k.secondary_active = bg_hover;
        k.secondary_foreground = fg;
        k.accent = bg_hover;
        k.accent_foreground = fg;
        k.primary = accent;
        k.primary_hover = accent_hover;
        k.primary_active = accent_active;
        k.primary_foreground = c(0xffffff);
        k.ring = accent;
        k.caret = accent;
        k.selection = accent.opacity(0.35);
        k.link = accent;
        k.link_hover = accent_hover;
        k.link_active = accent_active;
        k.drag_border = accent;
        k.drop_target = accent.opacity(0.25);
        k.input = border;
        k.popover = bg_alt;
        k.popover_foreground = fg;
        k.overlay = c(0x000000).opacity(0.5);
        k.button = bg_raised;
        k.button_hover = bg_hover;
        k.button_active = bg_hover;
        k.button_foreground = fg;
        k.button_primary = accent;
        k.button_primary_hover = accent_hover;
        k.button_primary_active = accent_active;
        k.button_primary_foreground = c(0xffffff);
        k.tab_bar = bg_alt;
        k.tab_bar_segmented = bg_alt;
        k.tab = bg_alt;
        k.tab_active = bg;
        k.tab_foreground = fg_muted;
        k.tab_active_foreground = fg;
        k.title_bar = bg_alt;
        k.title_bar_border = border;
        k.status_bar = bg_alt;
        k.status_bar_border = border;
        k.list = bg;
        k.list_even = bg;
        k.list_head = bg_alt;
        k.list_hover = bg_hover;
        k.list_active = accent.opacity(0.18);
        k.list_active_border = accent;
        k.table = bg;
        k.table_even = bg;
        k.table_head = bg_alt;
        k.table_hover = bg_hover;
        k.table_active = accent.opacity(0.18);
        k.table_active_border = accent;
        k.table_row_border = border;
        k.sidebar = bg_alt;
        k.sidebar_border = border;
        k.scrollbar = c(0x000000).opacity(0.0);
        k.scrollbar_thumb = c(0x4a4b52);
        k.scrollbar_thumb_hover = c(0x62636b);
        k.progress_bar = accent;
        k.slider_bar = accent;
        k.danger = accent;
        k.danger_hover = accent_hover;
        k.danger_active = accent_active;
    });
}
