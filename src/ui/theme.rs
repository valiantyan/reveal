use crate::config::ThemeMode;
use gpui::{
    Background, BoxShadow, Hsla, WindowAppearance, linear_color_stop, linear_gradient, point, px,
    rgb, rgba,
};

/// Apple Liquid Glass（液态玻璃）双模视觉系统：
/// 配合 macOS `WindowBackgroundAppearance::Blurred` 底层真实模糊，
/// 通过半透明玻璃层、顶部镜面渐变、冰晶高光描边与柔和景深投影营造通透悬浮层次。
#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub is_dark: bool,
    /// 窗口底层通透玻璃色调（叠在 macOS NSVisualEffectView 模糊层之上）
    pub window_bg: Hsla,
    /// 悬浮侧边栏磨砂玻璃底色
    pub sidebar_bg: Hsla,
    /// 主内容玻璃面板底色（略更沉稳以保证文件列表极致可读性）
    pub content_bg: Hsla,
    /// 顶部标签栏区域轻透玻璃底
    pub tabbar_bg: Hsla,
    /// 激活态液态玻璃胶囊（顶部亮、底部柔的渐变起止色）
    pub glass_pill_top: Hsla,
    pub glass_pill_bottom: Hsla,
    /// 工具栏输入/控件胶囊半透明玻璃底
    pub control_bg: Hsla,
    pub control_hover_bg: Hsla,
    /// 浮层弹窗与右键菜单深景深磨砂玻璃底
    pub surface_bg: Hsla,
    /// 列表偶数行微妙玻璃纹理
    pub row_alt_bg: Hsla,
    pub row_hover_bg: Hsla,
    /// Apple 蓝液态高亮选中（胶囊渐变起止色）
    pub selection_top: Hsla,
    pub selection_bottom: Hsla,
    pub selection_bg: Hsla,
    pub selection_text: Hsla,
    /// 玻璃分隔线与高光外描边
    pub border: Hsla,
    pub glass_border: Hsla,
    pub glass_border_strong: Hsla,
    /// 文件类型玻璃卡片底色与描边
    pub file_card_bg: Hsla,
    pub file_card_border: Hsla,
    /// 文本层级与对应 SF Symbol RGB 染色值
    pub text_primary: Hsla,
    pub text_muted: Hsla,
    pub icon_primary_rgb: u32,
    pub icon_muted_rgb: u32,
    pub accent_rgb: u32,
    pub accent: Hsla,
    pub accent_fg: Hsla,
    pub danger_rgb: u32,
    pub danger: Hsla,
    pub backdrop: Hsla,
    pub shadow_color: Hsla,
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
        if dark { Self::dark() } else { Self::light() }
    }

    /// 液态玻璃激活态胶囊渐变（带镜面顶部高光感）
    pub fn glass_pill_gradient(&self) -> Background {
        linear_gradient(
            180.0,
            linear_color_stop(self.glass_pill_top, 0.0),
            linear_color_stop(self.glass_pill_bottom, 1.0),
        )
    }

    /// 选中行/主按钮 Apple 蓝液态渐变
    pub fn selection_gradient(&self) -> Background {
        linear_gradient(
            180.0,
            linear_color_stop(self.selection_top, 0.0),
            linear_color_stop(self.selection_bottom, 1.0),
        )
    }

    /// 悬浮玻璃面板柔和外投影 + 顶部微弱内高光
    pub fn panel_shadows(&self) -> Vec<BoxShadow> {
        let inset_spec = if self.is_dark {
            rgba(0xffffff1a).into()
        } else {
            rgba(0xffffffcc).into()
        };
        vec![
            BoxShadow {
                color: self.shadow_color,
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(-6.0),
                inset: false,
            },
            BoxShadow {
                color: inset_spec,
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
        ]
    }

    /// 液态胶囊控件（激活 Tab、悬浮按钮、弹窗）光泽阴影
    pub fn pill_shadows(&self) -> Vec<BoxShadow> {
        let inset_spec = if self.is_dark {
            rgba(0xffffff26).into()
        } else {
            rgba(0xffffffe8).into()
        };
        vec![
            BoxShadow {
                color: self.shadow_color,
                offset: point(px(0.0), px(3.0)),
                blur_radius: px(10.0),
                spread_radius: px(-2.0),
                inset: false,
            },
            BoxShadow {
                color: inset_spec,
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            },
        ]
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            window_bg: rgba(0x10131bc2).into(),
            sidebar_bg: rgba(0x1c212ec0).into(),
            content_bg: rgba(0x131620d4).into(),
            tabbar_bg: rgba(0x12151e7a).into(),
            glass_pill_top: rgba(0xffffff2c).into(),
            glass_pill_bottom: rgba(0xffffff14).into(),
            control_bg: rgba(0xffffff12).into(),
            control_hover_bg: rgba(0xffffff20).into(),
            surface_bg: rgba(0x1b202ceb).into(),
            row_alt_bg: rgba(0xffffff07).into(),
            row_hover_bg: rgba(0xffffff14).into(),
            selection_top: rgba(0x3b8bffeb).into(),
            selection_bottom: rgba(0x1d68e0eb).into(),
            selection_bg: rgba(0x2574f5e0).into(),
            selection_text: rgb(0xffffff).into(),
            border: rgba(0xffffff18).into(),
            glass_border: rgba(0xffffff24).into(),
            glass_border_strong: rgba(0xffffff3c).into(),
            file_card_bg: rgba(0x242a38e6).into(),
            file_card_border: rgba(0xffffff2c).into(),
            text_primary: rgb(0xf3f5fa).into(),
            text_muted: rgba(0xd0d7e6a8).into(),
            icon_primary_rgb: 0xf3f5fa,
            icon_muted_rgb: 0x9ca6ba,
            accent_rgb: 0x4da3ff,
            accent: rgb(0x4da3ff).into(),
            accent_fg: rgb(0xffffff).into(),
            danger_rgb: 0xff5c5c,
            danger: rgb(0xff5c5c).into(),
            backdrop: rgba(0x06080f88).into(),
            shadow_color: rgba(0x00000055).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
            window_bg: rgba(0xeef2f9c8).into(),
            sidebar_bg: rgba(0xffffffad).into(),
            content_bg: rgba(0xffffffd8).into(),
            tabbar_bg: rgba(0xf4f7fc80).into(),
            glass_pill_top: rgba(0xffffffeb).into(),
            glass_pill_bottom: rgba(0xf0f4fca8).into(),
            control_bg: rgba(0xffffff96).into(),
            control_hover_bg: rgba(0xffffffcc).into(),
            surface_bg: rgba(0xf9fbfff0).into(),
            row_alt_bg: rgba(0x0f172a07).into(),
            row_hover_bg: rgba(0x0f172a10).into(),
            selection_top: rgba(0x2c82ffeb).into(),
            selection_bottom: rgba(0x1664e0eb).into(),
            selection_bg: rgba(0x2272f5e6).into(),
            selection_text: rgb(0xffffff).into(),
            border: rgba(0x0f172a18).into(),
            glass_border: rgba(0xffffffc4).into(),
            glass_border_strong: rgba(0x0f172a22).into(),
            file_card_bg: rgba(0xffffffeb).into(),
            file_card_border: rgba(0x0f172a1c).into(),
            text_primary: rgb(0x141824).into(),
            text_muted: rgba(0x3a4354b8).into(),
            icon_primary_rgb: 0x1d2433,
            icon_muted_rgb: 0x5c667a,
            accent_rgb: 0x0a7aff,
            accent: rgb(0x0a7aff).into(),
            accent_fg: rgb(0xffffff).into(),
            danger_rgb: 0xe53935,
            danger: rgb(0xe53935).into(),
            backdrop: rgba(0x0f172a44).into(),
            shadow_color: rgba(0x0f172a1f).into(),
        }
    }
}
