<div align="center">

<img src="docs/screenshots/app-icon.png" width="136" height="136" alt="Reveal App Icon" />

# Reveal

**基于 Rust + GPUI 0.3 构建的 macOS 原生液态玻璃文件管理器**

浏览器式文件夹多标签 · 零 Spotlight 毫秒级自研搜索 · Apple Liquid Glass 视觉体系

</div>

---

## 为什么做 Reveal？

macOS 原生 Finder 在日常高频使用中存在三个难以忍受的痛点：标签页交互反直觉、键盘流割裂（回车重命名而非打开、缺少真剪切），以及自带 Spotlight 搜索响应慢且难以穿透工程目录。**Reveal** 使用 **Rust + GPUI 0.3（Metal GPU 渲染）** 原生重建了 macOS 文件管理器，将浏览器的多标签效率、完全自研的毫秒级搜索引擎与苹果最新 **Liquid Glass（液态玻璃）** 界面质感融为一体。

---

## 界面展示（实机自动化测试截图）

### 深色液态玻璃 · 一键固定多标签、绝对路径地址栏与横向书签栏
开启 macOS 底层 `WindowBackgroundAppearance::Blurred` 真实穿透模糊，搭配悬浮磨砂侧边栏、镜面渐变胶囊标签页（每个标签左侧内置一键点击图钉，固定后靠左停驻并禁止误关）、常驻浏览器式绝对路径地址栏（内置复制与收藏星标）、可折叠横向书签栏，以及 60+ 常见文件类型彩色微盾与符号链接快捷角标。

![深色液态玻璃列表视图](docs/screenshots/01-dark-liquid-glass-list.png)

### 网格图标视图 · 液态玻璃文件卡片与实时图片缩略图
支持 Retina 双档高清采样（列表 `48px` / 网格 `128px`），常见开发/办公/媒体/压缩类型渲染为液态玻璃文件卡片 + 彩色扩展名胶囊，图片文件自动异步解码圆角缩略图。

![网格多类型图标视图](docs/screenshots/02-grid-multitype-icons.png)

### 零 Spotlight 毫秒级双模式搜索
内置 `ext:`、`is:dir`、`is:file`、`size:>`/`size:<` 快捷过滤语法；当前目录支持多线程实时穿透扫描（下图中 `0.9 ms` 完成递归检索并展示所在路径），全局模式支持百万级路径内存模糊匹配，按 `⌘↵` 可一键将结果固化为独立「搜索结果 Tab」。

![零 Spotlight 毫秒级搜索](docs/screenshots/03-instant-search.png)

### 浅色冰霜液态玻璃模式
自动跟随 macOS 深/浅外观，也可在工具栏一键切换 `跟随系统 / 深色 / 浅色` 三态，浅色模式下呈现清透冰霜玻璃与高对比可读排版。

![浅色冰霜液态玻璃视图](docs/screenshots/04-light-liquid-glass.png)

### 收藏夹书签管理页（`reveal://bookmarks`）
独立持久化至 `bookmarks.json`（防断电原子写入 + `.bak` 备份），支持按分组筛选、实时关键词搜索、自定义别名与路径、控制是否在顶部书签栏显示、可见列表相邻排序以及外部手工编辑后严格热重载。

![收藏夹书签管理页](docs/screenshots/06-bookmarks-manager.png)

### 已打开文件夹会话记录管理页（`reveal://sessions`）
每次标签打开/关闭/跳转/固定/重排实时通过 `tmp → fsync → .bak → rename` 原子落盘至 `session.json`，即使突然断电或 `SIGKILL` 强退重启也能无损恢复全部窗口与固定标签；在会话管理页可直接对已记录的文件夹路径执行增、删、改、切换固定与从磁盘热重载。

![已打开文件夹会话记录管理页](docs/screenshots/07-session-manager.png)

---

## 性能压测报告（Apple M4 最新实机实测）

基于独立 Release 构建（`target/release/Reveal.app`，二进制体积 `17 MB`，提交 `917be1b`）在 **Apple M4（16 GB RAM / macOS 27.2.1）** 上实测启动速度、物理内存占用（`ri_phys_footprint`）与百万级零 Spotlight 搜索性能。经 Issue #5 与 Issue #6 联合优化（`RVL2` 连续路径竞技场 + 多核并行搜索 + 增量预留余量 + 异步读盘 + 新鲜快照零重扫），100 万条目搜索提速 **6.1× ~ 13.2×**，本机 346.5 万条目全盘冷重启峰值从 **5.0 GB 降至 676.6 MB**：

![Reveal v0.1.0 性能压测报告](docs/screenshots/05-benchmark-report.png)

| 核心指标 | Reveal v0.1.0 实测 | 对比基线 / 说明 |
| --- | --- | --- |
| 热启动到首帧可见（单标签 / 10 标签恢复） | **最快 181.2 ms**（中位 `206.1 ms` / `205.9 ms`） | 全异步目录加载，零主线程读盘阻塞 |
| 待机物理内存（单标签 / 10 标签多目录） | **35.3 MB** / **35.7 MB** | 同机原生 Finder 待机 `346.0 MB`（省内存 **89.8% / 轻 9.8×**） |
| 实机 346.5 万条目全盘冷重启（稳态 / 峰值） | **676.5 MB** / **676.6 MB** | 优化前 `2.1 GB` / 峰值 `5.0 GB`，堆分配 `775 万 → 2.78 万`（减少 **279×**） |
| 100 万条索引模糊文件名搜索（P50 / P95） | **4.81 ms** / **6.92 ms** | 较优化前单线程（`33.12 ms`）提速 **6.9×** |
| 100 万条索引模糊 + 扩展名过滤（`btab ext:rs`） | **1.25 ms** / **1.31 ms** | `793.0 QPS`，较优化前（`16.56 ms`）提速 **13.2×** |
| 指定文件夹 30,000 文件实时穿透搜索（P50） | **10.69 ms** | 同目录对比 macOS 原生 `find`（`45.03 ms`）快 **4.2×** |

---

## 核心特性

### 1. 浏览器式文件夹标签页、绝对路径地址栏与收藏夹书签
- **融合透明标题栏的一键固定标签栏**：每个标签左侧内置可点击图钉按钮，点击即可固定高频文件夹并靠左停驻、隐藏 `×` 按钮（`⌘W`/中键/批量关闭均受保护，再次点击图钉取消固定）；支持拖拽重排、溢出横向滚动、`⌘⇧T` 恢复已关闭标签、`⌘1~⌘9` 快捷切换。
- **常驻浏览器式绝对路径地址栏**：工具栏常驻显示当前文件夹完整绝对路径（支持 `⌘L` 或单击自动全选），直接输入或粘贴绝对路径、`~`、带引号/转义路径按 `Enter` 立即跳转（输入具体文件路径则自动进入父目录并高亮定位该文件）；右侧内嵌一键复制路径与 `☆` 收藏星标。
- **收藏夹书签栏与独立书签页（`reveal://bookmarks`）**：地址栏下方提供可折叠横向书签栏（`⌘⇧B` 开关，`⌘D` 一键收藏当前目录），独立书签管理页（`⌘⌥B`）支持分组筛选、搜索、增/删/改、排序与 `bookmarks.json` 持久化。
- **防断电会话持久化与可视化管理（`reveal://sessions`）**：每次标签变动实时通过 `tmp → fsync → rename + .bak` 原子落盘至 `session.json`（断电、`⌘Q` 或 `SIGKILL` 强退后重启无损恢复全部窗口与固定标签）；支持在「会话记录」管理页（`⌘⌥S`）直接对已打开文件夹记录执行增、删、改、调序及外部手改 JSON 热重载。
- **高效单手浏览体验**：左键**单击一下即可直接进入文件夹**（基于 `on_click` 实现，按住拖拽文件夹不会误进入），同时保留前进/后退历史栈（`⌘[` / `⌘]`）、`⌘+单击` 在新标签页打开、`Shift+单击` 范围多选，以及右键上下文菜单。

### 2. 完全自研毫秒级搜索引擎（零 Spotlight 依赖）
- **全局内存索引**：基于 `jwalk` 多线程扫描 `$HOME` 与 `/Applications`（可在设置弹窗自由增删索引根目录与排除规则），采用自研连续路径竞技场与 `RVL2` 流式二进制快照持久化实现冷启动毫秒级恢复（100 万条目仅 `68.2 ms`），配合 macOS `FSEvents`（`notify`）实时增量同步；查询走 `nucleo-matcher` 多核并行分片内存模糊匹配。
- **指定目录实时搜索**：多线程并行遍历当前目录，不受全局排除列表限制（可在 `node_modules`、`target` 等目录内精确检索），按键输入即取消旧任务不卡顿。
- **独立搜索 Tab**：默认当前 Tab 原地展示，按 `Esc` 立即清空恢复目录，按 `⌘↵` 固化为独立「搜索结果 Tab」。

### 3. 完整日常文件管理与改良 macOS 键盘流
- 列表详情视图（`uniform_list` 虚拟滚动、多列自然排序、目录置顶）+ 网格图标视图（高清缩略图与双档图标缓存）。
- 完整集成 macOS 原生能力：`NSWorkspace` 原生图标与打开/`.app` 启动、`NSPasteboard` 跨应用文件剪贴板互通、`qlmanage` 原生 Quick Look 预览、安全移入废纸篓、`FSEvents` 实时目录监听、后台异步复制/移动队列（支持取消、同 inode 防误删、覆盖回滚与同名冲突弹窗）。
- 完整实现 `EntityInputHandler` 的输入框，原生支持 macOS 中文输入法（IME）。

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

## 开发、测试与打包

### 环境要求
- macOS 14.0+（Apple Silicon / Intel）
- Rust `1.100+`（`rustup update stable`）
- 仅需 macOS `CommandLineTools`（已为 `gpui_platform` 开启 `runtime_shaders` 与 `font-kit`，无需安装完整 Xcode）

### 构建与运行
```bash
# 运行全部自动化单元测试
cargo test

# 运行性能压测套件（1万~100万索引 + 真实目录穿透搜索）
cargo test --release -- --ignored stress_benchmark_suite --nocapture

# 静态检查（零警告要求）
cargo clippy --all-targets -- -D warnings

# 启动开发版
cargo run

# 一键构建并打包带原生 Dock 图标与正式 Bundle 签名的 Reveal.app
chmod +x scripts/bundle_macos.sh
./scripts/bundle_macos.sh
open target/release/Reveal.app
```

> **关于废纸篓（`~/.Trash`）完全磁盘访问权限持久化**：`scripts/bundle_macos.sh` 会在打包时自动执行 `codesign` 绑定 `Info.plist` 与 `com.valiantyan.reveal` 标识。如希望后续多次重编代码都无需在「系统设置 → 隐私与安全性 → 完全磁盘访问权限」重新刷新授权，可在 macOS「钥匙串访问 → 证书助理 → 创建证书」建一张名为 `Reveal Local Dev` 的本地代码签名证书（或通过 `REVEAL_SIGN_IDENTITY` 环境变量指定），打包脚本会自动优先使用该固定证书签名。
