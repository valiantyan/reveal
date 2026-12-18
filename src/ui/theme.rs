use crate::config::ThemeMode;
use gpui::{Hsla, WindowAppearance, rgb, rgba};

#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub window_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub toolbar_bg: Hsla,
    pub tabbar_bg: Hsla,
    pub tab_active_bg: Hsla,
    pub tab_hover_bg: Hsla,
    pub surface_bg: Hsla,
    pub row_alt_bg: Hsla,
    pub row_hover_bg: Hsla,
    pub selection_bg: Hsla,
    pub selection_text: Hsla,
    pub border: Hsla,
    pub text_primary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_fg: Hsla,
    pub danger: Hsla,
    pub backdrop: Hsla,
}

impl ThemeColors {
    pub fn resolve(mode: ThemeMode, appearance: WindowAppearance) -> Self {
        let dark = match mode {
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
            ThemeMode::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn dark() -> Self {
        Self {
            window_bg: rgb(0x18191c).into(),
            sidebar_bg: rgb(0x1e2024).into(),
            toolbar_bg: rgb(0x202226).into(),
            tabbar_bg: rgb(0x151619).into(),
            tab_active_bg: rgb(0x282b30).into(),
            tab_hover_bg: rgb(0x23252a).into(),
            surface_bg: rgb(0x222429).into(),
            row_alt_bg: rgb(0x1b1d21).into(),
            row_hover_bg: rgb(0x272a30).into(),
            selection_bg: rgb(0x2456b8).into(),
            selection_text: rgb(0xffffff).into(),
            border: rgb(0x31343b).into(),
            text_primary: rgb(0xe8eaed).into(),
            text_muted: rgb(0x9aa0aa).into(),
            accent: rgb(0x3b82f6).into(),
            accent_fg: rgb(0xffffff).into(),
            danger: rgb(0xef4444).into(),
            backdrop: rgba(0x00000088).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            window_bg: rgb(0xffffff).into(),
            sidebar_bg: rgb(0xf4f5f7).into(),
            toolbar_bg: rgb(0xf8f9fb).into(),
            tabbar_bg: rgb(0xe8eaef).into(),
            tab_active_bg: rgb(0xffffff).into(),
            tab_hover_bg: rgb(0xdfe2e8).into(),
            surface_bg: rgb(0xffffff).into(),
            row_alt_bg: rgb(0xfafbfc).into(),
            row_hover_bg: rgb(0xedf0f5).into(),
            selection_bg: rgb(0x2563eb).into(),
            selection_text: rgb(0xffffff).into(),
            border: rgb(0xdce0e6).into(),
            text_primary: rgb(0x181a1f).into(),
            text_muted: rgb(0x636b78).into(),
            accent: rgb(0x2563eb).into(),
            accent_fg: rgb(0xffffff).into(),
            danger: rgb(0xdc2626).into(),
            backdrop: rgba(0x00000055).into(),
        }
    }
}
