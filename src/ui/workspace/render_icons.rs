use super::WorkspaceView;
use crate::macos::{IconCache, IconSize, classify_file_badge};
use crate::model::FileEntry;
use crate::ui::theme::ThemeColors;
use gpui::{AnyElement, Context, ParentElement, Styled, div, img, prelude::*, px, rgb};
use std::sync::Arc;

impl WorkspaceView {
    pub(super) fn render_file_icon(
        &self,
        entry: &FileEntry,
        size_px: f32,
        prefer_thumbnail: bool,
        colors: ThemeColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon_tier = if size_px >= 36.0 {
            IconSize::Large
        } else {
            IconSize::Small
        };

        let wrap_symlink = |base: AnyElement| -> AnyElement {
            if !entry.is_symlink {
                return base;
            }
            let badge_sz = if size_px >= 36.0 { 16.0 } else { 10.0 };
            let arrow_sz = if size_px >= 36.0 { 9.0 } else { 6.0 };
            div()
                .relative()
                .w(px(size_px))
                .h(px(size_px))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(base)
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .w(px(badge_sz))
                        .h(px(badge_sz))
                        .rounded_full()
                        .bg(colors.surface_bg)
                        .border_1()
                        .border_color(colors.glass_border_strong)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(self.render_sf_icon(
                            "arrow.up.forward",
                            colors.icon_primary_rgb,
                            arrow_sz,
                            "↗",
                        )),
                )
                .into_any_element()
        };

        if prefer_thumbnail && entry.is_image() {
            match self.services.icons.lookup_thumbnail(&entry.path) {
                Some(Some(thumb)) => {
                    return wrap_symlink(
                        div()
                            .w(px(size_px))
                            .h(px(size_px))
                            .rounded(px(10.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(colors.glass_border_strong)
                            .shadow(colors.pill_shadows())
                            .child(img(thumb).w(px(size_px)).h(px(size_px)))
                            .into_any_element(),
                    );
                }
                Some(None) => {
                    // 失败负缓存命中：不再重复读盘解码，回落类型徽章图标
                }
                None if self.services.icons.begin_thumbnail_load(&entry.path) => {
                    let icons = Arc::clone(&self.services.icons);
                    let path = entry.path.clone();
                    cx.spawn(async move |this, cx| {
                        let loaded = cx
                            .background_executor()
                            .spawn(async move { icons.finish_thumbnail_load(&path) })
                            .await;
                        if loaded {
                            let _ = this.update(cx, |_, cx| cx.notify());
                        }
                    })
                    .detach();
                }
                None => {}
            }
        }

        // `.app` 图标按路径独立缓存，走后台异步加载（原子去重 + 失败负缓存）避免浏览 `/Applications` 时阻塞主线程
        if IconCache::is_app_bundle(&entry.path, entry.is_dir) {
            match self
                .services
                .icons
                .lookup_icon(&entry.path, entry.is_dir, icon_tier)
            {
                Some(Some(icon)) => {
                    return wrap_symlink(
                        img(icon)
                            .w(px(size_px))
                            .h(px(size_px))
                            .flex_shrink_0()
                            .into_any_element(),
                    );
                }
                Some(None) => {}
                None if self.services.icons.begin_icon_load(
                    &entry.path,
                    entry.is_dir,
                    icon_tier,
                ) =>
                {
                    let icons = Arc::clone(&self.services.icons);
                    let path = entry.path.clone();
                    let is_dir = entry.is_dir;
                    cx.spawn(async move |this, cx| {
                        let loaded = cx
                            .background_executor()
                            .spawn(async move { icons.finish_icon_load(&path, is_dir, icon_tier) })
                            .await;
                        if loaded {
                            let _ = this.update(cx, |_, cx| cx.notify());
                        }
                    })
                    .detach();
                }
                None => {}
            }
            return wrap_symlink(
                div()
                    .w(px(size_px))
                    .h(px(size_px))
                    .rounded(px(size_px * 0.22))
                    .bg(colors.file_card_bg)
                    .border_1()
                    .border_color(colors.file_card_border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.render_sf_icon("app.fill", colors.accent_rgb, size_px * 0.56, "⌘"))
                    .into_any_element(),
            );
        }

        // 常见文件类型使用液态玻璃分类卡片 + 彩色 SF Symbol / 扩展名微徽章，彻底解决白纸撞脸问题
        if !entry.is_dir
            && let Some(ext) = entry.path.extension().and_then(|e| e.to_str())
            && let Some(badge) = classify_file_badge(ext)
        {
            let accent = rgb(badge.accent_rgb);
            let card = if size_px >= 36.0 {
                // 网格大卡片：液态玻璃折角文档造型 + 居中彩色 SF Symbol + 底部高对比扩展名胶囊
                div()
                    .w(px(size_px * 0.88))
                    .h(px(size_px))
                    .rounded(px(11.0))
                    .bg(colors.file_card_bg)
                    .border_1()
                    .border_color(colors.file_card_border)
                    .shadow(colors.pill_shadows())
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .py_1p5()
                    .px_1()
                    .child(
                        div()
                            .w(px(22.0))
                            .h(px(3.0))
                            .rounded_full()
                            .bg(accent.opacity(0.85)),
                    )
                    .child(self.render_sf_icon(badge.symbol, badge.accent_rgb, 24.0, "•"))
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(accent)
                            .text_color(rgb(0xffffff))
                            .text_size(px(9.0))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(badge.tag),
                    )
                    .into_any_element()
            } else {
                // 列表紧凑徽章：通透彩色玻璃方盾 + 锐利 SF Symbol（避免小尺寸文字挤压）
                div()
                    .w(px(size_px))
                    .h(px(size_px))
                    .flex_shrink_0()
                    .rounded(px(6.0))
                    .bg(accent.opacity(if colors.is_dark { 0.22 } else { 0.14 }))
                    .border_1()
                    .border_color(accent.opacity(0.45))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.render_sf_icon(badge.symbol, badge.accent_rgb, size_px * 0.62, "•"))
                    .into_any_element()
            };
            return wrap_symlink(card);
        }

        // 目录（含系统特殊目录徽章）与专有格式回退至 macOS 原生高清双档图标
        if let Some(icon) =
            self.services
                .icons
                .icon_for_path_sync(&entry.path, entry.is_dir, icon_tier)
        {
            wrap_symlink(
                img(icon)
                    .w(px(size_px))
                    .h(px(size_px))
                    .flex_shrink_0()
                    .into_any_element(),
            )
        } else {
            let sym = if entry.is_dir {
                "folder.fill"
            } else {
                "doc.fill"
            };
            let tint = if entry.is_dir {
                colors.accent_rgb
            } else {
                colors.icon_muted_rgb
            };
            wrap_symlink(
                div()
                    .w(px(size_px))
                    .h(px(size_px))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.render_sf_icon(sym, tint, size_px * 0.72, "•"))
                    .into_any_element(),
            )
        }
    }
}
