use super::WorkspaceView;
use crate::fs::{TransferOp, compress_paths, move_to_trash, rename_entry};
use crate::macos::ClipboardIntent;
use crate::ui::actions::{
    CopyFiles, CutFiles, MovePasteFiles, PasteFiles, PermanentDeleteSelected, TrashSelected,
};
use gpui::{Context, Focusable, Window};
use std::path::PathBuf;
use std::sync::Arc;

impl WorkspaceView {
    pub(crate) fn start_rename(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 先将目标条目滚动至虚拟列表/网格可见视口，确保 rename_input 必然挂载
        let mut target_idx = None;
        let mut i = 0;
        self.for_each_visible(|e| {
            if target_idx.is_none() && e.path == path {
                target_idx = Some(i);
            }
            i += 1;
        });
        if let Some(idx) = target_idx {
            self.scroll_to_entry(idx, gpui::ScrollStrategy::Nearest);
        }

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.renaming_path = Some(path);
        self.rename_input.update(cx, |input, cx| {
            input.set_value(name, cx);
            input.select_stem(cx);
        });
        let handle = self.rename_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(super) fn commit_rename(
        &mut self,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.renaming_path.take() else {
            return;
        };
        match rename_entry(&from, &new_name) {
            Ok(to) if to == from => {
                // 名称未发生变化，直接结束编辑，避免对大目录误触发全局索引删除与子树重扫
            }
            Ok(to) => {
                // 索引子树更新在后台完成后再刷新搜索结果，避免全局搜索 Tab 刷新竞态与跨 Tab 错刷
                let index = Arc::clone(&self.services.index);
                let to_bg = to.clone();
                let origin_tab_id = self.tab_bar.active_id;
                let is_search_view =
                    self.tab_bar.active().is_search_tab() || self.search.results.is_some();
                if !is_search_view {
                    self.refresh_directory_entries(cx);
                    self.tab_bar.active_mut().selected.clear();
                    self.tab_bar.active_mut().selected.insert(to);
                }
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .spawn(async move {
                            index.remove_path(&from);
                            index.upsert_path(&to_bg);
                        })
                        .await;
                    if is_search_view {
                        let _ = this.update(cx, |this, cx| {
                            if this.tab_bar.active_id == origin_tab_id {
                                this.refresh_after_mutation(cx);
                            }
                        });
                    }
                })
                .detach();
            }
            Err(e) => self.show_toast(e.to_string(), true, cx),
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn submit_transfer(
        &mut self,
        op: TransferOp,
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    ) {
        if sources.is_empty() || !dest_dir.is_dir() {
            return;
        }
        self.services
            .transfers
            .submit(self.window_id, op, sources, dest_dir);
    }

    pub(crate) fn on_copy_files(&mut self, _: &CopyFiles, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        let n = selected.len();
        self.services.clipboard.set(ClipboardIntent::Copy, selected);
        self.show_toast(format!("已复制 {n} 个项目"), false, cx);
    }

    pub(crate) fn on_cut_files(&mut self, _: &CutFiles, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        if selected.is_empty() {
            return;
        }
        let n = selected.len();
        self.services.clipboard.set(ClipboardIntent::Cut, selected);
        self.show_toast(format!("已剪切 {n} 个项目（⌘V 移动）"), false, cx);
    }

    pub(super) fn paste_with_mode(&mut self, force_move: bool, cx: &mut Context<Self>) {
        if !self.tab_bar.active().is_directory_tab() || self.search.results.is_some() {
            self.show_toast("请先切回目标文件夹再粘贴", false, cx);
            return;
        }
        let Some((intent, paths)) = self.services.clipboard.read(force_move) else {
            return;
        };
        let op = match intent {
            ClipboardIntent::Copy => TransferOp::Copy,
            ClipboardIntent::Cut => TransferOp::Move,
        };
        if op == TransferOp::Move {
            self.services.clipboard.clear_after_move();
        }
        let dest = self.tab_bar.active().current_dir().clone();
        self.submit_transfer(op, paths, dest);
        cx.notify();
    }

    pub(crate) fn on_paste_files(
        &mut self,
        _: &PasteFiles,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paste_with_mode(false, cx);
    }

    pub(super) fn on_move_paste_files(
        &mut self,
        _: &MovePasteFiles,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paste_with_mode(true, cx);
    }

    pub(crate) fn compress_paths_async(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let first_parent = paths[0].parent().map(PathBuf::from);
        let same_parent =
            first_parent.is_some() && paths.iter().all(|p| p.parent() == first_parent.as_deref());
        let Some(dest_dir) = (if same_parent {
            first_parent
        } else if self.tab_bar.active().is_directory_tab() {
            Some(self.tab_bar.active().current_dir().clone())
        } else {
            first_parent
        }) else {
            self.show_toast("无法确定压缩输出目录", true, cx);
            return;
        };

        let n = paths.len();
        let pending_msg = if n == 1 {
            let name = paths[0]
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!("正在压缩 {name}...")
        } else {
            format!("正在压缩 {n} 个项目...")
        };
        self.show_toast(pending_msg, false, cx);

        let index = Arc::clone(&self.services.index);
        let origin_tab_id = self.tab_bar.active_id;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let archive = compress_paths(&paths, &dest_dir)?;
                    index.upsert_path(&archive);
                    Ok::<PathBuf, anyhow::Error>(archive)
                })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(archive) => {
                    if this.tab_bar.active_id == origin_tab_id {
                        this.refresh_after_mutation(cx);
                    }
                    let name = archive
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "归档.zip".to_string());
                    this.show_toast(format!("已压缩为 {name}"), false, cx);
                }
                Err(e) => this.show_toast(e.to_string(), true, cx),
            });
        })
        .detach();
    }

    pub(super) fn trash_paths_async(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        let index = Arc::clone(&self.services.index);
        let origin_tab_id = self.tab_bar.active_id;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    move_to_trash(&paths)?;
                    for p in &paths {
                        index.remove_path(p);
                    }
                    Ok::<(), anyhow::Error>(())
                })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    if this.tab_bar.active_id == origin_tab_id {
                        this.refresh_after_mutation(cx);
                    }
                    this.show_toast(format!("已移入废纸篓 ({n} 项)"), false, cx);
                }
                Err(e) => this.show_toast(e.to_string(), true, cx),
            });
        })
        .detach();
    }

    pub(crate) fn on_trash_selected(
        &mut self,
        _: &TrashSelected,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        self.trash_paths_async(selected, cx);
    }

    pub(crate) fn on_permanent_delete(
        &mut self,
        _: &PermanentDeleteSelected,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let selected = self.selected_paths();
        if !selected.is_empty() {
            self.confirm_perm_delete = Some(selected);
            cx.notify();
        }
    }
}
