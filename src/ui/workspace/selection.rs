use super::{ContextMenuState, WorkspaceView, is_browsable_dir};
use crate::model::{FileEntry, ViewMode};
use gpui::{ClickEvent, Context, MouseDownEvent, Window};
use std::collections::HashSet;
use std::path::PathBuf;

pub(super) fn selection_range_bounds(
    anchor: Option<usize>,
    target: usize,
    total: usize,
) -> Option<(usize, usize)> {
    if total == 0 || target >= total {
        return None;
    }
    let anchor = anchor.unwrap_or(target).min(total - 1);
    Some(if anchor <= target {
        (anchor, target)
    } else {
        (target, anchor)
    })
}

pub(super) fn compute_stepped_index(
    current: Option<usize>,
    count: usize,
    delta: isize,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match current {
        None => {
            if delta > 0 {
                0
            } else {
                count - 1
            }
        }
        Some(cur) => (cur as isize + delta).clamp(0, (count - 1) as isize) as usize,
    })
}

impl WorkspaceView {
    pub(super) fn reconcile_selection_with_entries(&mut self) {
        let valid: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
        let len = self.entries.len();
        let tab = self.tab_bar.active_mut();
        tab.selected.retain(|p| valid.contains(p));
        if len == 0 {
            tab.focus_index = None;
            tab.anchor_index = None;
        } else {
            if let Some(f) = tab.focus_index {
                tab.focus_index = Some(f.min(len - 1));
            }
            if let Some(a) = tab.anchor_index {
                tab.anchor_index = Some(a.min(len - 1));
            }
        }
    }

    pub(super) fn visible_len(&self) -> usize {
        if let Some(res) = &self.search.results {
            res.hits.len()
        } else {
            self.entries.len()
        }
    }

    pub(super) fn visible_slice_cloned(&self, start: usize, len: usize) -> Vec<FileEntry> {
        if let Some(res) = &self.search.results {
            res.hits
                .iter()
                .skip(start)
                .take(len)
                .map(|h| h.entry.clone())
                .collect()
        } else {
            self.entries.iter().skip(start).take(len).cloned().collect()
        }
    }

    pub(super) fn for_each_visible(&self, mut f: impl FnMut(&FileEntry)) {
        if let Some(res) = &self.search.results {
            for h in &res.hits {
                f(&h.entry);
            }
        } else {
            for e in &self.entries {
                f(e);
            }
        }
    }

    pub(super) fn selected_paths(&self) -> Vec<PathBuf> {
        let selected = &self.tab_bar.active().selected;
        if selected.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(selected.len());
        self.for_each_visible(|e| {
            if selected.contains(&e.path) {
                out.push(e.path.clone());
            }
        });
        out
    }

    pub(super) fn selected_drag_items(&self) -> Vec<(PathBuf, bool)> {
        let selected = &self.tab_bar.active().selected;
        if selected.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(selected.len());
        self.for_each_visible(|e| {
            if selected.contains(&e.path) {
                out.push((e.path.clone(), e.is_dir));
            }
        });
        out
    }

    pub(super) fn visible_path_at(&self, idx: usize) -> Option<PathBuf> {
        if let Some(res) = &self.search.results {
            res.hits.get(idx).map(|h| h.entry.path.clone())
        } else {
            self.entries.get(idx).map(|e| e.path.clone())
        }
    }

    pub(super) fn visible_paths_in_range(&self, lo: usize, hi: usize) -> Vec<PathBuf> {
        if let Some(res) = &self.search.results {
            res.hits
                .get(lo..=hi)
                .map(|s| s.iter().map(|h| h.entry.path.clone()).collect())
                .unwrap_or_default()
        } else {
            self.entries
                .get(lo..=hi)
                .map(|s| s.iter().map(|e| e.path.clone()).collect())
                .unwrap_or_default()
        }
    }

    pub(super) fn select_index(
        &mut self,
        idx: usize,
        cmd_multi: bool,
        shift_range: bool,
        cx: &mut Context<Self>,
    ) {
        let total = self.visible_len();
        if idx >= total {
            return;
        }
        if shift_range {
            let Some((lo, hi)) =
                selection_range_bounds(self.tab_bar.active().anchor_index, idx, total)
            else {
                return;
            };
            let range_paths = self.visible_paths_in_range(lo, hi);
            let tab = self.tab_bar.active_mut();
            tab.selected.clear();
            tab.selected.extend(range_paths);
            tab.focus_index = Some(idx);
        } else if let Some(target) = self.visible_path_at(idx) {
            let tab = self.tab_bar.active_mut();
            if cmd_multi {
                if !tab.selected.remove(&target) {
                    tab.selected.insert(target);
                }
            } else {
                tab.selected.clear();
                tab.selected.insert(target);
            }
            tab.focus_index = Some(idx);
            tab.anchor_index = Some(idx);
        }
        cx.notify();
    }

    pub(super) fn handle_entry_click(
        &mut self,
        idx: usize,
        path: PathBuf,
        ev: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming_path.as_ref() == Some(&path) {
            return;
        }
        self.context_menu = None;
        self.renaming_path = None;
        window.focus(&self.focus_handle, cx);
        let mods = ev.modifiers();
        let browsable = is_browsable_dir(&path);

        if mods.shift {
            self.select_index(idx, false, true, cx);
        } else if mods.platform {
            if browsable {
                self.navigate_to(path, true, cx);
            } else {
                self.select_index(idx, true, false, cx);
            }
        } else if browsable {
            // 文件夹单击直接进入（采用 on_click 触发，按住拖拽文件夹时不会误进入）
            self.navigate_to(path, false, cx);
        } else if ev.click_count() >= 2 {
            self.navigate_to(path, false, cx);
        } else {
            self.select_index(idx, false, false, cx);
        }
    }

    pub(super) fn handle_entry_right_click(
        &mut self,
        idx: usize,
        path: PathBuf,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming_path = None;
        window.focus(&self.focus_handle, cx);
        if !self.tab_bar.active().selected.contains(&path) {
            self.select_index(idx, false, false, cx);
        }
        let browsable = is_browsable_dir(&path);
        self.context_menu = Some(ContextMenuState::Entry {
            path,
            is_browsable_dir: browsable,
            position: ev.position,
        });
        cx.notify();
    }

    pub(super) fn scroll_to_entry(&self, idx: usize, strategy: gpui::ScrollStrategy) {
        match self.tab_bar.active().view_mode {
            ViewMode::List => {
                self.list_scroll.scroll_to_item(idx, strategy);
            }
            ViewMode::Grid => {
                let row = idx / self.last_grid_cols.max(1);
                self.grid_scroll.scroll_to_item(row, strategy);
            }
        }
    }

    pub(super) fn step_selection(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let Some(next) =
            compute_stepped_index(self.tab_bar.active().focus_index, self.visible_len(), delta)
        else {
            return;
        };
        self.select_index(next, false, extend, cx);
        self.scroll_to_entry(next, gpui::ScrollStrategy::Nearest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_stepped_index_handles_empty_unfocused_and_clamping() {
        assert_eq!(compute_stepped_index(None, 0, 1), None);
        assert_eq!(compute_stepped_index(None, 5, 1), Some(0));
        assert_eq!(compute_stepped_index(None, 5, -1), Some(4));
        assert_eq!(compute_stepped_index(Some(0), 5, -1), Some(0));
        assert_eq!(compute_stepped_index(Some(4), 5, 1), Some(4));
        assert_eq!(compute_stepped_index(Some(2), 5, 1), Some(3));
        assert_eq!(compute_stepped_index(Some(2), 5, -1), Some(1));
    }

    #[test]
    fn selection_range_bounds_orders_and_clamps_anchor() {
        assert_eq!(selection_range_bounds(None, 0, 0), None);
        assert_eq!(selection_range_bounds(None, 5, 5), None);
        assert_eq!(selection_range_bounds(Some(1), 4, 5), Some((1, 4)));
        assert_eq!(selection_range_bounds(Some(4), 1, 5), Some((1, 4)));
        assert_eq!(selection_range_bounds(Some(99), 2, 5), Some((2, 4)));
    }
}
