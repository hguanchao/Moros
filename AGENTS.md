# 项目开发规范

## 总原则

1. 先理解需求与现有实现，再开始修改。
2. 遇到不理解或需求不明确的情况，先确认清楚，不凭假设推进。
3. 沟通与总结保持简洁、清晰、易懂。
4. 避免过度防御性编程，不为不存在或极端的场景增加实现复杂度。
5. 坚持最小实现与最佳性能，不写冗余、低质量代码。

## 前后端数据契约

1. 前端的数据内容和结构以后端返回、后端入参为准，不在前端另造字段。
2. 后端尽量按数据库表结构和类型返回数据，简单加工统一交给前端处理。
3. 前后端都能做时，谁实现更简单谁做；只有前端实现过于复杂时才由后端加工。

## Git 与提交规范

1. 提交信息遵循 Conventional Commits 规范：`<type>(<scope>): <message>`。
2. 单次提交保持职责单一：一个提交只解决一个问题，不混入无关改动。

## 仓库结构与分工

1. 顶层只保留 `core/`、`cli/`、`tui/`、`desktop/` 四个代码目录 + Cargo workspace；不再新增 `packages/` 或第二套 Core 实现。
2. `core/` 是唯一业务逻辑实现；`cli/`、`tui/`、`desktop/src-tauri/` 只做入口、终端/桌面适配与展示，不复制领域逻辑。
3. 桌面渲染层在 `desktop/src/`，只通过 `desktop/src/bridge/tauri.ts` 的 Tauri IPC 契约访问 Rust；`desktop/src/shared/core-types/` 是旧 TS 类型生成的纯声明镜像，仅用于类型检查，不写运行时逻辑。
4. JS 配置与依赖全部位于 `desktop/`，根 `package.json` 只做脚本转发。

## 常用校验

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm check
pnpm typecheck
```
