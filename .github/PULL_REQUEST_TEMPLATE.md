## 变更摘要
<!-- 用 1–3 句话说明改动了什么、解决了什么问题 -->

## 关联 Issue
<!-- 如 Closes #12，无则留空 -->

## 架构与不变量自查
- [ ] 遵守 `docs/architecture.md` 单向模块依赖、Entity 边界与文件体量上限
- [ ] 遵守 `docs/invariants.md`（零主线程阻塞 I/O、原子落盘、焦点与 `Esc` 层级、软链接保真）

## 验证记录
- [ ] 已运行 `./scripts/check.sh`（fmt / clippy / test 全绿）
- [ ] 如涉及 UI 或交互改动，已对照 `docs/acceptance-checklist.md` 验证受影响项
