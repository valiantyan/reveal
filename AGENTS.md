# Reveal Agent 指南（渐进式加载入口）

Reveal 是基于 Rust 2024 + GPUI 0.3 构建的 macOS 原生文件管理器。

## 常用命令
- 全量门禁（提交前必跑）：`./scripts/check.sh`（`bash -n` + `rustfmt --check` + `clippy -D warnings` + `cargo test`）
- 打包签名 Release App：`./scripts/bundle_macos.sh`
- 正式打包 macOS arm64 `.dmg`（仅限干净 `main` 分支）：`./scripts/package_dmg.sh`

## 全局红线（始终生效）
1. 提交前必须通过 `./scripts/check.sh`（退出码为 0）。
2. 严禁在 UI 主线程执行同步磁盘 I/O 或递归扫描。
3. 严禁破坏既有 JSON（`config`/`session`/`bookmarks`）的向后兼容；`RVL3` 索引缓存遇旧版本或损坏须自动触发后台重建。
4. 所有正式 `.dmg` 安装包编译打包与发版必须在已合并且干净的 `main` 分支执行，禁止在特性分支直接打包发布。

## 按需加载专题规范（Progressive Disclosure）

**不要在每次任务一开始全量读取以下文档**；仅当任务涉及对应领域时按需加载：

| 触发场景 | 必读文档 |
| --- | --- |
| 新增模块、拆分文件、改动 `src/ui/` 组件边界或 `src/config/` 存储域 | `docs/architecture.md` |
| 修改焦点/快捷键/浮层 `Esc`、原子持久化、文件软链接、或 macOS TCC 打包签名 | `docs/invariants.md` |
| 创建分支、撰写提交信息、编写单测或复核搜索/启动性能压测 | `docs/workflow.md` |
| 修改用户可见交互/快捷键，或执行实机回归验收 | `docs/acceptance-checklist.md` |
