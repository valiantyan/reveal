# Reveal

基于 **Rust + GPUI 0.3** 构建的 macOS 原生高性能文件管理器，专注解决 macOS Finder 标签管理混乱、快捷键反直觉以及自带 Spotlight 搜索缓慢难用的核心痛点。

## 核心特性

### 1. 浏览器式文件夹标签页
- 原生融合透明标题栏的顶部标签栏，支持固定标签页（Pin Tab，防止 `⌘W` 误关）、拖拽重排、溢出横向滚动。
- 浏览器标准导航模型：双击原地进入文件夹并保留前进/后退历史栈（`⌘[` / `⌘]`）；`⌘+点击` 或右键在新标签页打开；中键关闭、`⌘⇧T` 恢复已关闭标签、`⌘1~⌘9` 快捷切换。
- 支持拖拽文件到标签页或侧边栏移动/复制（按住 `Option` 为复制），支持多窗口（`⌘N`）与退出自动保存/恢复会话。

### 2. 完全自研毫秒级搜索引擎（零 Spotlight 依赖）
- **全局内存索引**：基于 `jwalk` 多线程扫描 `$HOME` 与 `/Applications`（可在设置中自由增删索引根目录与排除规则），使用 `postcard` 持久化二进制快照实现冷启动秒级恢复，配合 macOS `FSEvents` 实时增量更新，查询走 `nucleo-matcher` 内存模糊匹配。
- **指定目录实时搜索**：多线程并行遍历当前目录（不受全局排除列表限制，可在 `node_modules`、`target` 等目录内精确检索），输入即取消旧任务不卡顿。
- **高效交互**：支持 `ext:rs`、`is:dir`、`is:file`、`size:>10mb` 等快捷过滤语法，默认当前 Tab 原地展示结果，按 `⌘↵` 一键固化为独立「搜索结果 Tab」。

### 3. 完整日常文件管理与改良 macOS 键盘流
- 列表详情视图（`uniform_list` 虚拟滚动、多列排序、目录置顶）+ 网格图标视图（原生图标缓存 + 异步图片缩略图）。
- 完整支持 macOS 原生能力：`NSWorkspace` 原生图标与打开文件、`NSPasteboard` 文件剪贴板跨应用互通、`qlmanage` 原生 Quick Look 预览、安全移入废纸篓、`FSEvents` 目录实时刷新、后台异步传输队列与重名冲突解决弹窗。
- 内置完整实现 `EntityInputHandler` 的输入框，原生支持 macOS 中文输入法（IME）。

## 快捷键一览

| 操作 | 快捷键 |
| --- | --- |
| 打开文件 / 进入文件夹 | `Enter` |
| 原地重命名 | `F2` / `Shift+Enter` |
| Quick Look 原生预览 | `Space` |
| 返回上一级 / 前进后退 | `Backspace` / `⌘[` `⌘]` |
| 新建 / 关闭 / 恢复标签页 | `⌘T` / `⌘W` / `⌘⇧T` |
| 切换标签页 | `⌘1`~`⌘9` / `Ctrl+Tab` |
| 复制 / 真剪切 / 粘贴 / 强制移动粘贴 | `⌘C` / `⌘X` / `⌘V` / `⌘⌥V` |
| 移入废纸篓 / 永久删除（确认） | `⌘Backspace` / `⌘⌥Backspace` |
| 当前目录搜索 / 全局搜索 / 固定搜索 Tab | `⌘F` / `⌘⇧F` / `⌘↵` |
| 新建文件夹 / 隐藏文件 / 切换视图 / 侧边栏 | `⌘⇧N` / `⌘⇧.` / `⌘⇧V` / `⌘\` |
| 编辑路径 / 新建窗口 | `⌘L` / `⌘N` |

## 开发与打包

### 环境要求
- macOS 14.0+（Apple Silicon / Intel）
- Rust `1.100+`（`rustup update stable`）
- 仅需 macOS `CommandLineTools`（已为 `gpui_platform` 开启 `runtime_shaders`，无需安装完整 Xcode）

### 运行与测试
```bash
# 运行自动化测试
cargo test

# 启动开发版
cargo run

# 一键打包原生 Reveal.app
chmod +x scripts/bundle_macos.sh
./scripts/bundle_macos.sh
open target/release/Reveal.app
```
