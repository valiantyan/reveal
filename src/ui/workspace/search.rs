use super::WorkspaceView;
use crate::model::{PinnedSearch, SearchScope, TabId, TabKind};
use crate::search::{SearchQuery, SearchResultSet, search_folder};
use gpui::{Context, Focusable, Window};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 封装实时搜索的代次控制、取消令牌、归属标签、作用域与结果集
pub(super) struct SearchState {
    pub scope: SearchScope,
    pub results: Option<SearchResultSet>,
    owner_tab_id: Option<TabId>,
    generation: u64,
    cancel: Arc<AtomicBool>,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            scope: SearchScope::Folder,
            results: None,
            owner_tab_id: None,
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl SearchState {
    pub fn invalidate(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.generation += 1;
    }

    pub fn begin_search(&mut self) -> (u64, Arc<AtomicBool>) {
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        self.generation += 1;
        (self.generation, cancel)
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub fn set_results(&mut self, owner_tab_id: TabId, results: SearchResultSet) {
        self.results = Some(results);
        self.owner_tab_id = Some(owner_tab_id);
    }

    /// 清除搜索结果并返回其归属标签 ID（仅当确实存在结果时返回 Some）
    pub fn take_results_owner(&mut self) -> Option<TabId> {
        let had_results = self.results.take().is_some();
        let owner = self.owner_tab_id.take();
        had_results.then_some(owner).flatten()
    }
}

impl WorkspaceView {
    pub(super) fn invalidate_pending_search(&mut self) {
        self.search.invalidate();
    }

    /// 清空搜索结果并同步清理归属标签（含刚关闭进入恢复栈的标签）上残留的搜索命中选区与游标索引
    pub(crate) fn clear_search_results(&mut self) {
        if let Some(owner_id) = self.search.take_results_owner()
            && let Some(tab) = self
                .tab_bar
                .tabs
                .iter_mut()
                .chain(self.tab_bar.closed_stack.iter_mut())
                .find(|t| t.id == owner_id)
        {
            tab.clear_selection();
        }
    }

    pub(super) fn exit_search_tab_to_dir(&mut self, cx: &mut Context<Self>) {
        let base = self.tab_bar.active().current_dir().clone();
        // 直接把当前搜索 Tab 原地还原为 base_dir，避免向 history 压入重复的 base_dir 记录
        self.tab_bar.active_mut().kind = TabKind::Directory(base);
        self.tab_bar.active_mut().clear_selection();
        self.reload_active_tab(cx);
        self.sync_watched_dirs();
        self.save_session_or_toast(cx);
    }

    pub(super) fn trigger_search(&mut self, raw: String, cx: &mut Context<Self>) {
        self.renaming_path = None;
        if raw.trim().is_empty() {
            self.invalidate_pending_search();
            self.clear_search_results();
            if self.tab_bar.active().is_search_tab() {
                self.exit_search_tab_to_dir(cx);
            } else {
                cx.notify();
            }
            return;
        }
        let scope = self.search.scope;
        let base_dir = self.tab_bar.active().current_dir().clone();
        if let TabKind::Search(pinned) = &mut self.tab_bar.active_mut().kind {
            pinned.query = raw.clone();
            pinned.scope = scope;
        }
        self.execute_search(raw, scope, base_dir, cx);
        cx.notify();
    }

    pub(super) fn execute_search(
        &mut self,
        raw: String,
        scope: SearchScope,
        base_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let (generation, cancel) = self.search.begin_search();
        let owner_tab_id = self.tab_bar.active_id;
        let query = SearchQuery::parse(&raw);
        let index = Arc::clone(&self.services.index);

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match scope {
                        SearchScope::Global => index.search(&query, 500, &cancel),
                        SearchScope::Folder => search_folder(&base_dir, &query, 500, &cancel),
                    }
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if this.search.is_current(generation) {
                    if let Some(renaming) = this.renaming_path.clone() {
                        if let Some(idx) = result.hits.iter().position(|h| h.entry.path == renaming)
                        {
                            this.scroll_to_entry(idx, gpui::ScrollStrategy::Nearest);
                        } else {
                            this.renaming_path = None;
                        }
                    }
                    this.search.set_results(owner_tab_id, result);
                    this.tab_bar.active_mut().clear_selection();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn focus_search(
        &mut self,
        scope: SearchScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search.scope = scope;
        if scope == SearchScope::Global {
            self.services.index.prewarm_async();
        }
        let handle = self.search_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.search_input.update(cx, |i, cx| i.select_all_text(cx));
        let cur = self.search_input.read(cx).value().to_string();
        if !cur.trim().is_empty() {
            self.trigger_search(cur, cx);
        }
        cx.notify();
    }

    pub(super) fn pin_current_search_as_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let q = self.search_input.read(cx).value().trim().to_string();
        if q.is_empty() {
            return;
        }
        let base_dir = self.tab_bar.active().current_dir().clone();
        let vm = self.tab_bar.active().view_mode;
        self.tab_bar.open_search_tab(
            PinnedSearch {
                query: q,
                scope: self.search.scope,
                base_dir,
            },
            vm,
        );
        self.reload_active_tab(cx);
        self.save_session_or_toast(cx);
        window.focus(&self.focus_handle, cx);
    }

    pub(super) fn clear_live_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming_path = None;
        self.invalidate_pending_search();
        self.clear_search_results();
        self.search_input.update(cx, |i, cx| i.set_value("", cx));
        if self.tab_bar.active().is_search_tab() {
            self.exit_search_tab_to_dir(cx);
        } else {
            cx.notify();
        }
        window.focus(&self.focus_handle, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_state_cancels_previous_and_rejects_stale_generations() {
        let mut state = SearchState::default();
        let (gen1, cancel1) = state.begin_search();
        assert!(state.is_current(gen1));
        assert!(!cancel1.load(Ordering::Relaxed));

        let (gen2, cancel2) = state.begin_search();
        assert!(cancel1.load(Ordering::Relaxed));
        assert!(!cancel2.load(Ordering::Relaxed));
        assert!(!state.is_current(gen1));
        assert!(state.is_current(gen2));

        state.invalidate();
        assert!(cancel2.load(Ordering::Relaxed));
        assert!(!state.is_current(gen2));

        assert_eq!(state.take_results_owner(), None);
        state.set_results(
            42,
            SearchResultSet {
                hits: Vec::new(),
                total_matched: 0,
                elapsed_ms: 0.0,
            },
        );
        assert_eq!(state.take_results_owner(), Some(42));
        assert_eq!(state.take_results_owner(), None);
    }
}
