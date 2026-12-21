# Reveal Agent 指南（渐进式加载入口）

Reveal 是基于 Rust 2024 + GPUI 0.3 构建的 macOS 原生文件管理器。

## 常用命令
- 全量门禁（提交前必跑）：`./scripts/check.sh`（`bash -n` + `rustfmt --check` + `clippy -D warnings` + `cargo test`）
- 打包签名 Release App：`./scripts/bundle_macos.sh`
- 正式打包 macOS arm64 `.dmg`（仅限干净 `main` 分支）：`./scripts/package_dmg.sh`

## 全局红线（始终生效）
1. **质量门禁**：提交前必须通过 `./scripts/check.sh`（退出码为 0），并完成本地 Release 构建与实机 E2E 自动化验证（详见 `docs/workflow.md`）。
2. **主线程零 I/O**：严禁在 UI 主线程执行同步磁盘 I/O 或递归扫描。
3. **存储与缓存兼容**：严禁破坏既有 JSON（`config`/`session`/`bookmarks`）的向后兼容；`RVL3` 索引缓存遇旧版本或损坏须自动触发后台重建。
4. **版本号递增规则（`vX.Y.Z`）**：
   - 修复 Bug：末位 `+1`（如 `v1.1.1 → v1.1.2`）；
   - 新增需求：中位 `+1`、末位归零（如 `v1.1.1 → v1.2.0`）；
   - 架构调整或性能优化：主位 `+1`、后两位归零（如 `v1.1.1 → v2.0.0`）；
   - 单次包含多类改动时按最高级别递增，并同步 `Cargo.toml`、`Cargo.lock`、`assets/Info.plist`（`CFBundleShortVersionString` 与 `CFBundleVersion +1`）及根目录 `CHANGELOG.md`（纯 `docs/`/`chore/` 不升版、不发版）。
5. **E2E → Issue → PR → CI → Release 闭环**：
   - 每次改动一律从最新 `main` 拉特性分支开发；代码完成后必须执行实机 E2E 测试，发现问题自动 `gh issue create` 建单、在分支修复并复测，PR 正文用 `Closes #<id>` 关联；
   - 推送分支创建 PR，等待 GitHub Actions `CI` 全绿后自动合并至 `main` 并删除特性分支；
   - 非 `docs/`/`chore/` 改动合入 `main` 后，在干净 `main` 上打 `vX.Y.Z` 标签并推送，等待 GitHub Actions `Release macOS DMG` 全绿（自动校验 `CHANGELOG.md`、编译打包 `.dmg` 并发布到 GitHub Releases）。
6. **收尾清理 `target/`**：每次开发、验证与发版全部完成后，必须执行 `rm -rf target` 清理本地项目 `target/` 目录，避免占用磁盘空间。

## 按需加载专题规范（Progressive Disclosure）

**不要在每次任务一开始全量读取以下文档**；仅当任务涉及对应领域时按需加载：

| 触发场景 | 必读文档 |
| --- | --- |
| 新增模块、拆分文件、改动 `src/ui/` 组件边界或 `src/config/` 存储域 | `docs/architecture.md` |
| 修改焦点/快捷键/浮层 `Esc`、原子持久化、文件软链接、或 macOS TCC 打包签名 | `docs/invariants.md` |
| 创建分支、撰写提交信息、编写单测或复核搜索/启动性能压测 | `docs/workflow.md` |
| 修改用户可见交互/快捷键，或执行实机回归验收 | `docs/acceptance-checklist.md` |
