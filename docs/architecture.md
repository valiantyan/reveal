# Reveal 架构说明

本文档记录 `Reveal` 的模块分层、UI 组件边界、运行时数据流与持久化布局，作为后续迭代与代码评审的基准参考。

## 1. 分层与模块职责

| 层级 | 路径 | 职责说明 | 允许依赖 |
| --- | --- | --- | --- |
| 入口装配 | `src/main.rs` | 加载配置/书签/会话、启动 `GlobalIndex`、构造 `AppServices`、注册全局菜单与快捷键、打开主窗口 | `config`, `fs`, `macos`, `search`, `ui` |
| 交互视图 | `src/ui/` | GPUI 窗口、独立页面/弹窗 Entity、主壳层子模块、公共原语、主题与快捷键分发 | `config`, `fs`, `macos`, `model`, `search` |
| 配置与持久化 | `src/config/` | `app_config`、`session`、`bookmarks`、`path`、`io` 原子落盘与 `.bak` 兜底恢复 | `model` |
| 搜索引擎 | `src/search/` | `RVL3` 目录树+去重名称池压缩索引、按需预热与闲置释放、`FSEvents` 增量同步、多核模糊匹配与当前目录穿透搜索 | `model` |
| 文件系统 | `src/fs/` | 目录枚举、重命名、新建文件夹、移入废纸篓、后台异步传输队列（冲突/取消/回滚）与目录变更监听 | `model` |
| macOS 原生桥接 | `src/macos/` | `NSWorkspace` 图标/打开、SF Symbol 渲染缓存、`NSPasteboard` 跨应用剪贴板、`qlmanage` Quick Look、TCC 跳转 | `model`（及 `gpui::RenderImage`） |
| 领域模型 | `src/model/` | `FileEntry`、排序规约、`TabBarModel` / `TabState` / `TabKind` 等纯 Rust 状态与格式化工具 | 无内部模块依赖 |

### 硬性架构约束
- **单向依赖 DAG**：`model` 最底层零内部依赖；`config`/`fs`/`search`/`macos` 禁止反向依赖 `ui`（`macos/icons.rs` 仅允许构造 `gpui::RenderImage` 数据对象）。
- **独立 `Entity<T>` 隔离**：新增内置页面（`reveal://*`）或包含 `Entity<TextInput>` 的模态弹窗，必须实现为独立 GPUI `Entity<T>`，自管输入框与主题同步，通过 `EventEmitter` 向上通信，禁止向 `WorkspaceView` 追加跨页面字段。
- **文件体量上限**：生产代码软上限 **600–800 行**，硬评审阈值 **1,000 行**（`src/search/index.rs` 竞技场核心含压测套件除外，仅在零额外堆分配前提下增量维护）。

## 2. `src/ui/` 组件化目录边界

`src/ui/` 采用「独立 GPUI `Entity<T>` 页面/弹窗 + 单向 `EventEmitter` 事件流 + 职责清晰的主壳层子模块」混合分层：

- **`src/ui/components/mod.rs`**：无状态基础 UI 原语（`pill_btn`、`circle_btn`、`input_box`、`badge_chip`、`sf_icon`、`sync_input_colors`）。
- **`src/ui/pages/`**：独立 GPUI `Entity<T>` 内置页，自管输入框与主题同步，禁止直接读写 `WorkspaceView` 字段：
  - `bookmarks.rs`（`BookmarksPage` + `BookmarksPageEvent`）
  - `sessions.rs`（`SessionsPage` + `SessionPageSnapshot` + `SessionsPageEvent`）
- **`src/ui/modals/`**：带输入表单的独立 GPUI `Entity<T>` 模态弹窗：
  - `settings.rs`（`SettingsModal` + `SettingsModalEvent`）
- **`src/ui/overlays.rs`**：无输入框的轻量浮层（传输进度胶囊、右键菜单、同名冲突框、永久删除确认框），渲染顺序由底到顶与 `EscapeTarget` 严格一致。
- **`src/ui/workspace/`**：主浏览壳层 `WorkspaceView` 按职责拆分为 11 个子模块：
  - `mod.rs`：`AppServices`、`WorkspaceView` 生命周期、事件订阅与顶层 `Render`
  - `background.rs`：后台事件泵、异步目录加载、FSEvents 监听与会话落盘
  - `navigation.rs`：标签页切换/固定/关闭、地址栏提交、书签/会话导航与热重载
  - `search.rs`：`SearchState`（代次/取消令牌）与双模式实时搜索编排
  - `selection.rs`：可见列表投影、多选/范围选、点击/右键与步进计算
  - `file_ops.rs`：原地重命名、文件传输提交、跨应用剪贴板与异步移入废纸篓
  - `actions.rs`：全部键盘快捷键处理器与 `EscapeTarget` 优先级决策
  - `render_chrome.rs` / `render_toolbar.rs` / `render_files.rs` / `render_icons.rs`：界面各区域渲染

## 3. 跨窗口共享服务（`AppServices`）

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

## 4. 本地持久化与缓存布局

| 文件路径 | 格式 | 写入策略 | 说明 |
| --- | --- | --- | --- |
| `~/Library/Application Support/Reveal/config.json` | JSON | `tmp -> fsync -> .bak -> rename` | 索引根目录、排除规则、主题、侧边栏/书签栏显示状态 |
| `~/Library/Application Support/Reveal/session.json` | JSON | `tmp -> fsync -> .bak -> rename` | 多窗口标签页、固定状态、当前活动页与视图模式 |
| `~/Library/Application Support/Reveal/bookmarks.json` | JSON | `tmp -> fsync -> .bak -> rename` | 收藏夹书签条目、分组、排序与是否显示在书签栏 |
| `~/Library/Caches/Reveal/index.bin` | `RVL3` 列式 deflate 二进制 | 临时文件原子替换 | 全局索引压缩快照（冷启动仅读 20B 头不驻留内存，搜索按需预热、闲置 3 分钟自动释放） |
