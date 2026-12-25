use super::{ContextMenuState, WorkspaceView, is_browsable_dir};
use crate::model::{FileEntry, ViewMode};
use gpui::{
    Bounds, ClickEvent, Context, Modifiers, MouseDownEvent, MouseMoveEvent, Pixels, Point, Window,
    point, px,
};
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

pub(super) const MARQUEE_DRAG_THRESHOLD: f32 = 4.0;
const MARQUEE_AUTO_SCROLL_EDGE: f32 = 36.0;
const MARQUEE_AUTO_SCROLL_MAX_STEP: f32 = 18.0;
const LIST_ROW_HEIGHT: f32 = 34.0;
const GRID_ROW_HEIGHT: f32 = 128.0;
const GRID_PAD_X: f32 = 12.0;
const GRID_PAD_Y: f32 = 6.0;
const GRID_CELL_W: f32 = 118.0;
const GRID_CELL_H: f32 = 116.0;
const GRID_GAP_X: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarqueeModifier {
    Replace,
    Toggle,
    Add,
}

impl MarqueeModifier {
    pub(super) fn from_modifiers(mods: Modifiers) -> Self {
        if mods.platform {
            Self::Toggle
        } else if mods.shift {
            Self::Add
        } else {
            Self::Replace
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct MarqueeState {
    pub view_mode: ViewMode,
    pub start_content: (f32, f32),
    pub current_window: Point<Pixels>,
    pub current_content: (f32, f32),
    pub active: bool,
    pub modifier: MarqueeModifier,
    pub initial_selected: HashSet<PathBuf>,
    pub viewport_bounds: Bounds<Pixels>,
    pub row_height: f32,
    pub grid_cols: usize,
    pub started_on_entry: bool,
}

pub(super) fn marquee_rect(start: (f32, f32), current: (f32, f32)) -> (f32, f32, f32, f32) {
    (
        start.0.min(current.0),
        start.1.min(current.1),
        start.0.max(current.0),
        start.1.max(current.1),
    )
}

pub(super) fn marquee_list_hit_indices(
    rect: (f32, f32, f32, f32),
    item_count: usize,
    row_height: f32,
) -> Range<usize> {
    if item_count == 0 || row_height <= 0.0 {
        return 0..0;
    }
    let (_, top, _, bottom) = rect;
    if bottom <= 0.0 {
        return 0..0;
    }
    let start = (top.max(0.0) / row_height).floor() as usize;
    if start >= item_count {
        return 0..0;
    }
    let end = (bottom / row_height).ceil() as usize;
    let end = end.clamp(start, item_count);
    start..end
}

pub(super) fn marquee_grid_hit_indices(
    rect: (f32, f32, f32, f32),
    item_count: usize,
    cols: usize,
    row_height: f32,
) -> Vec<usize> {
    if item_count == 0 || cols == 0 || row_height <= 0.0 {
        return Vec::new();
    }
    let (left, top, right, bottom) = rect;
    let row_count = item_count.div_ceil(cols);
    let r_lo = (top.max(0.0) / row_height).floor() as usize;
    let r_hi = ((bottom.max(0.0) / row_height).floor() as usize).min(row_count.saturating_sub(1));
    if r_lo >= row_count || bottom <= 0.0 {
        return Vec::new();
    }
    let cell_stride_x = GRID_CELL_W + GRID_GAP_X;
    let mut hits = Vec::new();
    for row in r_lo..=r_hi {
        let cell_top = row as f32 * row_height + GRID_PAD_Y;
        let cell_bottom = cell_top + GRID_CELL_H;
        if cell_bottom <= top || cell_top >= bottom {
            continue;
        }
        for col in 0..cols {
            let idx = row * cols + col;
            if idx >= item_count {
                break;
            }
            let cell_left = GRID_PAD_X + col as f32 * cell_stride_x;
            let cell_right = cell_left + GRID_CELL_W;
            if cell_right > left && cell_left < right {
                hits.push(idx);
            }
        }
    }
    hits
}

pub(super) fn apply_marquee_selection(
    initial: &HashSet<PathBuf>,
    hits: Vec<PathBuf>,
    modifier: MarqueeModifier,
) -> HashSet<PathBuf> {
    match modifier {
        MarqueeModifier::Replace => hits.into_iter().collect(),
        MarqueeModifier::Add => {
            let mut next = initial.clone();
            next.extend(hits);
            next
        }
        MarqueeModifier::Toggle => {
            let mut next = initial.clone();
            for p in hits {
                if !next.remove(&p) {
                    next.insert(p);
                }
            }
            next
        }
    }
}

pub(super) fn compute_marquee_auto_scroll_delta(mouse_y: f32, vp_top: f32, vp_bottom: f32) -> f32 {
    if vp_bottom <= vp_top {
        return 0.0;
    }
    if mouse_y < vp_top + MARQUEE_AUTO_SCROLL_EDGE {
        let ratio = ((vp_top + MARQUEE_AUTO_SCROLL_EDGE - mouse_y) / MARQUEE_AUTO_SCROLL_EDGE)
            .clamp(0.0, 1.5);
        -(ratio * MARQUEE_AUTO_SCROLL_MAX_STEP).min(MARQUEE_AUTO_SCROLL_MAX_STEP)
    } else if mouse_y > vp_bottom - MARQUEE_AUTO_SCROLL_EDGE {
        let ratio = ((mouse_y - (vp_bottom - MARQUEE_AUTO_SCROLL_EDGE)) / MARQUEE_AUTO_SCROLL_EDGE)
            .clamp(0.0, 1.5);
        (ratio * MARQUEE_AUTO_SCROLL_MAX_STEP).min(MARQUEE_AUTO_SCROLL_MAX_STEP)
    } else {
        0.0
    }
}

pub(super) fn marquee_viewport_rect(
    start_content: (f32, f32),
    current_content: (f32, f32),
    scroll_top: f32,
    vp_width: f32,
    vp_height: f32,
) -> Option<(f32, f32, f32, f32)> {
    let (left, top, right, bottom) = marquee_rect(start_content, current_content);
    let x1 = left.clamp(0.0, vp_width);
    let x2 = right.clamp(0.0, vp_width);
    let y1 = (top - scroll_top).clamp(0.0, vp_height);
    let y2 = (bottom - scroll_top).clamp(0.0, vp_height);
    if x2 <= x1 && y2 <= y1 {
        return None;
    }
    Some((x1, y1, (x2 - x1).max(1.0), (y2 - y1).max(1.0)))
}

pub(super) fn can_open_directory_context_menu(
    is_directory_tab: bool,
    has_search_results: bool,
    has_load_error: bool,
) -> bool {
    is_directory_tab && !has_search_results && !has_load_error
}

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

    pub(crate) fn selected_paths(&self) -> Vec<PathBuf> {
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
        if self.suppress_next_click {
            self.suppress_next_click = false;
            return;
        }
        if self.renaming_path.as_ref() == Some(&path) {
            return;
        }
        self.context_menu = None;
        self.renaming_path = None;
        window.focus(&self.focus_handle, cx);
        let mods = ev.modifiers();

        if mods.shift {
            self.select_index(idx, false, true, cx);
        } else if mods.platform {
            self.select_index(idx, true, false, cx);
        } else if ev.click_count() >= 2 {
            self.navigate_to(path, false, cx);
        } else {
            self.select_index(idx, false, false, cx);
        }
    }

    pub(super) fn cancel_marquee(&mut self) {
        self.marquee = None;
        self.marquee_autoscroll_running = false;
        self.marquee_scroll_gen = self.marquee_scroll_gen.wrapping_add(1);
    }

    fn active_scroll_handle(&self, view_mode: ViewMode) -> &gpui::UniformListScrollHandle {
        match view_mode {
            ViewMode::List => &self.list_scroll,
            ViewMode::Grid => &self.grid_scroll,
        }
    }

    fn scroll_metrics(&self, view_mode: ViewMode) -> Option<(Bounds<Pixels>, f32, f32, f32)> {
        let state = self.active_scroll_handle(view_mode).0.borrow();
        let bounds = state.base_handle.bounds();
        if f32::from(bounds.size.width) <= 0.0 || f32::from(bounds.size.height) <= 0.0 {
            return None;
        }
        let scroll_top = (-f32::from(state.base_handle.offset().y)).max(0.0);
        let max_scroll = f32::from(state.base_handle.max_offset().y).max(0.0);
        // UniformListScrollState::last_item_size.item 记录的是视口尺寸而非单行行高，
        // 此处与 render_list_view (31 + 1.5*2) / render_grid_view (116 + 6*2) 固定行高保持一致
        let row_height = match view_mode {
            ViewMode::List => LIST_ROW_HEIGHT,
            ViewMode::Grid => GRID_ROW_HEIGHT,
        };
        Some((bounds, scroll_top, max_scroll, row_height))
    }

    pub(super) fn handle_file_area_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_drag_handle = std::mem::take(&mut self.pointer_on_drag_handle);
        let on_entry = std::mem::take(&mut self.pointer_on_entry);
        self.suppress_next_click = false;

        if self.renaming_path.is_some() {
            return;
        }
        if on_drag_handle {
            return;
        }
        let view_mode = self.tab_bar.active().view_mode;
        if self.tab_bar.active().is_builtin_page() && self.search.results.is_none() {
            return;
        }
        let Some((bounds, scroll_top, _, row_height)) = self.scroll_metrics(view_mode) else {
            return;
        };

        self.context_menu = None;
        window.focus(&self.focus_handle, cx);

        let start_x = f32::from(ev.position.x - bounds.left());
        let start_y = f32::from(ev.position.y - bounds.top()) + scroll_top;
        self.marquee = Some(MarqueeState {
            view_mode,
            start_content: (start_x, start_y),
            current_window: ev.position,
            current_content: (start_x, start_y),
            active: false,
            modifier: MarqueeModifier::from_modifiers(ev.modifiers),
            initial_selected: self.tab_bar.active().selected.clone(),
            viewport_bounds: bounds,
            row_height,
            grid_cols: self.last_grid_cols.max(1),
            started_on_entry: on_entry,
        });
    }

    pub(super) fn handle_marquee_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(view_mode) = self.marquee.as_ref().map(|m| m.view_mode) else {
            return;
        };
        if !ev.dragging() {
            self.finish_marquee(cx);
            return;
        }
        let Some((bounds, scroll_top, _, row_height)) = self.scroll_metrics(view_mode) else {
            return;
        };

        let cur_x =
            f32::from(ev.position.x - bounds.left()).clamp(0.0, f32::from(bounds.size.width));
        let cur_y = (f32::from(ev.position.y - bounds.top()) + scroll_top).max(0.0);

        let mut became_active = false;
        if let Some(m) = &mut self.marquee {
            m.viewport_bounds = bounds;
            m.row_height = row_height;
            m.grid_cols = self.last_grid_cols.max(1);
            m.current_window = ev.position;
            m.current_content = (cur_x, cur_y);
            if !m.active
                && ((cur_x - m.start_content.0).abs() > MARQUEE_DRAG_THRESHOLD
                    || (cur_y - m.start_content.1).abs() > MARQUEE_DRAG_THRESHOLD)
            {
                m.active = true;
                became_active = true;
            }
        }

        if self.marquee.as_ref().is_some_and(|m| m.active) {
            self.recompute_marquee_selection();
            if became_active
                || compute_marquee_auto_scroll_delta(
                    f32::from(ev.position.y),
                    f32::from(bounds.top()),
                    f32::from(bounds.bottom()),
                ) != 0.0
            {
                self.ensure_marquee_autoscroll(cx);
            }
            cx.notify();
        }
    }

    pub(super) fn finish_marquee(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.marquee.take() else {
            return;
        };
        self.marquee_autoscroll_running = false;
        self.marquee_scroll_gen = self.marquee_scroll_gen.wrapping_add(1);
        if m.active {
            self.suppress_next_click = true;
            let entity = cx.entity().clone();
            cx.defer(move |cx| {
                entity.update(cx, |this, _| {
                    this.suppress_next_click = false;
                });
            });
            cx.notify();
        } else if !m.started_on_entry
            && m.modifier == MarqueeModifier::Replace
            && !self.tab_bar.active().selected.is_empty()
        {
            self.tab_bar.active_mut().clear_selection();
            cx.notify();
        }
    }

    fn recompute_marquee_selection(&mut self) {
        let Some(m) = self.marquee.as_ref() else {
            return;
        };
        let rect = marquee_rect(m.start_content, m.current_content);
        let item_count = self.visible_len();
        let hit_paths: Vec<PathBuf> = match m.view_mode {
            ViewMode::List => {
                let range = marquee_list_hit_indices(rect, item_count, m.row_height);
                if range.is_empty() {
                    Vec::new()
                } else {
                    self.visible_paths_in_range(range.start, range.end - 1)
                }
            }
            ViewMode::Grid => marquee_grid_hit_indices(rect, item_count, m.grid_cols, m.row_height)
                .into_iter()
                .filter_map(|idx| self.visible_path_at(idx))
                .collect(),
        };
        let next = apply_marquee_selection(&m.initial_selected, hit_paths, m.modifier);
        let tab = self.tab_bar.active_mut();
        tab.selected = next;
    }

    fn ensure_marquee_autoscroll(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.marquee.as_ref() else {
            return;
        };
        if !m.active {
            return;
        }
        let delta = compute_marquee_auto_scroll_delta(
            f32::from(m.current_window.y),
            f32::from(m.viewport_bounds.top()),
            f32::from(m.viewport_bounds.bottom()),
        );
        if delta == 0.0 || self.marquee_autoscroll_running {
            return;
        }
        self.marquee_autoscroll_running = true;
        self.marquee_scroll_gen = self.marquee_scroll_gen.wrapping_add(1);
        let scroll_gen = self.marquee_scroll_gen;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.marquee_scroll_gen != scroll_gen {
                            return false;
                        }
                        let Some((view_mode, mouse_y)) = this
                            .marquee
                            .as_ref()
                            .filter(|m| m.active)
                            .map(|m| (m.view_mode, f32::from(m.current_window.y)))
                        else {
                            return false;
                        };
                        let Some((bounds, scroll_top, max_scroll, row_height)) =
                            this.scroll_metrics(view_mode)
                        else {
                            return false;
                        };
                        let delta = compute_marquee_auto_scroll_delta(
                            mouse_y,
                            f32::from(bounds.top()),
                            f32::from(bounds.bottom()),
                        );
                        if delta == 0.0 {
                            return false;
                        }
                        let next_scroll = (scroll_top + delta).clamp(0.0, max_scroll);
                        if (next_scroll - scroll_top).abs() < 0.1 {
                            return false;
                        }
                        {
                            let state = this.active_scroll_handle(view_mode).0.borrow();
                            let cur_offset = state.base_handle.offset();
                            state
                                .base_handle
                                .set_offset(point(cur_offset.x, px(-next_scroll)));
                        }
                        if let Some(m) = &mut this.marquee {
                            m.viewport_bounds = bounds;
                            m.row_height = row_height;
                            m.current_content.1 =
                                (mouse_y - f32::from(bounds.top()) + next_scroll).max(0.0);
                        }
                        this.recompute_marquee_selection();
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    let _ = this.update(cx, |this, _| {
                        if this.marquee_scroll_gen == scroll_gen {
                            this.marquee_autoscroll_running = false;
                        }
                    });
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn active_marquee_overlay_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let m = self.marquee.as_ref().filter(|m| m.active)?;
        let (bounds, scroll_top, _, _) = self.scroll_metrics(m.view_mode)?;
        marquee_viewport_rect(
            m.start_content,
            m.current_content,
            scroll_top,
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        )
    }

    pub(super) fn can_open_directory_context_menu(&self) -> bool {
        can_open_directory_context_menu(
            self.tab_bar.active().is_directory_tab(),
            self.search.results.is_some(),
            self.load_error.is_some(),
        )
    }

    pub(super) fn handle_directory_right_click(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_open_directory_context_menu() {
            return;
        }
        self.renaming_path = None;
        window.focus(&self.focus_handle, cx);
        let dir = self.tab_bar.active().current_dir().clone();
        self.context_menu = Some(ContextMenuState::Directory {
            dir,
            position: ev.position,
        });
        cx.notify();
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
    fn can_open_directory_context_menu_requires_loaded_directory_without_search() {
        assert!(can_open_directory_context_menu(true, false, false));
        assert!(!can_open_directory_context_menu(false, false, false));
        assert!(!can_open_directory_context_menu(true, true, false));
        assert!(!can_open_directory_context_menu(true, false, true));
        assert!(!can_open_directory_context_menu(false, true, true));
    }

    #[test]
    fn selection_range_bounds_orders_and_clamps_anchor() {
        assert_eq!(selection_range_bounds(None, 0, 0), None);
        assert_eq!(selection_range_bounds(None, 5, 5), None);
        assert_eq!(selection_range_bounds(Some(1), 4, 5), Some((1, 4)));
        assert_eq!(selection_range_bounds(Some(4), 1, 5), Some((1, 4)));
        assert_eq!(selection_range_bounds(Some(99), 2, 5), Some((2, 4)));
    }

    #[test]
    fn marquee_list_hits_cover_scrolled_and_reversed_ranges() {
        let rect = marquee_rect((300.0, 120.0), (100.0, 40.0));
        assert_eq!(rect, (100.0, 40.0, 300.0, 120.0));
        // row_height = 34.0: row 1 is [34, 68), row 2 is [68, 102), row 3 is [102, 136)
        assert_eq!(marquee_list_hit_indices(rect, 10, 34.0), 1..4);
        assert_eq!(
            marquee_list_hit_indices((0.0, 500.0, 100.0, 600.0), 5, 34.0),
            0..0
        );
        assert_eq!(
            marquee_list_hit_indices((0.0, 0.0, 100.0, 1000.0), 5, 34.0),
            0..5
        );
    }

    #[test]
    fn marquee_grid_hits_intersect_2d_cards_and_ignore_gaps() {
        // 3 cols, row_height = 128.0:
        // col 0: x [12, 130), col 1: x [138, 256), col 2: x [264, 382)
        // row 0: y [6, 122), row 1: y [134, 250)
        // Drag purely in the horizontal gap between col 0 and col 1:
        assert!(marquee_grid_hit_indices((131.0, 10.0, 137.0, 200.0), 6, 3, 128.0).is_empty());
        // Drag covering col 1..2 across rows 0..1:
        assert_eq!(
            marquee_grid_hit_indices((150.0, 20.0, 300.0, 150.0), 6, 3, 128.0),
            vec![1, 2, 4, 5]
        );
        // Last row partially filled (5 items => row 1 only has col 0 and 1):
        assert_eq!(
            marquee_grid_hit_indices((150.0, 20.0, 300.0, 150.0), 5, 3, 128.0),
            vec![1, 2, 4]
        );
    }

    #[test]
    fn apply_marquee_selection_handles_replace_add_and_toggle() {
        let initial: HashSet<PathBuf> = [PathBuf::from("/a"), PathBuf::from("/b")]
            .into_iter()
            .collect();
        let hits = vec![PathBuf::from("/b"), PathBuf::from("/c")];

        let replaced = apply_marquee_selection(&initial, hits.clone(), MarqueeModifier::Replace);
        assert_eq!(replaced.len(), 2);
        assert!(replaced.contains(&PathBuf::from("/b")));
        assert!(replaced.contains(&PathBuf::from("/c")));

        let added = apply_marquee_selection(&initial, hits.clone(), MarqueeModifier::Add);
        assert_eq!(added.len(), 3);

        let toggled = apply_marquee_selection(&initial, hits, MarqueeModifier::Toggle);
        assert_eq!(toggled.len(), 2);
        assert!(toggled.contains(&PathBuf::from("/a")));
        assert!(toggled.contains(&PathBuf::from("/c")));
        assert!(!toggled.contains(&PathBuf::from("/b")));
    }

    #[test]
    fn compute_marquee_auto_scroll_delta_respects_edges_and_deadzone() {
        assert_eq!(compute_marquee_auto_scroll_delta(200.0, 100.0, 500.0), 0.0);
        assert!(compute_marquee_auto_scroll_delta(110.0, 100.0, 500.0) < 0.0);
        assert!(compute_marquee_auto_scroll_delta(490.0, 100.0, 500.0) > 0.0);
        assert_eq!(
            compute_marquee_auto_scroll_delta(0.0, 100.0, 500.0),
            -MARQUEE_AUTO_SCROLL_MAX_STEP
        );
        assert_eq!(
            compute_marquee_auto_scroll_delta(900.0, 100.0, 500.0),
            MARQUEE_AUTO_SCROLL_MAX_STEP
        );
    }

    #[test]
    fn marquee_viewport_rect_clips_to_viewport_with_scroll_offset() {
        let rect = marquee_viewport_rect((50.0, 20.0), (200.0, 350.0), 100.0, 400.0, 200.0);
        // top in viewport: 20 - 100 = -80 -> clamped to 0; bottom: 350 - 100 = 250 -> clamped to 200
        assert_eq!(rect, Some((50.0, 0.0, 150.0, 200.0)));
    }
}
