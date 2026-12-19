## 变更摘要
<!-- 用 1–3 句话说明改动了什么、解决了什么问题 -->

## 关联 Issue
<!-- 如 Closes #12，无则留空 -->

## 架构与不变量自查
- [ ] 遵守 `AGENTS.md` 单向模块依赖，未引入反向耦合或新的 `WorkspaceView` 跨页字段
- [ ] 未在主线程新增阻塞磁盘 I/O
- [ ] 持久化写入遵循原子落盘（`tmp -> fsync -> .bak -> rename`）且兼容既有格式
- [ ] 焦点隔离（`Workspace && !TextInput` / `ModalOpen`）与浮层 `Esc` 层级未破坏

## 验证记录
- [ ] 已运行 `./scripts/check.sh`（fmt / clippy / test 全绿）
- [ ] 如涉及 UI 或交互改动，已对照 `docs/acceptance-checklist.md` 验证受影响项
