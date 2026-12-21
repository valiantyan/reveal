# Reveal GPUI 与 macOS 不可违背不变量

本文件沉淀自历史真实缺陷（Issue #1–#11 与 PR #8/#10），修改 UI 交互、文件系统、持久化或 macOS 打包时必须遵守。

## 1. 主线程零阻塞 I/O
- 目录枚举、文件复制/移动、移入废纸篓、全盘扫描与缩略图解码必须在后台线程执行，通过通道或异步任务回传 UI 刷新。

## 2. 焦点上下文与回收
- 文件浏览快捷键必须绑定在 `Workspace && !TextInput`；窗口级快捷键绑定在 `!ModalOpen`。
- 关闭弹窗、右键菜单、重命名框、切换/遮盖内置页时，必须回收焦点至 `WorkspaceView::focus_handle`，防止已卸载的 `TextInput` 捕获焦点导致快捷键与 `Esc` 失效。
- 浮层渲染顺序（`src/ui/overlays.rs`）与 `Esc` 关闭优先级（`src/ui/workspace/actions.rs` 中的 `EscapeTarget`）保持严格一致：
  `右键菜单 > 同名冲突框 > 永久删除确认 > 设置弹窗 > 当前可见的内联编辑 > 实时搜索 > 清空选区`。
- 异步搜索/目录加载完成时，必须按当前可见视图（搜索结果 vs 目录条目）核对并清理失效的 `renaming_path`。

## 3. 防断电原子持久化与格式兼容
- `config.json`、`session.json`、`bookmarks.json` 必须经由 `tmp -> fsync -> .bak -> rename` 原子写入。
- 启动默认加载失败时回退 `.bak`；用户显式触发「从磁盘重载」必须走严格解析并提示错误，绝不静默覆盖手改文件。
- 演进 JSON Schema 时必须保留旧版本读取兼容或自动迁移路径；`RVL3` 索引缓存为可再生缓存，遇旧魔数或校验失败自动触发后台重建。

## 4. 文件系统与符号链接保真
- 重命名、删除、传输与目录枚举统一使用 `symlink_metadata` 区分符号链接本身与目标，禁止误穿透删除或误判 APFS 同 inode 大小写重命名。
- 涉及用户输入的目录路径（地址栏、书签、会话、索引根目录）统一经 `parse_user_path` 规范化，并强制校验 `is_absolute()`。

## 5. macOS Bundle 签名与 TCC 身份
- `scripts/bundle_macos.sh` 必须保留 `codesign --identifier com.valiantyan.reveal`（优先复用 `REVEAL_SIGN_IDENTITY` 或 `Reveal Local Dev` 证书），确保「完全磁盘访问权限」授权后能持续访问 `~/.Trash`。
