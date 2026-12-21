<div align="center">

<img src="docs/screenshots/app-icon.png" width="136" height="136" alt="Reveal App Icon" />

# Reveal

**像浏览器一样好用的 macOS 原生文件管理器**

基于 Rust 2024 + GPUI 0.3 · 浏览器式多标签与固定目录沙箱 · 零 Spotlight 毫秒级自研搜索 · Liquid Glass

[下载最新安装包（Releases）](https://github.com/valiantyan/reveal/releases/latest) · [更新日志（CHANGELOG）](CHANGELOG.md)

</div>

---

## 为什么做 Reveal？

这个项目最初只是**地铁上的一个临时想法**。

原因很简单：**苹果电脑自带的文件管理器（Finder）实在太难用了**——平时每天高频切换几十个工程和素材目录，我想要的是**像浏览器一样顺手的文件管理器**（多标签页、图钉固定常用项目目录、常驻地址栏直接敲/贴路径、横向书签栏、退出重开自动恢复所有标签），但 Finder 的标签交互反直觉、键盘流割裂（回车居然是重命名、没有真剪切）。

更让人崩溃的是 **macOS 自带的系统搜索（Spotlight）真的很垃圾**——响应慢、经常搜不到明明存在的文件、对代码工程目录也极不友好。

于是干脆用 **Rust + GPUI 0.3（Metal GPU 原生渲染）** 从零写了一个自己顺手的替代品。目前项目核心功能已基本成型（最新 `v1.1.2`），日常主力可用。

---

## 安装与上手

### 方式一：直接下载安装包（推荐，Apple Silicon / arm64）

1. 前往 [GitHub Releases](https://github.com/valiantyan/reveal/releases/latest) 下载最新的 `Reveal-*-macos-arm64.dmg`，双击挂载后将 **Reveal.app** 拖入 **Applications（应用程序）**。
2. 当前安装包采用本地 ad-hoc 签名（未经 Apple 付费公证），首次打开若遇到 macOS Gatekeeper 提示「无法验证开发者 / 已损坏」，在终端执行一次即可：
   ```bash
   xattr -cr /Applications/Reveal.app
   ```
3. **可选权限与默认接管**：
   - 如需在侧边栏直接查看「废纸篓（`~/.Trash`）」，在「系统设置 → 隐私与安全性 → 完全磁盘访问权限」中勾选 **Reveal**；
   - 如需接管其他 App 的打开文件夹行为，可在应用右上角「设置」弹窗一键设为系统默认文件管理器。

---

## 界面展示（`v1.1.2` 实机截图）

### 深色液态玻璃 · 浏览器式多标签、绝对路径地址栏与横向书签栏
开启 macOS 底层 `WindowBackgroundAppearance::Blurred` 真实穿透模糊，搭配悬浮磨砂侧边栏、镜面渐变胶囊标签页（每个标签左侧自带一键图钉）、常驻绝对路径地址栏（内置一键复制、星标收藏、长路径水平滚动与鼠标划选）、可折叠横向书签栏，以及 60+ 常见文件类型彩色微盾与软链接角标。

![深色液态玻璃列表视图](docs/screenshots/01-dark-liquid-glass-list.png)

### 固定标签目录沙箱（图钉锁定工作区）
点击标签左侧图钉即可将当前目录锁定为独立沙箱：标签标题始终锚定根目录名、隐藏关闭按钮防误关；进入任意子目录时地址栏切换为 `🔒` 只读锁定态、越界的侧边栏与书签项自动置灰禁用、搜索范围强制锁定当前目录，重启后依然无损保留锁定边界与子目录位置，再次点击图钉一键解锁。

![固定标签目录沙箱](docs/screenshots/05-pinned-sandbox.png)

### 零 Spotlight 毫秒级自研搜索
彻底告别系统 Spotlight：当前目录模式采用多线程实时穿透扫描（支持 `ext:`、`is:dir`、`is:file`、`size:>`/`size:<` 过滤语法，下图中 `ext:rs` 仅 `1.0 ms` 返回），全局模式基于自研 `RVL3` 紧凑内存索引实现百万级路径毫秒模糊匹配，按 `⌘↵` 一键固化为独立「搜索结果 Tab」。

![零 Spotlight 毫秒级自研搜索](docs/screenshots/03-instant-search.png)

### 网格图标视图 · 液态玻璃文件卡片与实时图片缩略图
支持 Retina 双档高清采样（列表 `48px` / 网格 `128px`），常见开发、办公、媒体、压缩格式渲染为液态玻璃文件卡片与彩色扩展名胶囊，图片文件自动后台异步解码圆角缩略图。

![网格多类型图标视图](docs/screenshots/02-grid-multitype-icons.png)

### 浅色冰霜液态玻璃模式
自动跟随 macOS 深/浅外观，也可在右上角工具栏一键切换 `跟随系统 / 深色 / 浅色` 三态。

![浅色冰霜液态玻璃视图](docs/screenshots/04-light-liquid-glass.png)

### 收藏夹书签管理页（`reveal://bookmarks`）
独立持久化至 `bookmarks.json`（防断电原子写入 + `.bak` 备份），支持分组筛选、关键词搜索、自定义别名与路径、控制是否在书签栏展示、排序以及外部手改 JSON 后严格热重载。

![收藏夹书签管理页](docs/screenshots/06-bookmarks-manager.png)

### 会话记录管理页（`reveal://sessions`）
每次标签打开、关闭、跳转、固定与重排实时通过 `tmp → fsync → .bak → rename` 原子落盘至 `session.json`，断电或强退重启均可无损恢复全部窗口与固定目录沙箱；在会话管理页可直接对已记录标签执行前往、改路径（已固定标签自动保护锁定）、调序与从磁盘热重载。

![已打开文件夹会话记录管理页](docs/screenshots/07-session-manager.png)

---

## 核心特性

### 1. 像浏览器一样用文件管理器
- **多标签页与固定目录沙箱**：图钉固定后靠左停驻并锁定目录根目录范围（重置外部历史、禁用越界侧边栏/书签与全局搜索）；支持拖拽重排、溢出横向滚动、`⌘⇧T` 恢复已关闭标签、`⌘1`~`⌘9` 快捷切换。
- **常驻绝对路径地址栏**：支持 `⌘L` 或单击自动全选、鼠标拖动正向/反向划选与 `Shift+单击` 扩展选区、长路径失焦末尾优先展示、水平视口跟随光标滚动及溢出悬停完整路径浮层；直接粘贴绝对路径、`~`、带引号/转义路径按 `Enter` 立即跳转（输入文件路径则进入父目录并高亮定位）。
- **书签栏与防断电会话恢复**：横向书签栏（`⌘⇧B` 开关、`⌘D` 一键收藏）、独立书签页（`reveal://bookmarks`）与会话记录页（`reveal://sessions`），所有状态均采用原子写入防损坏。
- **高效单手浏览**：左键单击直接进入文件夹（拖拽不误触），保留前进/后退历史（`⌘[` / `⌘]`）、`⌘+单击` 新标签打开、`Shift+单击` 范围多选及右键上下文菜单。

### 2. 彻底替代 Spotlight 的毫秒级自研搜索引擎
- **`RVL3` 无损紧凑索引**：基于 `jwalk` 多线程扫描 `$HOME` 与 `/Applications`（设置弹窗可自由增删根目录与排除规则），使用目录树节点表 + 共享去重名称池 + 列式压缩落盘；遇旧版或损坏缓存自动后台重建。
- **按需加载与自动释放**：冷启动仅读取 20B 文件头，待机索引堆内存 `0 MiB`；按 `⌘⇧F` 或切至「全局」时后台预热；搜索结束后闲置满 3 分钟自动回写增量并释放堆内存，待机期间通过 macOS `FSEvents` 轻量队列实时同步文件增删改。
- **双模式实时检索**：全局查询走 `nucleo-matcher` 多核并行内存模糊匹配；当前目录模式多线程实时穿透遍历，不受全局排除列表限制（可在 `node_modules`、`target` 等目录内精确检索），输入即取消旧任务不卡顿。

### 3. 日常文件管理与 macOS 原生能力
- 列表详情视图（`uniform_list` 虚拟滚动、多列自然排序、目录置顶）+ 网格图标视图。
- 深度集成 macOS 原生能力：`NSWorkspace` 原生图标与打开/`.app` 启动、`NSPasteboard` 跨应用剪贴板互通、`qlmanage` Quick Look 预览、安全移入废纸篓、`FSEvents` 实时目录监听、后台异步复制/移动队列（支持取消、同 inode 防误删、同名冲突弹窗）。
- 完整实现 `EntityInputHandler` 输入框，原生支持 macOS 中文输入法（IME）。

---

## 实测性能数据（`v1.1.2` 最新实机复测）

基于 **Reveal v1.1.2** Release 构建（`Reveal.app` 总体积 `20 MB`，可执行文件 `18 MB`）在 **Apple M4（16 GB RAM / macOS 27.2.1 / Rust 1.100.1）** 上统一复测（压测命令：`cargo test --release -- --ignored stress_benchmark_suite --nocapture`）：

### 实机运行资源占用（`ri_phys_footprint`）

| 指标 | Reveal `v1.1.2` 实测 | 对比基线 / 说明 |
| --- | --- | --- |
| 待机物理内存（单标签冷启动 / 挂载 199.2 万路径索引闲置） | **40.1 MiB** / **50.7 MiB** | 同机 macOS 原生 Finder 待机 `347.4 MiB`（轻 **6.9× ~ 8.7×**，省内存 **85.4% ~ 88.5%**） |
| 实机 199.2 万路径磁盘索引文件（`RVL3`） | **20.61 MiB** | 实测 `1,991,555` 条路径 / `246,474` 目录；冷启动仅读 20B 头，闲置 3 分钟自动释放堆内存 |

### 100 万条 `RVL3` 全局索引与目录穿透搜索压测

| 测试场景 | 实测表现 | 说明 / 对比 |
| --- | --- | --- |
| 100 万条索引 `RVL3` 压缩快照（体积 / 写盘 / 冷加载） | **5.13 MiB** / **53.2 ms** / **41.8 ms** | 目录树节点表 + 共享名称池 + 流式压缩 |
| 100 万条索引模糊文件名搜索（`btab`，P50 / P95） | **4.24 ms** / **4.40 ms** | `235.4 QPS`（`nucleo-matcher` 多核并行分片） |
| 100 万条索引模糊 + 扩展名（`btab ext:rs`，P50 / P95） | **1.26 ms** / **1.32 ms** | `794.2 QPS` |
| 100 万条索引复合过滤（`is:file ext:png size:>100kb`，P50 / P95） | **1.12 ms** / **1.32 ms** | `851.9 QPS`（命中 `53,333` 项） |
| 100 万条索引跨目录全路径搜索（`reveal/ui/tab`，P50 / P95） | **15.40 ms** / **20.09 ms** | `61.3 QPS` |
| 指定文件夹实时穿透搜索（1,000 / 10,000 / 30,000 文件 P50） | **0.68 ms** / **3.88 ms** / **11.19 ms** | 30,000 文件（P95 `11.75 ms`）同机同目录对比原生 `find`（P50 `30.67 ms`）快 **2.7×** |

---

## 快捷键一览

| 操作 | 快捷键 |
| --- | --- |
| 进入文件夹 / 打开文件 | 文件夹单击进入 · 文件双击或 `Enter` |
| 原地重命名 | `F2` / `Shift+Enter` |
| Quick Look 原生预览 | `Space` |
| 返回上一级 / 前进后退 | `Backspace` / `⌘[` `⌘]` |
| 新建 / 关闭 / 恢复标签页 | `⌘T` / `⌘W` / `⌘⇧T` |
| 切换标签页 | `⌘1`~`⌘9` / `Ctrl+Tab` |
| 复制 / 真剪切 / 粘贴 / 强制移动粘贴 | `⌘C` / `⌘X` / `⌘V` / `⌘⌥V` |
| 移入废纸篓 / 永久删除（二次确认） | `⌘Backspace` / `⌘⌥Backspace` |
| 当前目录搜索 / 全局搜索 / 固定搜索 Tab | `⌘F` / `⌘⇧F` / `⌘↵` |
| 新建文件夹 / 隐藏文件 / 切换视图 / 侧边栏 | `⌘⇧N` / `⌘⇧.` / `⌘⇧V` / `⌘\` |
| 聚焦绝对路径地址栏 / 一键收藏当前目录 | `⌘L` / `⌘D` |
| 显示或隐藏书签栏 / 打开收藏夹页 / 打开会话记录页 | `⌘⇧B` / `⌘⌥B` / `⌘⌥S` |
| 新建窗口 / 退出应用 | `⌘N` / `⌘Q` |

---

## 从源码构建与开发

### 环境要求
- macOS 14.0+（Apple Silicon / Intel）
- Rust `1.100+`（Rust 2024 edition，`rustup update stable`）
- 仅需 macOS `CommandLineTools`（已为 `gpui_platform` 开启 `runtime_shaders` 与 `font-kit`，无需安装完整 Xcode）

### 常用命令
```bash
# 运行全量检查门禁（bash 语法 + rustfmt + clippy -D warnings + 单元测试）
./scripts/check.sh

# 运行性能压测套件（1 万 ~ 100 万索引 + 真实目录穿透搜索）
cargo test --release -- --ignored stress_benchmark_suite --nocapture

# 启动开发版
cargo run

# 一键构建并打包带原生 Dock 图标与 Bundle 签名的 Reveal.app
./scripts/bundle_macos.sh
open target/release/Reveal.app
```

> **关于废纸篓完全磁盘访问权限持久化**：`scripts/bundle_macos.sh` 会在打包时自动执行 `codesign` 绑定 `Info.plist` 与 `com.valiantyan.reveal`。若希望本地多次重编后无需在「完全磁盘访问权限」重新勾选，可在「钥匙串访问 → 证书助理 → 创建证书」创建名为 `Reveal Local Dev` 的本地代码签名证书（或通过 `REVEAL_SIGN_IDENTITY` 指定），打包脚本会自动优先使用该证书签名。
