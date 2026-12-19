# Reveal 架构说明

本文档记录 `Reveal` 的模块分层、运行时数据流、持久化布局与演进目标，作为后续迭代与代码评审的基准参考。

## 1. 当前分层与模块职责

| 层级 | 路径 | 职责说明 | 允许依赖 |
| --- | --- | --- | --- |
| 入口装配 | `src/main.rs` | 加载配置/书签/会话、启动 `GlobalIndex`、构造 `AppServices`、注册全局菜单与快捷键、打开主窗口 | `config`, `fs`, `macos`, `search`, `ui` |
| 交互视图 | `src/ui/` | GPUI 窗口、标签栏、地址栏、书签栏、侧边栏、列表/网格渲染、内置页、浮层与快捷键分发 | `config`, `fs`, `macos`, `model`, `search` |
| 配置与持久化 | `src/config.rs` *(PR 2 拆为 `src/config/`)* | `AppConfig`、`SessionState`、`BookmarkStore`、`parse_user_path` 与原子 JSON 落盘 | `model` |
| 搜索引擎 | `src/search/` | `RVL2` 连续竞技场全局内存索引、`FSEvents` 增量同步、多核模糊匹配与当前目录穿透搜索 | `model` |
| 文件系统 | `src/fs/` | 目录枚举、重命名、新建文件夹、移入废纸篓、后台异步传输队列（冲突/取消/回滚）与目录变更监听 | `model` |
| macOS 原生桥接 | `src/macos/` | `NSWorkspace` 图标/打开、SF Symbol 渲染缓存、`NSPasteboard` 跨应用剪贴板、`qlmanage` Quick Look、TCC 跳转 | `model`（及 `gpui::RenderImage`） |
| 领域模型 | `src/model/` | `FileEntry`、排序规约、`TabBarModel` / `TabState` / `TabKind` 等纯 Rust 状态与格式化工具 | 无内部模块依赖 |

## 2. 跨窗口共享服务（`AppServices`）

应用启动时在 `src/main.rs` 创建单一 `AppServices` 并克隆注入每个窗口：
- `config: Arc<RwLock<AppConfig>>`：应用配置与全局索引根/排除规则
- `bookmarks: Arc<RwLock<BookmarkStore>>`：收藏夹数据（`bookmarks.json`）
- `index: Arc<GlobalIndex>`：百万级路径内存索引与快照管理
- `transfers: Arc<TransferEngine>`：后台文件复制/移动任务队列（按窗口订阅事件）
- `watcher: Arc<DirWatcher>`：基于 `notify` 的活动目录实时监听（按窗口注册监听路径）
- `icons: Arc<IconCache>`：Retina 图标、SF Symbol 与图片缩略图缓存
- `clipboard: Arc<FileClipboard>`：结合 `NSPasteboard` 的跨应用复制/真剪切意图管理
- `quick_look: Arc<QuickLookController>`：原生 Quick Look 预览子进程管理
- `window_sessions: Arc<RwLock<HashMap<u64, WindowSession>>>` + `app_quitting: Arc<AtomicBool>`：多窗口会话表与退出保护

## 3. 本地持久化与缓存布局

| 文件路径 | 格式 | 写入策略 | 说明 |
| --- | --- | --- | --- |
| `~/Library/Application Support/Reveal/config.json` | JSON | `tmp -> fsync -> .bak -> rename` | 索引根目录、排除规则、主题、侧边栏/书签栏显示状态 |
| `~/Library/Application Support/Reveal/session.json` | JSON | `tmp -> fsync -> .bak -> rename` | 多窗口标签页、固定状态、当前活动页与视图模式 |
| `~/Library/Application Support/Reveal/bookmarks.json` | JSON | `tmp -> fsync -> .bak -> rename` | 收藏夹书签条目、分组、排序与是否显示在书签栏 |
| `~/Library/Caches/Reveal/index.bin` | `RVL2` 二进制 | 临时文件原子替换 | 全局内存索引冷启动快照（新鲜快照跳过冷启重扫） |

## 4. 演进路线（PR 1 → PR 2 → PR 3）

当前 `model/`、`fs/`、`search/`、`macos/` 已保持清晰解耦；主要复杂度集中在 `src/config.rs`（多存储域合一）与 `src/ui/workspace.rs`（单文件 4,200+ 行且 `pages.rs` / `overlays.rs` 直接扩展 `WorkspaceView`）。按三阶段推进演进：

1. **PR 1（当前）**：固化 `AGENTS.md`、架构与验收文档、`rustfmt.toml`、`Cargo.toml [lints]`、`scripts/check.sh` 与 macOS CI。
2. **PR 2（存储域拆分）**：将 `src/config.rs` 拆为 `src/config/{mod,io,path,app_config,session,bookmarks}.rs`，通过 `mod.rs` 保持既有公开 API 零破坏。
3. **PR 3（UI 深度组件化）**：
   - 公共无状态原语抽入 `src/ui/components/`；
   - `BookmarksPage`、`SessionsPage`、`SettingsModal` 抽为独立 GPUI `Entity<T>`，自管 `TextInput` 与焦点，通过 `EventEmitter` 向上通信；
   - `src/ui/workspace.rs` 拆为 `src/ui/workspace/{mod,background,navigation,search,selection,file_ops,actions,render_chrome,render_files}.rs`。
