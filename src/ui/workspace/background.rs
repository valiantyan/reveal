use super::{DirLoadError, WorkspaceView, persist_all_sessions};
use crate::config::{AppConfig, PersistedWindowBounds, PersistedWindowMode, WindowSession};
use crate::fs::{TransferEvent, TransferOp, list_directory};
use crate::macos::list_mounted_volumes;
use crate::model::TabKind;
use gpui::{App, Bounds, Context, DisplayId, Pixels, Window, WindowBounds, point, px, size};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) const DEFAULT_WINDOW_WIDTH: f32 = 1160.0;
pub(super) const DEFAULT_WINDOW_HEIGHT: f32 = 740.0;
pub(super) const MIN_WINDOW_WIDTH: f32 = 860.0;
pub(super) const MIN_WINDOW_HEIGHT: f32 = 540.0;
const BOUNDS_SAVE_DEBOUNCE: Duration = Duration::from_millis(250);

/// 按当前显示器可见区域与最小窗口约束安全裁剪已保存的窗口边界，非法数值返回 None 以回退默认居中
pub(super) fn sanitize_window_bounds(
    saved: &PersistedWindowBounds,
    visible: Bounds<Pixels>,
) -> Option<WindowBounds> {
    if !saved.x.is_finite()
        || !saved.y.is_finite()
        || !saved.width.is_finite()
        || !saved.height.is_finite()
        || saved.width <= 0.0
        || saved.height <= 0.0
    {
        return None;
    }

    let vis_x = f32::from(visible.origin.x);
    let vis_y = f32::from(visible.origin.y);
    let vis_w = f32::from(visible.size.width);
    let vis_h = f32::from(visible.size.height);
    if !vis_w.is_finite() || !vis_h.is_finite() || vis_w <= 0.0 || vis_h <= 0.0 {
        return None;
    }

    let min_w = MIN_WINDOW_WIDTH.min(vis_w);
    let min_h = MIN_WINDOW_HEIGHT.min(vis_h);
    let width = saved.width.clamp(min_w, vis_w);
    let height = saved.height.clamp(min_h, vis_h);
    let max_x = vis_x + (vis_w - width).max(0.0);
    let max_y = vis_y + (vis_h - height).max(0.0);
    let x = saved.x.clamp(vis_x, max_x);
    let y = saved.y.clamp(vis_y, max_y);

    let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
    Some(match saved.mode {
        PersistedWindowMode::Windowed => WindowBounds::Windowed(bounds),
        PersistedWindowMode::Maximized => WindowBounds::Maximized(bounds),
        PersistedWindowMode::Fullscreen => WindowBounds::Fullscreen(bounds),
    })
}

/// 解析新窗口目标边界与显示器：优先恢复会话中记录的尺寸/位置/状态，缺失或越界时自动裁剪/回退默认居中
pub(super) fn resolve_window_bounds(
    restored: Option<&WindowSession>,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    if let Some(saved) = restored.and_then(|s| s.bounds.as_ref()) {
        let display = saved
            .display_uuid
            .as_deref()
            .and_then(|uuid| {
                cx.displays()
                    .into_iter()
                    .find(|d| d.uuid().ok().is_some_and(|u| u.to_string() == uuid))
            })
            .or_else(|| cx.primary_display());
        if let Some(display) = display
            && let Some(bounds) = sanitize_window_bounds(saved, display.visible_bounds())
        {
            return (bounds, Some(display.id()));
        }
    }
    let default = Bounds::centered(
        None,
        size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
        cx,
    );
    (WindowBounds::Windowed(default), None)
}

/// 采集当前窗口的可持久化边界与所在显示器 UUID；若全屏恢复尺寸尚未就绪则保留上一份有效尺寸
pub(super) fn capture_window_bounds(
    window: &Window,
    cx: &App,
    fallback: Option<&PersistedWindowBounds>,
) -> Option<PersistedWindowBounds> {
    let (mode, rect) = match window.window_bounds() {
        WindowBounds::Windowed(b) => (PersistedWindowMode::Windowed, b),
        WindowBounds::Maximized(b) => (PersistedWindowMode::Maximized, b),
        WindowBounds::Fullscreen(b) => (PersistedWindowMode::Fullscreen, b),
    };
    let display_uuid = window
        .display(cx)
        .and_then(|d| d.uuid().ok())
        .map(|u| u.to_string())
        .or_else(|| fallback.and_then(|f| f.display_uuid.clone()));

    let x = f32::from(rect.origin.x);
    let y = f32::from(rect.origin.y);
    let width = f32::from(rect.size.width);
    let height = f32::from(rect.size.height);

    if x.is_finite()
        && y.is_finite()
        && width.is_finite()
        && height.is_finite()
        && width > 0.0
        && height > 0.0
    {
        return Some(PersistedWindowBounds {
            x,
            y,
            width,
            height,
            mode,
            display_uuid,
        });
    }

    fallback.map(|prev| PersistedWindowBounds {
        mode,
        display_uuid,
        ..prev.clone()
    })
}

impl WorkspaceView {
    pub(crate) fn update_index_config(
        &mut self,
        mutate: impl FnOnce(&mut AppConfig),
        toast_msg: &str,
        cx: &mut Context<Self>,
    ) {
        let (roots, excluded) = {
            let mut cfg = self.services.config.write();
            mutate(&mut cfg);
            let _ = cfg.save();
            (cfg.index_roots.clone(), cfg.excluded_dirs.clone())
        };
        self.services.index.update_config(roots, excluded);
        self.show_toast(toast_msg, false, cx);
    }

    /// 定期排空本窗口订阅的 FSEvents 目录刷新、文件传输进度与索引状态事件
    pub(super) fn start_background_pump(&self, cx: &mut Context<Self>) {
        let watcher_rx = self.services.watcher.subscribe();
        let transfer_rx = self.services.transfers.subscribe(self.window_id);
        let index = Arc::clone(&self.services.index);

        cx.spawn(async move |this, cx| {
            let mut tick: u32 = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                tick = tick.wrapping_add(1);

                let mut dirty_dirs = HashSet::new();
                while let Ok(dir) = watcher_rx.try_recv() {
                    dirty_dirs.insert(dir);
                }

                let mut transfer_events = Vec::new();
                while let Ok(ev) = transfer_rx.try_recv() {
                    transfer_events.push(ev);
                }

                let next_status = index.status();
                // 每 ~2.4 秒后台刷新一次 /Volumes，支持外接磁盘和 .dmg 热插拔
                let next_volumes = if tick.is_multiple_of(20) {
                    Some(
                        cx.background_executor()
                            .spawn(async { list_mounted_volumes() })
                            .await,
                    )
                } else {
                    None
                };

                let keep_going = this.update(cx, |this, cx| {
                    let mut changed = false;

                    if let Some(vols) = next_volumes
                        && vols != this.volumes
                    {
                        this.volumes = vols;
                        changed = true;
                    }

                    if let Some((_, _, set_at)) = &this.toast
                        && set_at.elapsed() >= Duration::from_secs(4)
                    {
                        this.toast = None;
                        changed = true;
                    }

                    if this.index_status != next_status {
                        this.index_status = next_status;
                        changed = true;
                    }

                    let mut need_refresh = false;
                    let active_dir = this.tab_bar.active().current_dir().clone();
                    // 仅在真正收到事件时才调用 canonicalize，避免 120ms 空闲轮询触发磁盘 I/O
                    let active_dir_canon = if !dirty_dirs.is_empty() || !transfer_events.is_empty()
                    {
                        std::fs::canonicalize(&active_dir).ok()
                    } else {
                        None
                    };

                    for ev in transfer_events {
                        changed = true;
                        match ev {
                            TransferEvent::Progress(prog) => {
                                this.active_transfers.insert(prog.job_id, prog);
                            }
                            TransferEvent::Conflict(prompt) => {
                                this.renaming_path = None;
                                this.conflict_queue.push_back(prompt);
                            }
                            TransferEvent::Finished {
                                job_id,
                                op,
                                affected_dirs,
                                canceled,
                                error,
                            } => {
                                this.active_transfers.remove(&job_id);
                                this.conflict_queue.retain(|p| p.job_id != job_id);
                                if affected_dirs.iter().any(|d| {
                                    *d == active_dir
                                        || active_dir_canon.as_ref().is_some_and(|ac| {
                                            std::fs::canonicalize(d).ok().as_ref() == Some(ac)
                                        })
                                }) {
                                    need_refresh = true;
                                }
                                if let Some(err) = error {
                                    this.toast =
                                        Some((format!("操作失败: {err}"), true, Instant::now()));
                                } else if canceled {
                                    this.toast =
                                        Some(("已取消传输任务".into(), false, Instant::now()));
                                } else {
                                    let label = match op {
                                        TransferOp::Copy => "复制完成",
                                        TransferOp::Move => "移动完成",
                                    };
                                    this.toast = Some((label.into(), false, Instant::now()));
                                }
                            }
                        }
                    }

                    if this.tab_bar.active().is_directory_tab()
                        && this.search.results.is_none()
                        && (dirty_dirs.contains(&active_dir)
                            || active_dir_canon
                                .as_ref()
                                .is_some_and(|ac| dirty_dirs.contains(ac)))
                    {
                        need_refresh = true;
                    }

                    if need_refresh {
                        this.refresh_after_mutation(cx);
                    }
                    if changed {
                        cx.notify();
                    }
                });

                if keep_going.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn show_toast(
        &mut self,
        msg: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        self.toast = Some((msg.into(), is_error, Instant::now()));
        cx.notify();
    }

    pub(crate) fn session_window_index(&self) -> usize {
        let map = self.services.window_sessions.read();
        let mut keys: Vec<u64> = map.keys().copied().collect();
        keys.sort_unstable();
        keys.iter().position(|&k| k == self.window_id).unwrap_or(0)
    }

    pub(crate) fn save_session(&self) -> anyhow::Result<()> {
        let win = WindowSession::from_tabs(&self.tab_bar.tabs, self.tab_bar.active_index())
            .with_bounds(self.window_bounds.clone());
        let mut map = self.services.window_sessions.write();
        map.insert(self.window_id, win);
        persist_all_sessions(&map)
    }

    /// 响应窗口缩放/移动/全屏切换：即时更新内存会话表并防抖落盘，避免拖拽过程中阻塞主线程 I/O
    pub(super) fn on_window_bounds_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bounds) = capture_window_bounds(window, cx, self.window_bounds.as_ref()) else {
            return;
        };
        if self.window_bounds.as_ref() == Some(&bounds) {
            return;
        }
        self.window_bounds = Some(bounds.clone());
        {
            let mut map = self.services.window_sessions.write();
            if let Some(entry) = map.get_mut(&self.window_id) {
                entry.bounds = Some(bounds);
            } else {
                map.insert(
                    self.window_id,
                    WindowSession::from_tabs(&self.tab_bar.tabs, self.tab_bar.active_index())
                        .with_bounds(Some(bounds)),
                );
            }
        }

        self.bounds_save_gen = self.bounds_save_gen.wrapping_add(1);
        let gen_id = self.bounds_save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BOUNDS_SAVE_DEBOUNCE).await;
            let _ = this.update(cx, |this, _| {
                if this.bounds_save_gen == gen_id {
                    let _ = this.save_session();
                }
            });
        })
        .detach();
    }

    pub(crate) fn save_session_or_toast(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = self.save_session() {
            self.show_toast(format!("写入 session.json 失败: {err}"), true, cx);
        }
    }

    pub(crate) fn sync_watched_dirs(&self) {
        let dirs: HashSet<PathBuf> = self
            .tab_bar
            .tabs
            .iter()
            .filter_map(|t| match &t.kind {
                TabKind::Directory(p) => Some(p.clone()),
                TabKind::Search(_) | TabKind::Bookmarks | TabKind::Sessions => None,
            })
            .collect();
        self.services.watcher.sync_window_dirs(self.window_id, dirs);
    }

    /// 后台异步加载目录条目，带代际校验防快速切 Tab 串页，绝不阻塞 UI 主线程首帧
    pub(super) fn spawn_directory_load(
        &mut self,
        dir: PathBuf,
        check_renaming: bool,
        cx: &mut Context<Self>,
    ) {
        self.dir_load_gen = self.dir_load_gen.wrapping_add(1);
        let gen_id = self.dir_load_gen;
        let show_hidden = self.show_hidden;
        let sort = self.tab_bar.active().sort;
        if self.loaded_dir.as_ref() != Some(&dir) {
            self.entries.clear();
            self.load_error = None;
        }
        let dir_for_bg = dir.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { list_directory(&dir_for_bg, show_hidden, sort) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.dir_load_gen != gen_id {
                    return;
                }
                match result {
                    Ok(list) => {
                        this.entries = list;
                        this.loaded_dir = Some(dir);
                        this.load_error = None;
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.loaded_dir = None;
                        this.load_error = Some(DirLoadError::from_anyhow(dir, &e));
                    }
                }
                if this.search.results.is_none() {
                    if let Some(renaming) = this.renaming_path.clone() {
                        if let Some(idx) = this.entries.iter().position(|e| e.path == renaming) {
                            this.scroll_to_entry(idx, gpui::ScrollStrategy::Nearest);
                        } else if check_renaming {
                            this.renaming_path = None;
                        }
                    }
                    this.reconcile_selection_with_entries();
                    this.apply_pending_select();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 轻量后台刷新：仅刷新目录条目，绝不打断正在进行的原地重命名或已打开的右键菜单
    pub(super) fn refresh_directory_entries(&mut self, cx: &mut Context<Self>) {
        if let TabKind::Directory(dir) = self.tab_bar.active().kind.clone() {
            self.spawn_directory_load(dir, true, cx);
        }
    }

    /// 文件变更（重命名/删至废纸篓/永久删除）后原地刷新，保留实时搜索框内容不退回原目录
    pub(crate) fn refresh_after_mutation(&mut self, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_search_tab() {
            self.reload_active_tab(cx);
        } else if self.search.results.is_some() {
            self.refresh_directory_entries(cx);
            let q = self.search_input.read(cx).value().to_string();
            if !q.trim().is_empty() {
                let base = self.tab_bar.active().current_dir().clone();
                self.execute_search(q, self.search.scope, base, cx);
            }
        } else {
            self.refresh_directory_entries(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_visible(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn sanitize_window_bounds_preserves_valid_bounds_and_modes() {
        let visible = make_visible(0.0, 38.0, 1512.0, 870.0);
        let saved = PersistedWindowBounds {
            x: 120.0,
            y: 64.0,
            width: 1320.0,
            height: 810.0,
            mode: PersistedWindowMode::Windowed,
            display_uuid: None,
        };
        assert_eq!(
            sanitize_window_bounds(&saved, visible),
            Some(WindowBounds::Windowed(make_visible(
                120.0, 64.0, 1320.0, 810.0
            )))
        );

        let fs_saved = PersistedWindowBounds {
            mode: PersistedWindowMode::Fullscreen,
            ..saved.clone()
        };
        assert_eq!(
            sanitize_window_bounds(&fs_saved, visible),
            Some(WindowBounds::Fullscreen(make_visible(
                120.0, 64.0, 1320.0, 810.0
            )))
        );

        let max_saved = PersistedWindowBounds {
            mode: PersistedWindowMode::Maximized,
            ..saved
        };
        assert_eq!(
            sanitize_window_bounds(&max_saved, visible),
            Some(WindowBounds::Maximized(make_visible(
                120.0, 64.0, 1320.0, 810.0
            )))
        );
    }

    #[test]
    fn sanitize_window_bounds_clamps_min_max_and_offscreen_position() {
        let visible = make_visible(0.0, 38.0, 1440.0, 820.0);

        // 过小尺寸裁剪到最小窗口约束 860x540，负坐标裁剪回可见区左上角
        let too_small = PersistedWindowBounds {
            x: -200.0,
            y: -50.0,
            width: 400.0,
            height: 300.0,
            mode: PersistedWindowMode::Windowed,
            display_uuid: None,
        };
        assert_eq!(
            sanitize_window_bounds(&too_small, visible),
            Some(WindowBounds::Windowed(make_visible(
                0.0,
                38.0,
                MIN_WINDOW_WIDTH,
                MIN_WINDOW_HEIGHT,
            )))
        );

        // 外接大屏断开后超大尺寸与越界坐标安全收敛至当前屏幕可见区
        let oversized = PersistedWindowBounds {
            x: 2400.0,
            y: 1200.0,
            width: 2200.0,
            height: 1300.0,
            mode: PersistedWindowMode::Windowed,
            display_uuid: None,
        };
        assert_eq!(
            sanitize_window_bounds(&oversized, visible),
            Some(WindowBounds::Windowed(make_visible(
                0.0, 38.0, 1440.0, 820.0
            )))
        );

        // 合法尺寸但偏出右下角时保持原尺寸并拉回可见区
        let shifted = PersistedWindowBounds {
            x: 900.0,
            y: 600.0,
            width: 1000.0,
            height: 600.0,
            mode: PersistedWindowMode::Windowed,
            display_uuid: None,
        };
        assert_eq!(
            sanitize_window_bounds(&shifted, visible),
            Some(WindowBounds::Windowed(make_visible(
                440.0, 258.0, 1000.0, 600.0
            )))
        );
    }

    #[test]
    fn sanitize_window_bounds_rejects_invalid_and_handles_tiny_display() {
        let visible = make_visible(0.0, 25.0, 1280.0, 720.0);
        for bad in [
            PersistedWindowBounds {
                x: f32::NAN,
                y: 50.0,
                width: 1000.0,
                height: 700.0,
                mode: PersistedWindowMode::Windowed,
                display_uuid: None,
            },
            PersistedWindowBounds {
                x: 50.0,
                y: 50.0,
                width: 0.0,
                height: 700.0,
                mode: PersistedWindowMode::Windowed,
                display_uuid: None,
            },
            PersistedWindowBounds {
                x: 50.0,
                y: 50.0,
                width: 1000.0,
                height: -10.0,
                mode: PersistedWindowMode::Windowed,
                display_uuid: None,
            },
            PersistedWindowBounds {
                x: f32::INFINITY,
                y: 50.0,
                width: 1000.0,
                height: 700.0,
                mode: PersistedWindowMode::Windowed,
                display_uuid: None,
            },
        ] {
            assert_eq!(sanitize_window_bounds(&bad, visible), None);
        }

        // 极小分辨率屏幕不发生 clamp 反转 panic
        let tiny = make_visible(0.0, 0.0, 640.0, 480.0);
        let normal = PersistedWindowBounds {
            x: 10.0,
            y: 10.0,
            width: 1160.0,
            height: 740.0,
            mode: PersistedWindowMode::Windowed,
            display_uuid: None,
        };
        assert_eq!(
            sanitize_window_bounds(&normal, tiny),
            Some(WindowBounds::Windowed(make_visible(0.0, 0.0, 640.0, 480.0)))
        );
    }
}
