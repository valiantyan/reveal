use crate::config::{AppConfig, ThemeMode, parse_user_path};
use crate::search::GlobalIndex;
use crate::ui::components::sync_input_colors;
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::theme::ThemeColors;
use gpui::{
    App, Context, Entity, EventEmitter, Focusable, IntoElement, MouseButton, Render, Subscription,
    Window, div, prelude::*, px,
};
use parking_lot::RwLock;
use std::path::PathBuf;
use std::sync::Arc;

pub enum SettingsModalEvent {
    AddRoot(PathBuf),
    RemoveRoot(PathBuf),
    AddExclude(String),
    RemoveExclude(String),
    RebuildIndex,
    SetDefaultFileViewer(bool),
    Toast { message: String, is_error: bool },
    Close,
}

/// 独立 GPUI Entity：自研全局搜索引擎与系统集成设置弹窗
pub struct SettingsModal {
    config: Arc<RwLock<AppConfig>>,
    index: Arc<GlobalIndex>,
    theme_mode: ThemeMode,
    is_default_viewer: bool,
    add_root_input: Entity<TextInput>,
    add_exclude_input: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsModalEvent> for SettingsModal {}

impl SettingsModal {
    pub fn new(
        config: Arc<RwLock<AppConfig>>,
        index: Arc<GlobalIndex>,
        theme_mode: ThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let add_root_input = cx.new(|cx| TextInput::new("添加索引目录路径，如 /opt", cx));
        let add_exclude_input = cx.new(|cx| TextInput::new("添加排除目录名，如 .venv", cx));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &add_root_input,
            window,
            |_, input, event: &InputEvent, _, cx| match event {
                InputEvent::Submit(raw) => {
                    let expanded = parse_user_path(raw);
                    if !expanded.is_absolute() {
                        cx.emit(SettingsModalEvent::Toast {
                            message: "请输入以 / 或 ~ 开头的绝对路径".into(),
                            is_error: true,
                        });
                    } else if expanded.is_dir() {
                        cx.emit(SettingsModalEvent::AddRoot(expanded));
                        input.update(cx, |i, cx| i.set_value("", cx));
                    } else {
                        cx.emit(SettingsModalEvent::Toast {
                            message: "目录不存在，请检查路径".into(),
                            is_error: true,
                        });
                    }
                }
                InputEvent::Escape => cx.emit(SettingsModalEvent::Close),
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &add_exclude_input,
            window,
            |_, input, event: &InputEvent, _, cx| match event {
                InputEvent::Submit(raw) => {
                    let rule = raw.trim().to_string();
                    if !rule.is_empty() {
                        cx.emit(SettingsModalEvent::AddExclude(rule));
                        input.update(cx, |i, cx| i.set_value("", cx));
                    }
                }
                InputEvent::Escape => cx.emit(SettingsModalEvent::Close),
                _ => {}
            },
        ));

        Self {
            config,
            index,
            theme_mode,
            is_default_viewer: false,
            add_root_input,
            add_exclude_input,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.theme_mode = mode;
    }

    pub fn set_default_viewer(&mut self, enabled: bool) {
        self.is_default_viewer = enabled;
    }

    pub fn has_focused_input(&self, window: &Window, cx: &App) -> bool {
        [&self.add_root_input, &self.add_exclude_input]
            .iter()
            .any(|i| i.read(cx).focus_handle(cx).is_focused(window))
    }
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = ThemeColors::resolve(self.theme_mode, window.appearance());
        sync_input_colors(&[&self.add_root_input, &self.add_exclude_input], colors, cx);

        let cfg = self.config.read().clone();
        div()
            .absolute()
            .inset_0()
            .bg(colors.backdrop)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(520.0))
                    .p_5()
                    .rounded(px(16.0))
                    .bg(colors.surface_bg)
                    .border_1()
                    .border_color(colors.glass_border_strong)
                    .shadow(colors.panel_shadows())
                    .occlude()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_xs()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("自研全局搜索引擎设置（零 Spotlight）"),
                            )
                            .child(
                                div()
                                    .id("close-settings")
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(colors.row_hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(SettingsModalEvent::Close);
                                        }),
                                    )
                                    .child("关闭"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_color(colors.text_muted).child("索引根路径"))
                            .children(cfg.index_roots.into_iter().enumerate().map(|(i, root)| {
                                let r = root.clone();
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(colors.sidebar_bg)
                                    .child(root.display().to_string())
                                    .child(
                                        div()
                                            .id(("rm-root", i))
                                            .text_color(colors.danger)
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |_, _, _, cx| {
                                                    cx.emit(SettingsModalEvent::RemoveRoot(
                                                        r.clone(),
                                                    ));
                                                }),
                                            )
                                            .child("移除"),
                                    )
                            }))
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(colors.border)
                                    .child(self.add_root_input.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_color(colors.text_muted).child("排除目录规则"))
                            .child(div().flex().flex_wrap().gap_1().children(
                                cfg.excluded_dirs.into_iter().enumerate().map(|(i, rule)| {
                                    let rule_clone = rule.clone();
                                    div()
                                        .id(("rm-ex", i))
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .bg(colors.sidebar_bg)
                                        .border_1()
                                        .border_color(colors.border)
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |_, _, _, cx| {
                                                cx.emit(SettingsModalEvent::RemoveExclude(
                                                    rule_clone.clone(),
                                                ));
                                            }),
                                        )
                                        .child(format!("{rule} ×"))
                                }),
                            ))
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(colors.border)
                                    .child(self.add_exclude_input.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .pt_2()
                            .border_t_1()
                            .border_color(colors.border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(colors.text_primary)
                                            .child(if self.is_default_viewer {
                                                "系统默认文件管理器：Reveal"
                                            } else {
                                                "系统默认文件管理器：系统访达"
                                            }),
                                    )
                                    .child(
                                        div().text_color(colors.text_muted).child(
                                            "接管其他 App 的打开文件夹与「在访达中显示」（建议先安装到 /Applications）",
                                        ),
                                    ),
                            )
                            .child({
                                let target_enable = !self.is_default_viewer;
                                div()
                                    .id("toggle-default-viewer-btn")
                                    .px_3()
                                    .py_1p5()
                                    .rounded_full()
                                    .whitespace_nowrap()
                                    .border_1()
                                    .when(target_enable, |d| {
                                        d.bg(colors.control_bg)
                                            .border_color(colors.glass_border_strong)
                                            .text_color(colors.text_primary)
                                            .hover(|s| s.bg(colors.control_hover_bg))
                                    })
                                    .when(!target_enable, |d| {
                                        d.bg(colors.control_bg)
                                            .border_color(colors.border)
                                            .text_color(colors.danger)
                                            .hover(|s| s.bg(colors.control_hover_bg))
                                    })
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |_, _, _, cx| {
                                            cx.emit(SettingsModalEvent::SetDefaultFileViewer(
                                                target_enable,
                                            ));
                                        }),
                                    )
                                    .child(if target_enable {
                                        "设为默认"
                                    } else {
                                        "恢复访达"
                                    })
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_2()
                            .border_t_1()
                            .border_color(colors.border)
                            .child(format!("当前已索引 {} 条路径", self.index.entry_count()))
                            .child(
                                div()
                                    .id("rebuild-index-btn")
                                    .px_3()
                                    .py_1p5()
                                    .rounded_full()
                                    .bg(colors.selection_gradient())
                                    .border_1()
                                    .border_color(colors.glass_border_strong)
                                    .text_color(colors.accent_fg)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(SettingsModalEvent::RebuildIndex);
                                        }),
                                    )
                                    .child("立即重建索引"),
                            ),
                    ),
            )
    }
}
