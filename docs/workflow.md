# Reveal 开发、测试与发布标准工作流

本文件规定 Reveal 的版本号演进、分支与 PR 闭环、E2E 自动化验证、GitHub Actions CI/Release 发布与本地收尾清理规范。所有迭代必须严格按以下顺序执行。

---

## 1. 三位版本号规则（`vX.Y.Z`）

每次面向用户的代码变更，按改动性质决定版本号递增，**同一轮迭代包含多类改动时取最高级别**：

| 变更类型 | 版本号递增规则 | 示例（基于 `v1.1.1`） | 是否触发 GitHub Release |
| --- | --- | --- | --- |
| 架构调整 / 性能优化（`perf` / 架构重构） | 主版本 `+1`，中位与末位归零 | `v1.1.1 → v2.0.0` | 是 |
| 新增功能 / 需求迭代（`feat`） | 中间位 `+1`，末位归零 | `v1.1.1 → v1.2.0` | 是 |
| 修复缺陷（`fix`） | 末位 `+1` | `v1.1.1 → v1.1.2` | 是 |
| 纯文档 / 工程规则 / CI 维护（`docs` / `chore` / `ci`） | 不变更版本号 | 保持 `v1.1.1` | 否 |

升版时必须在 PR 内同步更新以下 4 处，缺一不可：
1. `Cargo.toml` 的 `version = "X.Y.Z"`（以及运行 `./scripts/check.sh` 自动同步的 `Cargo.lock`）；
2. `assets/Info.plist` 的 `CFBundleShortVersionString`（设为 `X.Y.Z`）与 `CFBundleVersion`（整数 `+1`）；
3. 根目录 `CHANGELOG.md` 顶部新增 `## vX.Y.Z` 章节，写清楚本次新增/修复/优化内容；
4. 若涉及用户可见交互或快捷键变更，同步更新 `README.md` 与 `docs/acceptance-checklist.md`。

---

## 2. 端到端自动化开发闭环（Branch → E2E → Issue → PR → CI → Merge）

### Step 1：拉取特性分支开发
- 始终从最新 `origin/main` 创建独立特性分支（前缀：`feat/`、`fix/`、`perf/`、`refactor/`、`chore/`、`docs/`），禁止直接向 `main` 推送未走 PR 的提交。
- 提交信息遵循 Conventional Commits，例如：`feat(ui): ...`、`fix(search): ...`、`perf(index): ...`、`chore(workflow): ...`。

### Step 2：本地门禁与单元测试
- 每次提交前必须执行 `./scripts/check.sh`，确保 `bash -n`、`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与 `cargo test` 全部通过（退出码为 0）。
- 新增非平凡逻辑（状态机、解析器、筛选排序、边界条件、文件系统操作）必须附带可脱离窗口运行的单元测试。
- 修改全局搜索索引、快照序列化或启动热路径时，额外运行性能压测复核基线：
  ```bash
  cargo test --release -- --ignored stress_benchmark_suite --nocapture
  ```

### Step 3：本地构建与实机 E2E 自动化测试（缺陷自动提 Issue）
- 涉及功能、交互或 UI 改动时，执行 `./scripts/bundle_macos.sh` 构建本地 `target/release/Reveal.app`，启动真实窗口并执行端到端（E2E）自动化测试（验证核心路径、边界条件与回归场景，如使用 `cua-driver` 实机驱动与截图核验）。
- **发现问题处理规程**：
  1. E2E 发现任何缺陷时，必须自动执行 `gh issue create` 在 GitHub 创建对应 Issue（写明复现步骤、预期行为、实际现象与排查证据）；
  2. 在当前特性分支完成根因修复，补充对应单元测试并重新跑通 `./scripts/check.sh` 与完整 E2E 回归，确认零缺陷；
  3. 在 PR 描述中通过 `Closes #<issue_number>` 关联全部已修复 Issue，确保合入后自动关闭。

### Step 4：提交 PR、等待 CI 绿灯并自动合入 `main`
- 推送特性分支至远端并通过 `gh pr create` 创建 Pull Request（写明改动摘要、测试结果与关联 Issue）。
- 等待 GitHub Actions `CI`（`.github/workflows/ci.yml`）全部通过（可通过 `gh pr checks --watch` 跟踪）。
- CI 全部绿灯后，自动执行 `gh pr merge --squash --delete-branch` 合入 `main`，并切回本地 `main` 执行 `git pull --ff-only origin main`。

---

## 3. GitHub Actions 自动编译发版（Releases）

对于需要发版的变更（`fix` / `feat` / `perf` / 架构调整）：
1. 确认本地位于干净的 `main` 分支且 `Cargo.toml`、`assets/Info.plist` 与 `CHANGELOG.md` 中 `## vX.Y.Z` 章节已合入 `origin/main`。
2. 创建并推送注释标签：
   ```bash
   git tag -a vX.Y.Z -m "Release vX.Y.Z"
   git push origin vX.Y.Z
   ```
3. 推送 `v*` 标签后，`.github/workflows/release.yml` 自动在 `macos-latest` 执行：
   - 强制校验提交已合入 `origin/main`；
   - 运行 `./scripts/check.sh` 全量门禁；
   - 强制校验 `CHANGELOG.md` 存在非空的 `## vX.Y.Z` 章节（缺失则直接阻断发版）；
   - 执行 `./scripts/package_dmg.sh vX.Y.Z` 编译并打包 `Reveal-X.Y.Z-macos-arm64.dmg` 与 `SHA256SUMS`；
   - 自动将 `CHANGELOG.md` 对应版本更新日志与安装说明写入 GitHub Release 页面并上传 `.dmg` 与 `SHA256SUMS`。
4. Agent 必须等待 `Release macOS DMG` workflow 全部成功绿灯（如 `gh run watch`），并用 `gh release view vX.Y.Z` 核验 Release 页面已包含完整更新日志与 `.dmg` / `SHA256SUMS` 资产。

---

## 4. 收尾强制清理本地 `target/` 目录

每次开发、E2E 测试、PR 合并及（如适用）GitHub Actions 发版全部完成后，必须关闭测试启动的 `Reveal` 进程并清理本地编译产物目录：

```bash
rm -rf target
```

正式 `.dmg` 安装包统一以 GitHub Releases 页面由 CI 编译发布的资产为准，不在本地项目目录长期残留 `target/`。
