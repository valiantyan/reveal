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

### 深色液态玻璃 · 浏览器多标签与多类型文件图标
开启 macOS 底层 `WindowBackgroundAppearance::Blurred` 真实穿透模糊，搭配悬浮磨砂侧边栏、镜面渐变胶囊标签页、全套原生 **SF Symbols** 语义图标以及 60+ 常见文件类型彩色微盾（并自动为符号链接叠加快捷箭头角标）。

![深色液态玻璃列表视图](docs/screenshots/01-dark-liquid-glass-list.png)

### 网格图标视图 · 液态玻璃文件卡片与实时图片缩略图
支持 Retina 双档高清采样（列表 `48px` / 网格 `128px`），系统特殊目录（Desktop/Downloads/Documents/Applications 等）保留 macOS 原生徽章，常见开发/办公/媒体/压缩类型渲染为液态玻璃文件卡片 + 彩色扩展名胶囊，图片文件自动异步解码圆角缩略图。

![网格多类型图标视图](docs/screenshots/02-grid-multitype-icons.png)

### 零 Spotlight 毫秒级双模式搜索
内置 `ext:`、`is:dir`、`is:file`、`size:>`/`size:<` 快捷过滤语法；当前目录支持多线程实时穿透扫描（下图中 0.5 ms 完成递归检索并高亮所在路径），全局模式支持百万级路径内存模糊匹配，按 `⌘↵` 可一键将结果固化为独立「搜索结果 Tab」。

![零 Spotlight 毫秒级搜索](docs/screenshots/03-instant-search.png)

### 浅色冰霜液态玻璃模式
自动跟随 macOS 深/浅外观，也可在工具栏一键切换 `跟随系统 / 深色 / 浅色` 三态，浅色模式下呈现清透冰霜玻璃与高对比可读排版。

![浅色冰霜液态玻璃视图](docs/screenshots/04-light-liquid-glass.png)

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

### 1. 浏览器式文件夹标签页与单击直达导航
- **融合透明标题栏的胶囊标签栏**：支持固定标签页（Pin Tab 防 `⌘W` 误关）、拖拽重排、溢出横向滚动、中键关闭、`⌘⇧T` 恢复已关闭标签、`⌘1~⌘9` 快捷切换。
- **高效单手浏览体验**：左键**单击一下即可直接进入文件夹**（基于 `on_click` 实现，按住拖拽文件夹不会误进入），同时保留前进/后退历史栈（`⌘[` / `⌘]`）、`⌘+单击` 在新标签页打开、`Shift+单击` 范围多选，以及右键上下文菜单。
- **多窗口与会话记忆**：支持 `⌘N` 多窗口与退出自动持久化/恢复所有窗口及标签页状态。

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
| 编辑路径 / 新建窗口 / 退出应用 | `⌘L` / `⌘N` / `⌘Q` |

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

# 一键构建并打包带原生 Dock 图标的 Reveal.app
chmod +x scripts/bundle_macos.sh
./scripts/bundle_macos.sh
open target/release/Reveal.app
```
