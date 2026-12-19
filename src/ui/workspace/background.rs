use super::{DirLoadError, WorkspaceView, persist_all_sessions};
use crate::config::{AppConfig, WindowSession};
use crate::fs::{TransferEvent, TransferOp, list_directory};
use crate::macos::list_mounted_volumes;
use crate::model::{TabKind, ViewMode};
use gpui::Context;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
        let win = WindowSession::from_tabs(&self.tab_bar.tabs, self.tab_bar.active_index());
        let mut map = self.services.window_sessions.write();
        map.insert(self.window_id, win);
        persist_all_sessions(&map)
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
                if let Some(renaming) = this.renaming_path.clone() {
                    if let Some(idx) = this.entries.iter().position(|e| e.path == renaming) {
                        match this.tab_bar.active().view_mode {
                            ViewMode::List => {
                                this.list_scroll
                                    .scroll_to_item(idx, gpui::ScrollStrategy::Nearest);
                            }
                            ViewMode::Grid => {
                                let row = idx / this.last_grid_cols.max(1);
                                this.grid_scroll
                                    .scroll_to_item(row, gpui::ScrollStrategy::Nearest);
                            }
                        }
                    } else if check_renaming {
                        this.renaming_path = None;
                    }
                }
                this.reconcile_selection_with_entries();
                this.apply_pending_select();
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
