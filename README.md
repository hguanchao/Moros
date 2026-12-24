# Moros Harness

轻量、本地优先的办公与编程双场景 Agent Harness。底层是一套 Rust Core（`moros-core`），桌面端为 Tauri 2 + TypeScript/React，终端提供 Rust CLI 与 ratatui TUI，会话、配置、权限、审批与事件流完全共用。

- **无服务、无数据库**：会话以 append-only `stream.jsonl` 为唯一事实源。
- **受控执行**：路径沙箱、快照、审批三档（ask/auto/yolo）、denylist、审计、回滚、断点、回放。
- **Shell 执行**：不内置 OS 级进程沙箱，命令直接以当前用户权限运行，需要更强隔离时请使用容器；审批与 denylist 仍然生效。
- **模型解耦**：内置 Anthropic Messages、Chat Completions、Responses 三个协议端点。
- **不捆绑运行时**：Git/Docker/Node/Python 等只探测与调度本机已有环境。
- **端侧**：CLI/TUI 是纯 Rust 二进制；桌面端由 Tauri 宿主加载 Vite 构建的 TS 渲染层，不再依赖 Electron。

## 环境

- Rust 1.100.1（`rust-toolchain.toml` 已锁定）
- Node.js ≥ 22.18 与 pnpm（仅桌面端前端构建/测试需要）

```bash
pnpm install
```

## 使用

```bash
cargo run -p moros-cli -- --help        # CLI 帮助
cargo run -p moros-cli -- doctor        # 本机配置与工具探测
cargo run -p moros-cli -- sessions      # 当前项目会话列表
cargo run -p moros-cli -- exec "hello"  # 非交互执行（-p/--print 同理）
cargo run -p moros-cli -- exec --resume # 恢复当前项目最近会话
cargo run -p moros-tui                  # 启动交互式终端界面
```

全局配置位于 `~/.moros/`：`config.toml`、`providers.json`、`skills/` 与会话目录。

用户级技能从以下目录的 `<name>/SKILL.md` 扫描（每个目录下的直接子目录，不递归）：
`~/.moros/skills/`、`~/.agents/skills/`、`~/.codex/skills/`、`~/.claude/skills/`。
项目级技能从项目根的 `.moros/skills/` 扫描，仅在工作区信任后生效。

桌面端：

```bash
pnpm desktop:dev             # 仅启动 Vite 前端开发服务器
pnpm desktop:build           # 构建渲染层到 desktop/out/renderer
pnpm desktop:tauri:dev       # 构建前端并启动 Tauri 宿主
pnpm desktop:tauri:build     # 前端构建 + release 编译
pnpm check                   # Prettier + ESLint + Vitest + Vite 构建
pnpm typecheck               # 渲染层 TypeScript 类型检查
```

## 质量检查

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm check
```

产品需求见 [docs/product-requirements.md](docs/product-requirements.md)，Hooks 配置与事件说明见 [docs/hooks.md](docs/hooks.md)。

## 目录

仓库只保留四个顶层代码目录 + Cargo workspace：

```text
core/          # moros-core：Rust 内核（会话、LLM、工具、Harness、配置、MCP）
cli/           # moros-cli：`moros` 二进制（exec / doctor / sessions / 恢复）
tui/           # moros-tui：ratatui/crossterm 终端界面（app/ 状态、ui/ 渲染、term/ 排版）
desktop/       # Tauri 2 桌面端
  src/         #   TS/React 渲染层（shared/core-types 为旧 TS 类型生成的纯声明镜像）
  src-tauri/   #   Tauri Rust 宿主（IPC 命令、事件推送、会话运行时）
  tests/       #   Vitest 渲染层与 bridge 测试
  out/renderer/#   Vite 构建产物（frontendDist）
docs/          # 需求、重构方案与重构日志
```

JS 工程配置（`package.json`、`tsconfig.json`、`vite.config.ts`、`vitest.config.ts`、`eslint.config.js`）已全部收拢在 `desktop/`；根 `package.json` 只保留转发脚本。

## 许可

MIT