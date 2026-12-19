# Reveal 工程规范与协作准则

本文件是 `valiantyan/reveal` 仓库的工程宪法，适用于人类开发者与所有 AI 编码代理。所有新功能、缺陷修复与重构均须遵守以下约束。

## 1. 架构分层与单向依赖

模块依赖必须保持严格单向有向无环图（DAG）：

```text
src/main.rs
   └── src/ui/
          ├── src/config/ (当前 src/config.rs，PR 2 拆分)
          ├── src/search/
          ├── src/fs/
          ├── src/macos/
          └── src/model/
```

硬性边界规则：
- `src/model/` 是最底层纯领域模型，禁止依赖 `config`、`fs`、`search`、`macos`、`ui` 或 `gpui`。
- `src/config`、`src/fs/`、`src/search/`、`src/macos/` 禁止依赖 `src/ui/` 或 `gpui`（`src/macos/icons.rs` 仅允许构造 `gpui::RenderImage` 数据对象，不得反向依赖窗口或视图状态）。
- 新增内置页面（`reveal://*`）或包含 `Entity<TextInput>` 的模态弹窗，必须实现为独立 GPUI `Entity<T>`，自行管理其输入框与主题同步，并通过 `EventEmitter<Event>` 向上汇报动作，**禁止**向 `WorkspaceView` 继续追加跨页面字段或 `pub(crate)` 内部耦合。

## 2. 文件体量与模块内聚

- **新建源码文件**：生产代码软上限 **600 行**，硬评审阈值 **1,000 行**；超过阈值时必须在同一 PR 内按职责拆分。
- **既有待拆分豁免**（按路线图在 PR 2 / PR 3 拆分后移除豁免）：`src/config.rs`、`src/ui/workspace.rs`、`src/ui/pages.rs`、`src/ui/overlays.rs`。
- `src/search/index.rs` 为自研竞技场索引核心（含压测套件），仅允许在保持零额外堆分配与既有基准不退化的前提下增量维护。

## 3. GPUI 与 macOS 不可违背不变量

以下规则沉淀自历史真实缺陷（Issue #1–#9 与 PR #8），任何改动不得破坏：

1. **主线程零阻塞 I/O**：目录读取、文件复制/移动、移入废纸篓、全盘扫描与缩略图解码必须在后台线程执行，通过通道或异步任务回传 UI 刷新。
2. **焦点上下文与回收**：
   - 文件浏览快捷键必须绑定在 `Workspace && !TextInput`；窗口级快捷键绑定在 `!ModalOpen`。
   - 关闭弹窗、右键菜单、重命名框或离开内置页时，必须显式将焦点收回至主视图 `focus_handle`，禁止残留隐藏输入框持焦导致快捷键失效。
   - 浮层渲染层级与 `Esc` 关闭优先级保持严格一致：`右键菜单 > 同名冲突框 > 永久删除确认 > 设置弹窗 > 重命名 > 搜索清空`。
3. **防断电原子持久化**：`config.json`、`session.json`、`bookmarks.json` 等状态文件必须经由 `tmp -> fsync -> .bak -> rename` 原子写入，读取失败时优先回退 `.bak`（显式重载操作使用严格解析并返回错误提示）。
4. **符号链接与文件系统保真**：重命名、删除、传输与目录枚举统一使用 `symlink_metadata` 区分软链接本身与目标，禁止误穿透删除或误判同 inode 大小写重命名。
5. **macOS Bundle 签名与 TCC 身份**：`scripts/bundle_macos.sh` 必须保留 `codesign --identifier com.valiantyan.reveal`，确保用户授予「完全磁盘访问权限」后重启或重编能正常访问 `~/.Trash`。
6. **最小变更与数据兼容**：不得破坏既有持久化 JSON Schema 或 `RVL2` 索引缓存二进制格式；如必须演进格式，必须保留旧版本读取兼容或自动迁移路径。

## 4. 开发、验证与提交流程

- **提交前必跑**：执行 `./scripts/check.sh`（包含 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 与脚本语法检查），退出码为 0 方可提交。
- **测试要求**：新增非平凡逻辑（状态机、解析器、筛选排序、边界条件、文件系统操作）必须附带可脱离窗口运行的单元测试；修改搜索或启动热路径时，需用 `cargo test --release -- --ignored stress_benchmark_suite --nocapture` 复核性能基线。
- **分支与提交**：从最新 `main` 拉取特性分支（`feat/`、`fix/`、`refactor/`、`perf/`、`chore/`、`docs/`），提交信息遵循 Conventional Commits（如 `fix(ui): ...`、`refactor(config): ...`）。
- **验收同步**：涉及用户可见交互或快捷键变更时，同步更新 `README.md` 与 `docs/acceptance-checklist.md`。
