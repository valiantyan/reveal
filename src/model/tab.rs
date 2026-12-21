use crate::model::entry::{SortSpec, display_dir_title};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// 纯内存词法规范化路径（消除 `.` 与 `..`，零磁盘 I/O，严守 UI 线程不阻塞红线）
pub(crate) fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

pub type TabId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ViewMode {
    #[default]
    List,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SearchScope {
    #[default]
    Folder,
    Global,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedSearch {
    pub query: String,
    pub scope: SearchScope,
    pub base_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabKind {
    Directory(PathBuf),
    Search(PinnedSearch),
    Bookmarks,
    Sessions,
}

#[derive(Debug, Clone)]
pub struct TabState {
    pub id: TabId,
    pub pinned: bool,
    pub pinned_root: Option<PathBuf>,
    pub kind: TabKind,
    pub history: Vec<PathBuf>,
    pub history_index: usize,
    pub view_mode: ViewMode,
    pub sort: SortSpec,
    pub selected: HashSet<PathBuf>,
    pub focus_index: Option<usize>,
    pub anchor_index: Option<usize>,
}

impl TabState {
    pub fn new_directory(id: TabId, path: PathBuf, view_mode: ViewMode) -> Self {
        Self {
            id,
            pinned: false,
            pinned_root: None,
            kind: TabKind::Directory(path.clone()),
            history: vec![path],
            history_index: 0,
            view_mode,
            sort: SortSpec::default(),
            selected: HashSet::new(),
            focus_index: None,
            anchor_index: None,
        }
    }

    pub fn new_search(id: TabId, search: PinnedSearch, view_mode: ViewMode) -> Self {
        let base = search.base_dir.clone();
        Self {
            id,
            pinned: false,
            pinned_root: None,
            kind: TabKind::Search(search),
            history: vec![base],
            history_index: 0,
            view_mode,
            sort: SortSpec::default(),
            selected: HashSet::new(),
            focus_index: None,
            anchor_index: None,
        }
    }

    pub fn new_bookmarks(id: TabId, fallback_dir: PathBuf, view_mode: ViewMode) -> Self {
        Self {
            id,
            pinned: false,
            pinned_root: None,
            kind: TabKind::Bookmarks,
            history: vec![fallback_dir],
            history_index: 0,
            view_mode,
            sort: SortSpec::default(),
            selected: HashSet::new(),
            focus_index: None,
            anchor_index: None,
        }
    }

    pub fn new_sessions(id: TabId, fallback_dir: PathBuf, view_mode: ViewMode) -> Self {
        Self {
            id,
            pinned: false,
            pinned_root: None,
            kind: TabKind::Sessions,
            history: vec![fallback_dir],
            history_index: 0,
            view_mode,
            sort: SortSpec::default(),
            selected: HashSet::new(),
            focus_index: None,
            anchor_index: None,
        }
    }

    pub fn title(&self) -> String {
        if let Some(root) = self.pinned_root() {
            return display_dir_title(root);
        }
        match &self.kind {
            TabKind::Directory(path) => display_dir_title(path),
            TabKind::Search(s) => format!("搜: {}", s.query),
            TabKind::Bookmarks => "收藏夹".into(),
            TabKind::Sessions => "会话记录".into(),
        }
    }

    pub fn address_display(&self) -> String {
        match &self.kind {
            TabKind::Directory(path) => path.display().to_string(),
            TabKind::Search(s) => s.base_dir.display().to_string(),
            TabKind::Bookmarks => "reveal://bookmarks".into(),
            TabKind::Sessions => "reveal://sessions".into(),
        }
    }

    pub fn current_dir(&self) -> &PathBuf {
        match &self.kind {
            TabKind::Directory(path) => path,
            TabKind::Search(s) => &s.base_dir,
            TabKind::Bookmarks | TabKind::Sessions => &self.history[self.history_index],
        }
    }

    pub fn is_search_tab(&self) -> bool {
        matches!(self.kind, TabKind::Search(_))
    }

    pub fn is_bookmarks_tab(&self) -> bool {
        matches!(self.kind, TabKind::Bookmarks)
    }

    pub fn is_sessions_tab(&self) -> bool {
        matches!(self.kind, TabKind::Sessions)
    }

    pub fn is_builtin_page(&self) -> bool {
        matches!(self.kind, TabKind::Bookmarks | TabKind::Sessions)
    }

    pub fn is_directory_tab(&self) -> bool {
        matches!(self.kind, TabKind::Directory(_))
    }

    pub fn is_pinned_directory(&self) -> bool {
        self.pinned && self.pinned_root.is_some() && self.is_directory_tab()
    }

    pub fn pinned_root(&self) -> Option<&Path> {
        if self.is_pinned_directory() {
            self.pinned_root.as_deref()
        } else {
            None
        }
    }

    pub fn allows_path(&self, target: &Path) -> bool {
        let Some(root) = self.pinned_root() else {
            return true;
        };
        normalize_lexical(target).starts_with(normalize_lexical(root))
    }

    pub fn pin_at_current_dir(&mut self) {
        self.pinned = true;
        if let TabKind::Directory(dir) = &self.kind {
            let root = normalize_lexical(dir);
            self.pinned_root = Some(root.clone());
            self.history = vec![root];
            self.history_index = 0;
        } else {
            self.pinned_root = None;
        }
    }

    pub fn unpin(&mut self) {
        self.pinned = false;
        self.pinned_root = None;
    }

    /// 从持久化会话恢复固定状态（允许当前目录位于 pinned_root 内部任意子目录）
    pub fn restore_pinned(&mut self, pinned: bool, saved_root: Option<PathBuf>) {
        if !pinned {
            self.unpin();
            return;
        }
        self.pinned = true;
        if let TabKind::Directory(cur) = &self.kind {
            let cur_norm = normalize_lexical(cur);
            let root = saved_root
                .filter(|r| r.is_absolute())
                .map(|r| normalize_lexical(&r))
                .filter(|r| cur_norm.starts_with(r))
                .unwrap_or(cur_norm);
            self.pinned_root = Some(root);
        } else {
            self.pinned_root = None;
        }
    }

    pub fn navigate(&mut self, next: PathBuf) -> bool {
        if !self.allows_path(&next) {
            return false;
        }
        if let TabKind::Directory(cur) = &self.kind
            && *cur == next
        {
            return true;
        }
        // 从书签页/会话页/搜索页回到与当前历史节点相同的目录时不压入重复历史记录
        if self.history.get(self.history_index) != Some(&next) {
            self.history.truncate(self.history_index + 1);
            self.history.push(next.clone());
            self.history_index = self.history.len() - 1;
        }
        self.kind = TabKind::Directory(next);
        self.clear_selection();
        true
    }

    pub fn can_go_up(&self) -> bool {
        if !self.is_directory_tab() {
            return false;
        }
        self.current_dir()
            .parent()
            .is_some_and(|parent| self.allows_path(parent))
    }

    pub fn can_go_back(&self) -> bool {
        self.history_index > 0
            && self
                .history
                .get(self.history_index - 1)
                .is_some_and(|p| self.allows_path(p))
    }

    pub fn can_go_forward(&self) -> bool {
        self.history_index + 1 < self.history.len()
            && self
                .history
                .get(self.history_index + 1)
                .is_some_and(|p| self.allows_path(p))
    }

    pub fn go_back(&mut self) -> bool {
        if !self.can_go_back() {
            return false;
        }
        self.history_index -= 1;
        let path = self.history[self.history_index].clone();
        self.kind = TabKind::Directory(path);
        self.clear_selection();
        true
    }

    pub fn go_forward(&mut self) -> bool {
        if !self.can_go_forward() {
            return false;
        }
        self.history_index += 1;
        let path = self.history[self.history_index].clone();
        self.kind = TabKind::Directory(path);
        self.clear_selection();
        true
    }

    pub fn go_up(&mut self) -> bool {
        if !self.can_go_up() {
            return false;
        }
        let Some(parent) = self.current_dir().parent().map(PathBuf::from) else {
            return false;
        };
        self.navigate(parent)
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.focus_index = None;
        self.anchor_index = None;
    }
}

#[derive(Debug, Clone)]
pub struct TabBarModel {
    pub tabs: Vec<TabState>,
    pub active_id: TabId,
    pub closed_stack: Vec<TabState>,
    next_id: TabId,
}

impl TabBarModel {
    pub fn new(initial_dir: PathBuf, default_view: ViewMode) -> Self {
        let first = TabState::new_directory(1, initial_dir, default_view);
        Self {
            tabs: vec![first],
            active_id: 1,
            closed_stack: Vec::new(),
            next_id: 2,
        }
    }

    pub fn from_restored(mut tabs: Vec<TabState>, active_index: usize) -> Option<Self> {
        if tabs.is_empty() {
            return None;
        }
        let mut next_id = 1;
        for tab in &mut tabs {
            tab.id = next_id;
            next_id += 1;
        }
        let mut model = Self {
            active_id: tabs[active_index.min(tabs.len() - 1)].id,
            tabs,
            closed_stack: Vec::new(),
            next_id,
        };
        model.normalize_pin_order();
        Some(model)
    }

    pub fn active(&self) -> &TabState {
        self.tabs
            .iter()
            .find(|t| t.id == self.active_id)
            .unwrap_or(&self.tabs[0])
    }

    pub fn active_mut(&mut self) -> &mut TabState {
        let id = self.active_id;
        if let Some(idx) = self.tabs.iter().position(|t| t.id == id) {
            &mut self.tabs[idx]
        } else {
            &mut self.tabs[0]
        }
    }

    pub fn active_index(&self) -> usize {
        self.tabs
            .iter()
            .position(|t| t.id == self.active_id)
            .unwrap_or(0)
    }

    pub fn open_directory_tab(
        &mut self,
        path: PathBuf,
        view_mode: ViewMode,
        activate: bool,
    ) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        let tab = TabState::new_directory(id, path, view_mode);
        let insert_at = self.active_index() + 1;
        let pinned_end = self.pinned_count();
        let pos = insert_at.max(pinned_end).min(self.tabs.len());
        self.tabs.insert(pos, tab);
        if activate {
            self.active_id = id;
        }
        id
    }

    pub fn open_search_tab(&mut self, search: PinnedSearch, view_mode: ViewMode) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        let tab = TabState::new_search(id, search, view_mode);
        let pos = (self.active_index() + 1)
            .max(self.pinned_count())
            .min(self.tabs.len());
        self.tabs.insert(pos, tab);
        self.active_id = id;
        id
    }

    /// 打开或激活内置「收藏夹书签页」（避免重复打开多个书签管理标签）
    pub fn open_or_activate_bookmarks(
        &mut self,
        fallback_dir: PathBuf,
        view_mode: ViewMode,
    ) -> TabId {
        if let Some(existing) = self.tabs.iter().find(|t| t.is_bookmarks_tab()) {
            let id = existing.id;
            self.active_id = id;
            return id;
        }
        let id = self.next_id;
        self.next_id += 1;
        let tab = TabState::new_bookmarks(id, fallback_dir, view_mode);
        let pos = (self.active_index() + 1)
            .max(self.pinned_count())
            .min(self.tabs.len());
        self.tabs.insert(pos, tab);
        self.active_id = id;
        id
    }

    /// 打开或激活内置「会话记录管理页」
    pub fn open_or_activate_sessions(
        &mut self,
        fallback_dir: PathBuf,
        view_mode: ViewMode,
    ) -> TabId {
        if let Some(existing) = self.tabs.iter().find(|t| t.is_sessions_tab()) {
            let id = existing.id;
            self.active_id = id;
            return id;
        }
        let id = self.next_id;
        self.next_id += 1;
        let tab = TabState::new_sessions(id, fallback_dir, view_mode);
        let pos = (self.active_index() + 1)
            .max(self.pinned_count())
            .min(self.tabs.len());
        self.tabs.insert(pos, tab);
        self.active_id = id;
        id
    }

    /// 在会话管理页中修改指定标签页路径（固定标签页受保护禁止修改）
    pub fn update_tab_path(&mut self, id: TabId, path: PathBuf) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if tab.pinned {
            return false;
        }
        tab.navigate(path)
    }

    /// 在同组内（固定组/普通组）按偏移移动标签顺序
    pub fn move_tab_by_offset(&mut self, id: TabId, delta: isize) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let target = idx as isize + delta;
        if target < 0 || target as usize >= self.tabs.len() {
            return false;
        }
        let target = target as usize;
        if self.tabs[idx].pinned != self.tabs[target].pinned {
            return false;
        }
        self.tabs.swap(idx, target);
        true
    }

    pub fn duplicate_tab(&mut self, id: TabId) -> Option<TabId> {
        let idx = self.tabs.iter().position(|t| t.id == id)?;
        let mut cloned = self.tabs[idx].clone();
        let new_id = self.next_id;
        self.next_id += 1;
        cloned.id = new_id;
        cloned.pinned = false;
        cloned.pinned_root = None;
        let pos = (idx + 1).max(self.pinned_count()).min(self.tabs.len());
        self.tabs.insert(pos, cloned);
        self.active_id = new_id;
        Some(new_id)
    }

    /// 关闭标签页。Pinned 标签受 Cmd+W 保护（force=false 时不关闭）。
    /// 返回 false 表示只剩最后一个标签或受保护未关闭。
    pub fn close_tab(&mut self, id: TabId, force: bool) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        if self.tabs[idx].pinned && !force {
            return false;
        }
        let removed = self.tabs.remove(idx);
        self.closed_stack.push(removed);
        if self.closed_stack.len() > 50 {
            self.closed_stack.remove(0);
        }
        if self.active_id == id {
            let next_idx = idx.min(self.tabs.len() - 1);
            self.active_id = self.tabs[next_idx].id;
        }
        true
    }

    pub fn close_other_tabs(&mut self, keep_id: TabId) {
        let mut removed = Vec::new();
        self.tabs.retain(|t| {
            if t.id == keep_id || t.pinned {
                true
            } else {
                removed.push(t.clone());
                false
            }
        });
        self.closed_stack.extend(removed);
        self.active_id = keep_id;
    }

    pub fn close_tabs_to_right(&mut self, id: TabId) {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let mut i = idx + 1;
        while i < self.tabs.len() {
            if self.tabs[i].pinned {
                i += 1;
            } else {
                let removed = self.tabs.remove(i);
                self.closed_stack.push(removed);
            }
        }
        if !self.tabs.iter().any(|t| t.id == self.active_id) {
            self.active_id = id;
        }
    }

    pub fn reopen_closed_tab(&mut self) -> Option<TabId> {
        let mut tab = self.closed_stack.pop()?;
        let id = self.next_id;
        self.next_id += 1;
        tab.id = id;
        tab.pinned = false;
        tab.pinned_root = None;
        self.tabs.push(tab);
        self.active_id = id;
        Some(id)
    }

    pub fn toggle_pin(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            if tab.pinned {
                tab.unpin();
            } else {
                tab.pin_at_current_dir();
            }
            self.normalize_pin_order();
        }
    }

    /// 拖拽重排（保持固定标签组在左、普通标签组在右）
    pub fn move_tab(&mut self, from_id: TabId, to_id: TabId) {
        if from_id == to_id {
            return;
        }
        let Some(from_idx) = self.tabs.iter().position(|t| t.id == from_id) else {
            return;
        };
        let Some(to_idx) = self.tabs.iter().position(|t| t.id == to_id) else {
            return;
        };
        if self.tabs[from_idx].pinned != self.tabs[to_idx].pinned {
            return;
        }
        let tab = self.tabs.remove(from_idx);
        let insert_idx = self
            .tabs
            .iter()
            .position(|t| t.id == to_id)
            .unwrap_or(self.tabs.len());
        let final_idx = if from_idx < to_idx {
            (insert_idx + 1).min(self.tabs.len())
        } else {
            insert_idx
        };
        self.tabs.insert(final_idx, tab);
    }

    pub fn activate(&mut self, id: TabId) {
        if self.tabs.iter().any(|t| t.id == id) {
            self.active_id = id;
        }
    }

    pub fn activate_slot(&mut self, slot_1_based: usize) {
        if slot_1_based == 0 || self.tabs.is_empty() {
            return;
        }
        let idx = if slot_1_based == 9 {
            self.tabs.len() - 1
        } else {
            (slot_1_based - 1).min(self.tabs.len() - 1)
        };
        self.active_id = self.tabs[idx].id;
    }

    pub fn activate_next(&mut self) {
        let next = (self.active_index() + 1) % self.tabs.len();
        self.active_id = self.tabs[next].id;
    }

    pub fn activate_prev(&mut self) {
        let prev = (self.active_index() + self.tabs.len() - 1) % self.tabs.len();
        self.active_id = self.tabs[prev].id;
    }

    pub fn pinned_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.pinned).count()
    }

    fn normalize_pin_order(&mut self) {
        let mut pinned = Vec::new();
        let mut normal = Vec::new();
        for t in self.tabs.drain(..) {
            if t.pinned {
                pinned.push(t);
            } else {
                normal.push(t);
            }
        }
        self.tabs.extend(pinned);
        self.tabs.extend(normal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_history_back_forward_and_truncate() {
        let mut tab = TabState::new_directory(1, PathBuf::from("/a"), ViewMode::List);
        tab.navigate(PathBuf::from("/a/b"));
        tab.navigate(PathBuf::from("/a/b/c"));
        assert!(tab.go_back());
        assert_eq!(tab.current_dir(), &PathBuf::from("/a/b"));
        assert!(tab.can_go_forward());

        // 从中间节点导航到新目录会截断 forward 栈
        tab.navigate(PathBuf::from("/a/d"));
        assert!(!tab.can_go_forward());
        assert!(tab.go_back());
        assert_eq!(tab.current_dir(), &PathBuf::from("/a/b"));
        assert!(tab.go_forward());
        assert_eq!(tab.current_dir(), &PathBuf::from("/a/d"));
    }

    #[test]
    fn pin_protection_and_reopen_closed_tab() {
        let mut bar = TabBarModel::new(PathBuf::from("/home"), ViewMode::List);
        let t1 = bar.active_id;
        let t2 = bar.open_directory_tab(PathBuf::from("/tmp"), ViewMode::List, true);
        let t3 = bar.open_directory_tab(PathBuf::from("/var"), ViewMode::List, true);

        // Pin t2 后自动挪到最左侧且受 Cmd+W 保护
        bar.toggle_pin(t2);
        assert_eq!(bar.tabs[0].id, t2);
        assert!(!bar.close_tab(t2, false));

        // 关闭 t3 后可以恢复
        assert!(bar.close_tab(t3, false));
        assert_eq!(bar.tabs.len(), 2);
        let reopened = bar.reopen_closed_tab().unwrap();
        assert_eq!(bar.active_id, reopened);
        assert_eq!(bar.active().current_dir(), &PathBuf::from("/var"));

        // 拖拽重排普通标签
        bar.move_tab(reopened, t1);
        assert_eq!(bar.tabs[1].id, reopened);

        // 内置页签复用与同组调序
        let bm1 = bar.open_or_activate_bookmarks(PathBuf::from("/home"), ViewMode::List);
        let bm2 = bar.open_or_activate_bookmarks(PathBuf::from("/home"), ViewMode::List);
        assert_eq!(bm1, bm2);
        assert_eq!(bar.active().address_display(), "reveal://bookmarks");
        // 从书签页跳回 fallback_dir 不会压入重复历史导致后退按钮误亮
        bar.active_mut().navigate(PathBuf::from("/home"));
        assert!(!bar.active().can_go_back());
        assert_eq!(bar.active().history.len(), 1);
        assert!(bar.update_tab_path(t1, PathBuf::from("/etc")));
        assert_eq!(
            bar.tabs.iter().find(|t| t.id == t1).unwrap().current_dir(),
            &PathBuf::from("/etc")
        );
        // 不能把普通标签跨组移到固定标签位置
        assert!(!bar.move_tab_by_offset(reopened, -1));
    }

    #[test]
    fn pinned_directory_sandbox_guards_navigation_history_and_title() {
        let mut bar = TabBarModel::new(PathBuf::from("/Users/test/Desktop"), ViewMode::List);
        let id = bar.active_id;
        assert!(
            bar.active_mut()
                .navigate(PathBuf::from("/Users/test/Desktop/project"))
        );
        assert!(bar.active().can_go_back());

        // 开启图钉：记录根目录、截断外部历史，后退与上级均禁用
        bar.toggle_pin(id);
        let tab = bar.active();
        assert!(tab.is_pinned_directory());
        assert_eq!(
            tab.pinned_root(),
            Some(Path::new("/Users/test/Desktop/project"))
        );
        assert!(!tab.can_go_back());
        assert!(!tab.can_go_forward());
        assert!(!tab.can_go_up());
        assert_eq!(tab.title(), "project");

        // 越界路径（父目录、兄弟目录、同前缀非子目录、含 .. 穿越）均被拒绝
        assert!(!bar.active().allows_path(Path::new("/Users/test/Desktop")));
        assert!(
            !bar.active()
                .allows_path(Path::new("/Users/test/Desktop/project_2"))
        );
        assert!(
            !bar.active()
                .allows_path(Path::new("/Users/test/Desktop/project/../other"))
        );
        assert!(
            !bar.active_mut()
                .navigate(PathBuf::from("/Users/test/Desktop"))
        );
        assert!(!bar.active_mut().go_up());

        // 子目录内自由导航、后退、前进、上级，但标题始终固定为根目录名
        assert!(
            bar.active_mut()
                .navigate(PathBuf::from("/Users/test/Desktop/project/src"))
        );
        assert!(
            bar.active_mut()
                .navigate(PathBuf::from("/Users/test/Desktop/project/src/ui"))
        );
        assert_eq!(bar.active().title(), "project");
        assert!(bar.active().can_go_back());
        assert!(bar.active().can_go_up());

        assert!(bar.active_mut().go_up());
        assert_eq!(
            bar.active().current_dir(),
            &PathBuf::from("/Users/test/Desktop/project/src")
        );
        assert!(bar.active_mut().go_up());
        assert_eq!(
            bar.active().current_dir(),
            &PathBuf::from("/Users/test/Desktop/project")
        );
        // 到达根目录后不能继续向上
        assert!(!bar.active().can_go_up());
        assert!(!bar.active_mut().go_up());

        // 固定标签页拒绝会话页改路径；复制标签不继承固定锁
        assert!(!bar.update_tab_path(id, PathBuf::from("/tmp")));
        let dup = bar.duplicate_tab(id).unwrap();
        assert!(
            !bar.tabs
                .iter()
                .find(|t| t.id == dup)
                .unwrap()
                .is_pinned_directory()
        );

        // 取消图钉后解锁所有导航
        bar.activate(id);
        bar.toggle_pin(id);
        assert!(!bar.active().is_pinned_directory());
        assert!(bar.active().can_go_up());
        assert!(
            bar.active_mut()
                .navigate(PathBuf::from("/Users/test/Desktop"))
        );
    }
}
