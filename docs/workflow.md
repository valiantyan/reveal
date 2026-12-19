# Reveal 开发、测试与提交流程

## 1. 分支与提交规范
- 从最新 `main` 拉取独立特性分支（前缀：`feat/`、`fix/`、`refactor/`、`perf/`、`chore/`、`docs/`），不直接向 `main` 推送未评审提交。
- 提交信息遵循 Conventional Commits，例如：`feat(ui): ...`、`fix(search): ...`、`refactor(config): ...`。

## 2. 自动化检查与测试
- 每次提交前必须执行 `./scripts/check.sh`，确保 `bash -n`、`cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings` 与 `cargo test` 全部通过。
- 新增非平凡逻辑（状态机、解析器、筛选排序、边界条件、文件系统操作）必须附带可脱离窗口运行的单元测试。
- 修改全局搜索索引、快照序列化或启动热路径时，额外运行性能压测复核基线：
  ```bash
  cargo test --release -- --ignored stress_benchmark_suite --nocapture
  ```
- 涉及打包脚本或发布验证时，运行 `./scripts/bundle_macos.sh` 验证 Release 构建与签名。

## 3. 文档与验收同步
- 涉及模块拆分或组件边界调整时，同步更新 `docs/architecture.md`。
- 涉及用户可见交互或快捷键变更时，同步更新 `README.md` 与 `docs/acceptance-checklist.md`。
