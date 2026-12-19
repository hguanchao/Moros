# Moros Rust 重构方案（Rust 底层 + Tauri/TS 桌面端）



* 状态：草案 v2，待评审

* 日期：2026-12-19

* 范围：`packages/core` 全部用 Rust 重写并迁到根目录 `core/`；桌面端 Electron 主进程 → `desktop/src-tauri`（Tauri 2 Rust 宿主）；`desktop/src` 为 React 19 + TS 渲染层，保留不动；新增 `cli/`、`tui/` 两个 crate

* 参考项目：Grok Build（`xai-org/grok-build`，Rust 终端 Agent）、OpenIDEA（`l0ng-ai/openidea`，Tauri 2 + Rust 的 IDE）



***

## 1. 一句话方案

把现在 `packages/core`（TypeScript）整体翻译成根目录 `core/` 下的 Rust 库 `moros-core`；桌面端 Electron 主进程换成 `desktop/src-tauri` 的 Tauri 2 Rust 宿主（进程内直接链接 `moros-core`）；React 渲染层搬到 `desktop/src`，它调用的 `window.moros` 接口签名保持原样，只把底层换成 Tauri 命令；仓库根同时建好 `cli/`（命令行、headless）和 `tui/`（终端界面）两个 crate。



```
改之前：  React(TS) ──IPC──> Electron main(TS) ──> @moros/core(TS)
改之后：  React(TS) ──invoke/event──> Tauri 2 host(Rust) ──> moros-core(Rust)
```



***

## 2. 目标与非目标

### 目标



1. 原 `packages/core` 的全部能力由 `core/`（`moros-core`）用 Rust 实现，行为、磁盘格式、事件流与现有 TS 版一致。

2. 桌面端不再依赖 Electron / Node，运行时只需要系统自带的 WebView（Windows 上是 WebView2）。

3. 旧会话、旧配置、旧快照可以直接被新版本打开、回放、继续对话。

4. 搬到 `desktop/src` 的 React 渲染层尽量零改动。

5. 从第一天起有 Windows + Linux CI。

### 非目标（本期不做）



* 不改渲染层 UI、不改交互、不改文案。

* 不改任何磁盘数据格式、事件类型、配置键、审批语义。

* 不新增功能（不把重构当改产品的机会）。

* 不引入数据库、后台服务、OS 级沙箱（沿用产品现状）。

* 前五个阶段不重写终端 TUI（`tui/` 排到阶段 6，见 §9 的 TUI 处置）。



***

## 3. 现状基线



| 部分                  | 规模                                                           | 说明                                                                                                    |
| ------------------- | ------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------- |
| `packages/core`     | 189 文件 / 57,135 行                                            | 其中 `config/model-catalog/snapshot.ts` 28,949 行是生成数据，真实代码约 2.8 万行                                      |
| `packages/desktop`  | 148 文件 / 34,199 行                                            | `main/` 4,740 行（`core-host.ts` 2,876 行、113 个 handler）、`preload/` 131 行、渲染层约 21,000 行（React 19 + Vite） |
| `packages/terminal` | 156 文件 / 21,573 行                                            | 自研 ANSI TUI，阶段 6 用 ratatui 重写进 `tui/`                                                                                      |
| 测试                  | core 63 文件 7,892 行；desktop 46 文件 7,012 行；terminal 5 文件 385 行 | 迁移的主要验收依据                                                                                             |

几个有利条件：



* **core 的 Node 依赖很浅**：只用到 `node:path/fs/crypto/child_process/os/net/dns/zlib/stream/web`，第三方只有 `zod`、`smol-toml`、`micromatch`、`undici`、`turndown` + `@mixmark-io/domino` + `@joplin/turndown-plugin-gfm`。

* **渲染层对主进程的依赖集中**：约 130 处 `window.moros.*` 调用，全部走 `preload/index.ts` 里同一个 `DesktopBridge` 接口（120 个通道）。

* **现有测试就是现成的规格**：core 每个能力都有对应测试文件，Rust 版按同一组用例逐条过。



***

## 4. 目标仓库结构

仓库根直接按产品分成四个目录：`core/`（Rust 核心库）、`cli/`（命令行 / headless）、`tui/`（终端界面）、`desktop/`（Tauri 2 桌面端）；根 `Cargo.toml` 作为 workspace。旧 `packages/` 只在迁移期当参考实现保留，阶段 5–6 删除。

```
E:\Projects\Moros
├─ Cargo.toml                 # Cargo workspace：members = ["core", "cli", "tui", "desktop/src-tauri"]
├─ rust-toolchain.toml        # 固定工具链
├─ rustfmt.toml / clippy.toml
├─ docs/
├─ core/                      # moros-core：核心库 crate（lib）
│  ├─ Cargo.toml
│  ├─ src/
│  │  ├─ lib.rs               # crate 根：模块声明 + 对外导出（pub use）
│  │  ├─ core.rs              # MorosCore 门面：持有并转发各 service
│  │  ├─ services/            # 原 core.ts 按领域拆出的服务（一领域一文件）
│  │  │  ├─ mod.rs  session.rs  settings.rs  skills.rs  specs.rs  plans.rs
│  │  │  └─ trust.rs  mcp.rs  attachments.rs  diagnostics.rs
│  │  ├─ events/              # 事件模型与审计：mod.rs  schema.rs  audit_summary.rs
│  │  ├─ session/             # 会话存储：event_store.rs  snapshot_store.rs  attachment_store.rs
│  │  │                      #   session_manager.rs  session_lease.rs  session_export.rs  session_id.rs
│  │  │                      #   session_title.rs  project_dir.rs  image_file.rs  image_url.rs
│  │  ├─ config/              # 配置：loader.rs  schema.rs  writer.rs  settings.rs  secrets.rs  bootstrap.rs  keys.rs
│  │  │  ├─ resolve_providers.rs  model_ref.rs  model_discovery.rs
│  │  │  └─ model_catalog/    # fill.rs  metadata.rs  snapshot.json（由 snapshot.ts 生成，不手写）
│  │  ├─ llm/                 # LLM：client.rs  http.rs  sse.rs  retry.rs  messages.rs  protocol.rs  types.rs  json.rs
│  │  │  ├─ client_identity.rs  image_limits.rs  google_endpoint.rs
│  │  │  └─ adapter/          # anthropic_messages.rs  chat_completions.rs  responses.rs  google_generative_ai.rs  shared.rs
│  │  ├─ tools/               # 工具运行时：mod.rs（Tool trait / 注册表）  builtin.rs  environment.rs
│  │  │  ├─ output_collector.rs  tool_images.rs  tool_utils.rs
│  │  │  └─ builtins/         # 一个工具一个文件：read.rs  write.rs  edit.rs  glob.rs  grep.rs  bash.rs  web_fetch.rs …
│  │  ├─ harness/             # 审批与安全：pipeline.rs  risk.rs  policy.rs  hooks.rs  path_sandbox.rs  command_text.rs
│  │  │                      #   approval_scope.rs  approval_broker.rs  question_broker.rs  process_tree.rs
│  │  │                      #   review.rs（高危动作的模型审查）  types.rs
│  │  ├─ loop/                # Agent 循环：agent_loop.rs  message_replay.rs  image_budget.rs
│  │  ├─ compaction/          # mod.rs  compactor.rs
│  │  ├─ mcp/                 # client.rs  manager.rs  config.rs  json_rpc.rs  line_reader.rs  naming.rs  tools.rs
│  │  │                      #   transport.rs  stdio_transport.rs  http_transport.rs  input_schema.rs  types.rs
│  │  ├─ lsp/                 # client.rs  manager.rs  config.rs  protocol.rs
│  │  ├─ workspace/           # files.rs  watch.rs
│  │  ├─ diff/                # line_diff.rs
│  │  ├─ prompt/              # system_prompt.rs  instructions.rs
│  │  ├─ memory/              # 记忆存储（原 memory.ts）
│  │  ├─ skills/              # 技能扫描与管理（原 skills.ts）
│  │  ├─ specs/               # Spec 工作流（原 specs.ts）
│  │  ├─ plans/               # 计划文档（原 plans.ts）
│  │  ├─ trust/               # 工作区信任（原 trust.ts）
│  │  └─ support/             # 公共小件：atomic_file.rs  fs_error.rs  version.rs（guards 不单独建：serde_json::Value 自带 is_object()/枚举匹配）
│  ├─ tests/                  # 集成测试：一领域一个 xxx.rs，另有 common/mod.rs 与 fixtures/
│  ├─ benches/                # 性能基准（可选）
│  └─ scripts/                # update-model-catalog 等生成脚本
├─ cli/                       # moros-cli：命令行（bin 名 moros）
│  ├─ Cargo.toml
│  ├─ src/
│  │  ├─ main.rs              # 只做：初始化 → 解析参数 → 分发 → 退出码
│  │  ├─ lib.rs               # run(args) -> ExitCode（方便测试）
│  │  ├─ args.rs              # clap 定义（全局参数 + 子命令）
│  │  ├─ commands/            # 一个子命令一个文件：mod.rs  exec.rs  resume.rs  sessions.rs  doctor.rs …
│  │  └─ output.rs            # 人类可读 / --json
│  └─ tests/                  # assert_cmd 端到端测试
├─ tui/                       # moros-tui：终端界面（bin 名 moros-tui）
│  ├─ Cargo.toml
│  ├─ src/
│  │  ├─ main.rs              # 终端初始化 / 还原（panic hook）、启动事件循环
│  │  ├─ lib.rs
│  │  ├─ app/                 # 状态与更新（不写渲染）：state.rs  update.rs  action.rs  command.rs  keymap.rs
│  │  │  ├─ runtime.rs        # 订阅 moros-core 事件（tokio）
│  │  │  └─ approval.rs  question.rs   # 审批 / 提问交互桥
│  │  ├─ ui/                  # 渲染：只读状态画 Frame
│  │  │  ├─ layout.rs  theme.rs
│  │  │  ├─ pages/            # 对话、会话列表、设置、模型 / 供应商、MCP、技能……
│  │  │  ├─ panels/           # 侧栏、输入框、状态栏、审批条、弹窗
│  │  │  └─ widgets/          # markdown.rs  card.rs  list.rs  table.rs  toast.rs  scroll.rs
│  │  └─ term/                # 终端适配：事件流、按键、粘贴、图片协议、剪贴板、颜色能力
│  └─ tests/
├─ desktop/                   # Tauri 2 桌面端（TS 工程根在这里）
│  ├─ package.json / vite.config.ts / tsconfig.json / index.html
│  ├─ src/                    # React 19 + TS 渲染层（原 packages/desktop/src 原样搬入）
│  │  ├─ api/  assets/  components/  hooks/  i18n/  store/  types/  utils/  views/
│  │  ├─ App.tsx  main.tsx
│  │  ├─ bridge/tauri.ts      # 新增：适配原 window.moros 接口
│  │  └─ bindings.ts          # 新增：tauri-specta 生成，勿手改
│  ├─ src-tauri/              # Rust 宿主 crate：moros-desktop
│  │  ├─ Cargo.toml
│  │  ├─ build.rs / tauri.conf.json / capabilities/ / icons/
│  │  └─ src/
│  │     ├─ main.rs           # 只调 moros_desktop::run()
│  │     ├─ lib.rs            # Tauri Builder：插件、状态、invoke_handler、窗口
│  │     ├─ state.rs          # AppState（MorosCore + 会话 / 队列 / 窗口状态）
│  │     ├─ error.rs          # RpcError 与转换
│  │     ├─ events.rs         # PushMessage → emit / ipc::Channel
│  │     ├─ commands/         # 一个领域一个文件：mod.rs  app.rs  window.rs  project.rs  git.rs  session.rs
│  │     │                    #   chat.rs  approval.rs  settings.rs  models.rs  skills.rs  trust.rs  mcp.rs
│  │     │                    #   attachments.rs  diagnostics.rs
│  │     └─ host/             # 原 core-host.ts 的宿主侧胶水：chat.rs  queue.rs  push.rs  workspace.rs  git.rs  trace.rs
│  └─ tests/                  # 渲染层测试（vitest）
└─ packages/                  # 旧 TS 代码，仅迁移期存在，阶段 5–6 删除
```

约定：

* 一个顶层目录 = 一个 crate 或一个应用，边界就是依赖边界：`cli → core`、`tui → core`、`desktop/src-tauri → core`；`core` 不反向依赖它们。
* `core` 内部依赖方向：`services → loop / harness / session / tools / llm / … → events / config / support`；底层模块不引用上层模块。
* `core` 始终是**单个 crate**（`moros-core`），不拆 `moros-events`、`moros-session` 之类的小 crate，按职责分模块即可。对外只在 `core/src/lib.rs` 用 `pub use` 暴露 `MorosCore` 与公共类型，其余一律 `pub(crate)`。
* Rust 目录规范：模块入口用 `mod.rs`（或 `foo.rs` + `foo/` 子目录）；单元测试写在模块内 `#[cfg(test)] mod tests`；跨模块、走公开 API 的测试放 `core/tests/<领域>.rs`；测试夹具放 `core/tests/fixtures/`，公共 helper 放 `core/tests/common/mod.rs`。
* 原来 TS 的单文件模块按职责归位：`skills.ts / specs.ts / plans.ts / trust.ts / memory.ts` 各自成目录；`system-prompt.ts / instructions.ts` 归 `prompt/`；`review.ts` 归 `harness/`（它只服务高危动作审查）；`atomic-file / fs-error / guards / version` 归 `support/`。`core.ts` 拆出的领域服务统一放 `services/`。
* **迁移期间新旧并存**：旧 `packages/` 原样保留当参考实现（oracle），新代码直接写进 `core/`、`cli/`、`tui/`、`desktop/`，不再做“同目录 TS/Rust 共存、过一对删一对”。每迁完一块，到阶段 5 一次性删对应旧目录。
* `desktop/` 遵循 Tauri 2 标准布局：前端 `src/` + Rust 宿主 `src-tauri/`（别改名成 `frontend/`、`backend/`）；`src-tauri/src` 只放胶水，业务逻辑全在 `core/`。
* 根目录不再放 JS 工程文件：`package.json`、tsconfig、vite、eslint、prettier、vitest 配置全部收进 `desktop/`；根只留 Cargo workspace 与仓库级配置。

***

## 5. 数据契约（磁盘上的东西一律不动）

这是整个重构最关键的约束：**Rust 写出来的文件，旧 TS 版必须能读；旧 TS 版写的文件，Rust 版必须能读。**



| 数据      | 位置                                                                                                         | 现状要点（Rust 侧照抄）                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| ------- | ---------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 配置      | `~/.moros/config.toml`                                                                                     | 顶层 provider/model/approval/compact\_model/review\_model、`[trusts]` 等；旧键剥离策略不变                                                                                                                                                                                                                                                                                                                                                                                   |
| 供应商     | `~/.moros/providers.json`                                                                                  | 多供应商、多模型；apiKey 支持 `${ENV}`、`!command`、明文；远程缺凭据标记不可用，本地 loopback 可空                                                                                                                                                                                                                                                                                                                                                                                             |
| 会话事件流   | `~/.moros/sessions/<项目哈希>/<会话ID>/stream.jsonl`                                                             | append-only，唯一事实源；旧布局 `sessions/<id>/events.jsonl` 仍要能读                                                                                                                                                                                                                                                                                                                                                                                                         |
| 事件格式    | 每行一条 JSON                                                                                                  | `{ seq, ts, corr?, type, payload }`，31 种 `type`（完整清单见 `core/src/events/schema.rs` 的 `EVENT_TYPES`） |
| 会话 ID   | 26 字符 ULID                                                                                                 | 旧 17 位时间戳会话 ID 仍可恢复                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| 会话锁     | 会话目录下 `session.lock`                                                                                       | 记录 PID + 进程内令牌；抢占 / 过期规则不变                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| 快照      | 内容寻址对象库 `objects/<sha256前2位>/<其余>`                                                                         | SHA-256 校验 + zlib deflate 压缩（`flate2` 的 zlib 格式，不能用 raw deflate）；每会话一份索引；before/after/rollback 记录结构不变                                                                                                                                                                                                                                                                                                                                                           |
| 附件      | 会话附件目录                                                                                                     | 图片元数据进事件、二进制单独存；来源 URL 记入元数据                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| 会话导出    | JSON / Markdown / 自包含 HTML                                                                                 | 输出格式与原实现逐字一致（用快照测试兜）                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| 模型目录    | 现 `model-catalog/snapshot.ts`                                                                              | 2.9 万行生成数据：转成 `snapshot.json` 放到 `core/src/config/model_catalog/`，用 `include_str!` 嵌入，**不要手写翻译**                                                                                                                                                                                                                                                                                                                                                                                                                 |
| 技能 / 指令 | `~/.moros/skills/`、`~/.agents/skills/`、`~/.codex/skills/`、`~/.claude/skills/`、`.moros/skills/`、`AGENTS.md` | 扫描规则、信任门槛、32KB 截断不变                                                                                                                                                                                                                                                                                                                                                                                                                                             |

配套做法：



* 从现有测试和本机真实 `~/.moros` 数据里收集一批脱敏样本（各种事件、新 / 旧会话、配置、快照索引、导出结果），放进 `core/tests/fixtures/`，写成 Rust 的 golden 测试。

* Rust 的 serde 结构体要保证 JSON 字段名、可选字段省略规则、`null` 与缺省的区别和 TS 输出一致。



***

## 6. 接口契约（桌面 UI ↔ Rust）

### 6.1 保持 `window.moros` 不变

渲染层 130 处调用全部走 `DesktopBridge` 接口。做法：



1. Rust 侧用 Tauri 命令实现全部 120 个通道，命令按领域分组（见 6.2）。

2. 用 **tauri-specta**（specta + specta-typescript）从 Rust 命令自动生成 TS 类型和调用函数到 `desktop/src/bindings.ts`（OpenIDEA 同款做法，固定版本号，生成物进仓库）。如果 specta 2 的 rc 版本出问题，退回手写 TS 类型 + `invoke` 封装，不影响进度。

3. 渲染层里新增一层薄适配 `desktop/src/bridge/tauri.ts`：实现原来的 `DesktopBridge` 接口 —— 每个方法内部调生成的命令，把结果包成原来的 `RpcResult<T>`（`{ ok: true, value }` / `{ ok: false, error: { code?, message } }`）；`onPush` 订阅 Tauri 事件后按原来的 `PushMessage` 结构回调。

4. 渲染层的 `desktop/src/api/`、页面、组件一行不改。类型 `DesktopBridge` 可以继续引用新生成类型。

### 6.2 命令分组（120 个通道按领域归并）



| 领域             | 代表命令                                                                                                                                                                                                                    | 来源（现在在哪）                                              |
| -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------- |
| 应用 / 窗口        | appState、windowMinimize/Maximize/Close/State/SetTheme、sidebarSetWidth、panelSetWidth                                                                                                                                     | `main/index.ts`、`core-host.ts`                        |
| 项目 / 工作区 / Git | openProject、selectProjectDialog、registerProject、forgetProject、workspaceList/Read/ReadBinary、prepareWorkspace、gitBranches、gitWorkspaceStatus、gitWorkspaceDiff、gitCheckout、openProjectFolder、openTerminal、copyProjectPath | `_workspace.ts`、`_git.ts`、`core-host.ts`              |
| 会话             | sessionsList/Create/Activate/Rename/Archive/Delete/Fork/Export/Replay/Events/Changes/ChangeStats/Checkpoint/Rollback/RollbackTask/Restore/Compact/Review、sessionPin、archived\*                                          | `core-host.ts` → `SessionManager` 等                   |
| 对话 / 队列        | chatSend、chatReplaceUserMessage、chatAbort、chatRetry、chatLive、chatQueue\*、messageFeedback、diffGet、traceGet                                                                                                               | `core-host.ts` → `AgentLoop`、`ToolPipeline`           |
| 审批 / 提问        | approvalRespond、userQuestionRespond、userQuestionDecline                                                                                                                                                                 | 现有 broker 机制                                          |
| 设置 / 模型 / 供应商  | settingsGet/Update、settingsUpsertProvider/Delete/Rename/RevealSecret/DiscoverModels/TestModel、modelsList、configSummary、sessionSelectModel/Effort/Approval、sessionSetPlan/Approve、spec\*、userInstructions\*              | `config/settings.ts`、`writer.ts`、`model-discovery.ts` |
| 技能 / 信任 / MCP  | skillsList、skillUpsert/Remove/Detail/Import、trustAccept/Deny、mcpStatus/Reconnect/Health/Server\*/Reload                                                                                                                 | `skills.ts`、`trust.ts`、`mcp/manager.ts`               |
| 附件 / 文件        | imagesPick、filesPick、fileReadPicked、imagesFromWorkspace、imagesFromBytes、attachmentRead                                                                                                                                  | `session/image-*.ts`、附件存储                             |
| 诊断             | doctor、auditQuery                                                                                                                                                                                                       | `core.ts`                                             |

旧方法名与命令名一一对应即可（保留一张映射表），方便对照迁移和排查。

### 6.3 消息推送与流式



* 现有的后端 → 前端推送（`PushMessage`：会话事件、流式文本、审批卡、提问卡、状态变化等）→ 用 Tauri `emit` 发事件，TS 适配层收拢后回调原 `onPush`。

* 高频流式增量（LLM 文本 / 推理增量）：先用事件；若实测有瓶颈，改用 Tauri `ipc::Channel<T>` 走流式通道。

* 原则：**前端只被动收推送，不轮询**。

### 6.4 错误信封



* Rust 命令返回 `Result<T, RpcError>`，`RpcError { code: Option<String>, message: String }`。

* TS 适配层把异常包装回原 `RpcResult` 的 `{ ok: false, error }`，渲染层现有的 `call()` 解包逻辑、错误码分支（会话忙、指令冲突、Git 错误、工作区错误等）全部照旧。

* 现有 `shared/errors.ts`、`run-error.ts` 里的错误码文案保持可读、可翻译。



***

## 7. 模块迁移映射（TS → Rust）



| 现有文件（packages/core/src/…）                                                                                                                                      | Rust 去向（按 §4 目录）                                | 要点                                                                                                                                                                        |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `events/schema.ts`、`events/audit-summary.ts`                                                                                                                   | `core/src/events/`                                 | serde tagged enum（`#[serde(tag = "type")]`），31 种事件；审计聚合逻辑照搬                                                                                                               |
| `session/event-store.ts`、`session-manager.ts`、`session-id.ts`、`session-title.ts`、`session-lease.ts`                                                            | `core/src/session/`                                | jsonl 追加写、ULID、项目哈希目录、`session.lock`、标题派生                                                                                                                                 |
| `session/snapshot-store.ts`、`attachment-store.ts`、`session-export.ts`                                                                                          | `core/src/session/`                                | sha256 + `flate2` zlib；导出 HTML/MD 用快照测试逐字比对                                                                                                                               |
| `session/image-file.ts`、`image-url.ts`                                                                                                                         | `core/src/session/` + `image` + `reqwest`          | 图片头校验、尺寸校验；URL 抓取沿用限制：仅 http/https、拒私网 / 回环 / 链路本地、重定向≤3 跳、单张 8MB、10s 超时                                                                                                  |
| `llm/client.ts`、`http.ts`、`sse.ts`、`retry.ts`、`messages.ts`、`adapter/{anthropic-messages,chat-completions,responses,google-generative-ai}.ts`                  | `core/src/llm/`                                    | 适配器手写移植（每个只有 150–200 行）；`reqwest`（rustls）+ `eventsource-stream`；重试 / 中断语义一致                                                                                               |
| `tools/*`（25 个文件：read/write/edit/glob/grep/bash/web-fetch/memory/skill/spec/plan/todo/ask-user/subagent-task/background-task/lsp/output-collector/tool-images） | `core/src/tools/`                                  | glob/grep 用 `ignore` + `globset` + `grep-searcher`；shell 用 `tokio::process`（Windows 的 `.cmd/.bat` 处理照 `cross-spawn` 行为）；HTML→MD 用 `htmd`；diff 用 `similar`                 |
| `harness/pipeline.ts`(777)、`risk.ts`(447)、`hooks.ts`(292)、`path-sandbox.ts`(231)、`policy.ts`、`command-text.ts`、`approval-scope.ts`、`types.ts`                  | `core/src/harness/`                                | **规则 1:1 移植，不 “顺手优化”**：denylist 8 条、risk 低 / 中 / 高规则、ask/auto/yolo 三档、会话放行前缀、路径沙箱规范化（含 Windows 大小写 / 符号链接）                                                                |
| `compaction/compactor.ts`                                                                                                                                      | `core/src/compaction/`                             | 触发阈值、摘要提示词、保留最近原文规则不变                                                                                                                                                     |
| `mcp/*`（manager/client/stdio-transport/http-transport/config）                                                                                                  | `core/src/mcp/`                                    | 先评估官方 `rmcp`；不合适就手写 JSON-RPC（MCP 子集很小）                                                                                                                                    |
| `lsp/*`（client/protocol/config）                                                                                                                                | `core/src/lsp/`                                    | `async-lsp`（tokio）                                                                                                                                                        |
| `config/*` 除 snapshot                                                                                                                                          | `core/src/config/`                                 | `toml` / `toml_edit` + `serde_json`；zod 校验改 serde + 手写校验，报错信息保持人类可读；`settings.ts` 并发写（乐观锁 / 原子写）不变                                                                        |
| `config/model-catalog/snapshot.ts`                                                                                                                             | `core/src/config/model_catalog/snapshot.json`    | 生成 TS → 生成 JSON，运行时 `include_str!` 解析                                                                                                                                     |
| `core.ts`（3236 行门面）                                                                                                                                            | `core/src/core.rs` + `core/src/services/` + 各领域模块                         | **按领域拆成 service**：SessionService / SettingsService / SkillService / SpecPlanService / McpService / TrustService / AttachmentService / DiagnosticsService…，`core.ts` 只留薄门面 |
| `skills.ts`、`specs.ts`、`plans.ts`、`instructions.ts`、`memory.ts`、`trust.ts`、`review.ts`、`system-prompt.ts`、`plans.ts`                                           | `core/src/{prompt,memory,skills,specs,plans,trust}/` 等                                  | 提示词文本原样保留；指令 / 技能 / 信任规则不变                                                                                                                                                |
| `loop/agent-loop.ts`(653)、`message-replay.ts`、`loop` 其余                                                                                                        | `core/src/loop/`                                   | 轮次上限、连续失败熔断、流式静默保护、取消语义一致                                                                                                                                                 |
| `workspace/files.ts`、`watch`、`diff/line-diff.ts`                                                                                                               | `core/src/workspace/`、`core/src/diff/`                  | `notify` 做监听；git 走本机 `git` 命令（与 “只调度本机环境” 的产品定位一致，不引入 `gix`）                                                                                                              |
| `desktop/src/main/core-host.ts`(2876)、`ipc.ts`(624)、`_git.ts`、`_workspace.ts`、`store.ts`、`trace.ts`、`index.ts`                                                 | `desktop/src-tauri/`                 | Tauri 宿主：`state.rs`、`commands/<domain>.rs`、`events.rs`；窗口 / 对话框 / 剪贴板 / 通知 / 外链等换插件                                                                                       |
| `desktop/src/preload/index.ts` + `shared/contract.ts`                                                                                                          | `desktop/src/bridge/tauri.ts` + `desktop/src/bindings.ts`（生成） | `DesktopBridge` 签名保留；`contract.ts` 的类型逐步改为引用生成类型                                                                                                                          |
| `packages/desktop/src` 渲染层其余部分（components/views/hooks/store/i18n/utils）                                                                                                 | **不动**                                        | 从 `packages/desktop/src` 原样搬入 `desktop/src`，只新增 `bridge/tauri.ts` 与 import 路径调整                                                                                                                                       |
| `packages/terminal/src/cli/*`、`src/tui/*` | `cli/`、`tui/` | 阶段 2 先做 `cli/` 最小入口；阶段 6 用 ratatui 重写 `tui/` |

Electron → Tauri 能力对照（阶段 4 逐项过验收表）：



| Electron 用法                            | Tauri 2 替代                                     |
| -------------------------------------- | ---------------------------------------------- |
| `dialog.showOpenDialog` 等              | `tauri-plugin-dialog`                          |
| `clipboard`                            | `tauri-plugin-clipboard-manager`               |
| `Notification`                         | `tauri-plugin-notification`                    |
| `shell.openExternal` / 打开文件夹 / 资源管理器定位 | `tauri-plugin-opener` + 自写 reveal 命令           |
| 窗口最小化 / 最大化 / 关闭 / 状态 / 主题 / 标题        | Tauri Window API + `tauri-plugin-window-state` |
| 单实例                                    | `tauri-plugin-single-instance`                 |
| 拖入文件                                   | Tauri drag-drop 事件                             |
| 自动更新（如需要）                              | `tauri-plugin-updater`（可后置）                    |



***

## 8. Rust 依赖选型（简表）



| 用途            | 选型                                                                          |
| ------------- | --------------------------------------------------------------------------- |
| 序列化           | `serde`、`serde_json`、`toml`、`toml_edit`                                     |
| 异步运行时         | `tokio`（全仓库唯一运行时）；取消用 `tokio-util::CancellationToken`                       |
| 错误 / 日志       | `thiserror`、`tracing` + `tracing-subscriber`                                |
| HTTP / SSE    | `reqwest`（rustls）、`eventsource-stream`、`backon` 或手写重试                       |
| 搜索 / 匹配       | `ignore`、`globset`、`grep-searcher`、`grep-regex`、`regex`、`regex-syntax`      |
| 文本 /diff      | `similar`、`unicode-segmentation`、`unicode-width`                            |
| 压缩 / 哈希 / 编码  | `flate2`（zlib-rs）、`sha2`、`base64`、`hex`                                     |
| 图片            | `image`（头部与尺寸校验）                                                            |
| HTML→Markdown | `htmd`                                                                      |
| 文件监听          | `notify`                                                                    |
| 协议            | `async-lsp`；MCP 用 `rmcp` 或手写 JSON-RPC                                       |
| 时间 / ID       | `jiff` 或 `chrono`、`ulid`、`uuid`                                             |
| 桌面            | `tauri` 2.x + 官方插件；`tauri-specta` + `specta` + `specta-typescript` 生成 TS 绑定 |
| 测试            | 内置 `#[test]` / `#[tokio::test]`、`insta` 快照、`wiremock` 模拟 LLM 接口、`tempfile`  |

crate 命名：`moros-core`（`core/`）、`moros-cli`（`cli/`，bin 名 `moros`）、`moros-tui`（`tui/`，bin 名 `moros-tui`）、`moros-desktop`（`desktop/src-tauri/`）。工程约定（参考 Grok Build / OpenIDEA）：edition 2024、`rust-toolchain.toml` 固定工具链、`rustfmt.toml`、`clippy.toml`；release 用 `lto = "thin"`、`codegen-units = 1`；dev 给依赖开 `opt-level = 2`。
### 写法约定（从 Grok Build 源码学到的）

1. **类型即契约**：事件、工具参数、工具结果、配置全部用 serde 类型描述。事件用 `#[serde(tag = "type", rename_all = "snake_case")]` 的 enum，可选字段加 `skip_serializing_if`；工具参数 derive `JsonSchema`（schemars）自动生成给模型看的 schema，不手写；枚举/字段的序列化标签用测试钉死，防止改字段名破坏兼容。
2. **trait 给默认实现，工具只写差异部分**：Grok Build 的 `Tool` trait 只强制 `id` / `description` / `run`（或流式 `execute`），其余全有默认值；阻塞工具用 `terminal_only` / `deferred_terminal` / `with_progress` 拼流。内部用带关联类型（`type Args`、`type Output`）的强类型 `Tool`，只在边界用 `ToolDyn` 擦除；`serde_json::Value` 只出现在 JSON-RPC 边界。
3. **热路径不用 `#[async_trait]`**：泛型 trait 用原生 `async fn`（RPITIT，返回 `impl Future + Send`），避免每次调用堆分配装箱；只有需要 `dyn` 的对象安全边界才用 `#[async_trait]`。
4. **日志/事件写入极简**：`Arc<Inner>` + `Mutex<Option<File>>` 实现 `Clone + Send + Sync`；每条事件 `serde_json::to_vec`（一次分配）+ 换行 + `write_all`；写失败用 `AtomicBool` 只告警一次；测试用 noop writer；用编译期断言测试锁住 `Send + Sync + Clone`。
5. **crate 级 lint 管住隐患**：协议/核心 `#![forbid(unsafe_code)]`；处理路径/切片/文本的模块 `#![deny(clippy::indexing_slicing)]`；`#![warn(unreachable_pub)]`。
6. **测试贴着代码**：模块内 `#[cfg(test)] mod tests`，重点是序列化格式 round-trip 和标签固定；并行测试改环境变量要用全局锁 + RAII 恢复。
7. **一个工具一个目录、小文件**：按 `implementations/<tool_name>/mod.rs` 起步，辅助拆 `image.rs` / `metadata.rs` / `pdf.rs`；内部符号 `pub(crate)`，对外只导出必要的。
8. **用成熟库，不手写基础设施**：serde、schemars、strum、futures、ignore/globset、similar 等，它们省掉的正是几千行手写解析、校验、匹配代码。



***

## 9. 分阶段实施计划

工期是单人粗估，按实际速度调整；每一阶段都必须 “Rust 测试全绿 + 旧数据兼容” 才进下一阶段。

### 阶段 0：契约与骨架（约 0.5–1 周）



* 根新增 `Cargo.toml`（workspace，`members = ["core", "cli", "tui", "desktop/src-tauri"]` 一次写全，后三个先放最小骨架能 `cargo check`）、`rust-toolchain.toml`、`rustfmt.toml`、`clippy.toml`。

* 新建 `core/`：`Cargo.toml` + `src/lib.rs`，按 §4 建好模块目录（`events/ session/ config/ llm/ tools/ harness/ loop/ compaction/ mcp/ lsp/ workspace/ diff/ prompt/ memory/ skills/ specs/ plans/ trust/ support/`）；`cli/`、`tui/`、`desktop/src-tauri/` 各放一个最小 `main.rs` 骨架。

* 配 CI（`windows-latest` + `ubuntu-latest`）：`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`。

* 把 `events/schema.ts` 的 31 种事件翻成 Rust serde 类型。

* 收集兼容样本入库：事件样本、新 / 旧会话目录、`config.toml`、`providers.json`、快照索引、导出结果。

* 写第一批测试：所有样本读入 → 再写出 → JSON 结构等价。

**验收**：`cargo test` 绿；事件 / 会话样本 round-trip 全部通过。

### 阶段 1：配置、会话存储、Harness 规则（约 1–2 周）



* 迁（落位按 §4 目录）：`support/`（atomic_file、fs_error；guards 由 serde_json::Value 原生区分，不单独迁移）、`diff/line_diff`、`config/*`（loader / schema / writer / settings / secrets / model_ref / model_discovery / model_catalog）、`trust/`、`session/`（session_id、event_store、session_lease、snapshot_store、attachment_store、session_title）。

* 迁：`harness/path-sandbox.ts`、`command-text.ts`、`risk.ts`、`policy.ts`、`pipeline` 里的 denylist 与 approval-scope。

* 对应平移这些测试：`config-writer`、`config-models`、`model-catalog`、`model-ref`、`model-discovery`、`settings-concurrency`、`event-store`、`session-list`、`session-lease`、`session-title`、`trust`、`atomic-file` 等。

**验收**：上述测试 Rust 版全绿；Rust 能直接加载并正确读出现有 `~/.moros` 下的配置与旧会话。

### 阶段 2：工具 + LLM + 压缩（约 2–3 周）



* 迁 `workspace/files.ts` 与文件监听；迁全部工具与 `OutputCollector`、`tool-images`、后台任务、子代理管理器。

* 迁 `llm/*` 全层：消息校验、HTTP、SSE 解析、重试、4 个协议适配器；图片数量 / 体积限制。

* 迁 `compaction/compactor.ts`、`review.ts`。

* 在 `cli/` 做最小 headless 入口（`moros exec`：读 prompt → 走一轮对话 → 输出结果），既是端到端测试载体，也接管原 `packages/terminal/src/cli` 的单次执行场景。

**验收**：`read-tool`、`web-fetch`、`tool-output-collector`、`llm-stream`、`sse`、`provider-error`、`provider-models`、`test-model`、`ask-user`、`background-task`、`subagent-task`、`skill-tool`、`compactor`、`review` 等测试的 Rust 对应版全绿；wiremock 模拟四种协议 + mock SSE 流跑通一轮工具调用。

### 阶段 3：Harness 管线 + 会话编排 + core 门面（约 2–3 周）



* 迁 `harness/pipeline.ts`、`hooks.ts`、broker（审批 / 提问）、`harness/types.ts`。

* 迁 `skills`、`specs`、`plans`、`instructions`、`memory`、`system-prompt`、`agent-loop`、`message-replay`、`session-manager`、`session-export`、`session-manager` 恢复逻辑、检查点与回滚。

* 把 `core.ts` 按领域拆成 service 放进 `core/src/services/`，只留薄门面 `core/src/core.rs`；`core/src/lib.rs` 只 `pub use` 门面与公共类型。

* 迁 `mcp/*`、`lsp/*`。

**验收**：core 的 63 个测试文件对应的用例全绿；用 mock LLM 完整走通：新建会话 → 对话 → 工具调用 → 三档审批 → 快照 → 回滚 → 压缩 → 导出 → 分叉 → 回放，且产出的 `stream.jsonl` 与 TS 版参考输出一致（差分比对）。这一步完成即代表 “Rust 底层可用”。

### 阶段 4：Tauri 桌面宿主（约 2–3 周）



* 把 `packages/desktop` 整包搬到 `desktop/`（Electron 的 `src/main`、`src/preload` 暂留作对照）；在 `desktop/src-tauri/` 建 Tauri 2 宿主 crate（`moros-desktop`，依赖 `../../core`），代码按 §4 分：`state.rs`、`error.rs`、`events.rs`、`commands/<领域>.rs`、`host/<领域>.rs`。

* 接入官方插件：dialog、clipboard-manager、notification、opener、window-state、single-instance（见 §7 对照表）。

* 迁 `core-host.ts` / `ipc.ts` / `_git.ts` / `_workspace.ts` / `store.ts` / `trace.ts` 中属于宿主的逻辑；`main/index.ts` 的窗口创建与菜单。

* tauri-specta 生成 `desktop/src/bindings.ts`；新增 `desktop/src/bridge/tauri.ts` 适配原 `DesktopBridge`；`window.moros` 签名不变，渲染层零改动或仅改 import。

* 打包：`tauri build`，产出 Windows 安装包（JS 脚本收进 `desktop/package.json`，保留 `dev / build / smoke` 语义，底层换成 Tauri CLI）。

**验收**：Tauri 桌面应用构建成功并能启动；主流程逐项手测 / 冒烟通过：打开项目并信任 → 新建会话 → 流式对话 → 审批 / 提问 → 文件树 / Diff / 轨迹 → 设置 / 供应商 / 模型 → 技能 / MCP → 归档 / 恢复 / 导出 → 打开一条旧 `stream.jsonl` 会话并继续对话；desktop 中属于主进程逻辑的测试已迁成 Rust 测试并全绿，渲染层测试照旧通过。

### 阶段 5：切换与清理（约 1 周）



* 默认入口切到 Tauri（`desktop/src-tauri` + `desktop/src` 渲染层）；删除 `desktop/src/main`、`desktop/src/preload` 和 `electron`/`electron-vite`/`electron-builder` 依赖。

* 删除整个 `packages/core` 与 `packages/desktop`（TS 参考实现完成使命，功能已由 `core/`、`desktop/` 覆盖）。

* 根目录 JS 工程收进 `desktop/`（`package.json`、tsconfig、vite、eslint、prettier、vitest 配置），根只留 Cargo workspace；更新 CI、README、AGENTS.md。

### 阶段 6：TUI 与 CLI 收尾（约 2–3 周，可独立排期）

* `cli/` 补齐子命令（exec / resume / sessions / doctor 等），对应原 `packages/terminal/src/cli`。
* `tui/` 用 `moros-core` + ratatui / crossterm 重写原 `packages/terminal/src/tui`；代码按 §4 分 `app/`（状态与更新）、`ui/`（渲染）、`term/`（终端适配）。
* 原 terminal 的 5 个测试文件迁成 Rust 测试。
* 删除 `packages/terminal`，此时整个 `packages/` 目录消失。

**验收**：终端主流程（对话、流式、审批 / 提问、会话列表、模型切换、设置）可用；原 terminal 测试逐条对过。
**完成标准（Definition of Done）**



1. 桌面端在 Windows 上不安装 Node/Electron 也能运行。

2. 旧 `~/.moros` 数据（会话、配置、快照、技能）全部可读可写，无迁移脚本。

3. core 全部能力有 Rust 测试覆盖（原 63 个测试文件的用例矩阵逐条打勾）。

4. 仓库里只剩一套核心实现（Rust），一套 UI 实现（TS）。

5. 安装包体积、启动时间、空闲内存有前后对比数据。

6. 目录结构与 §4 一致：根下只有 `core/`、`cli/`、`tui/`、`desktop/`，`packages/` 已删除。

### TUI 处置（已定：A + C）



| 选项                                          | 说明                   | 建议          |
| ------------------------------------------- | -------------------- | ----------- |
| A. 用 `moros-core` + ratatui 在 `tui/` 重写（阶段 6） | 与目标目录一致，旧 `packages/terminal` 只作参考 | **推荐** |
| B. 保留旧 `packages/terminal` + 旧 TS core | 长期维护两套 core，且 `packages/` 删不掉 | 不推荐 |
| C. `cli/` 先做最小 headless（`moros exec`） | 阶段 2 就落地，既是测试入口也承接脚本场景 | 阶段 2 执行 |



***

## 10. 测试与质量门禁



1. **用例矩阵**：把 core 63 个、desktop 46 个测试文件列成清单，逐个标注 “已迁 Rust / 留在 TS / 废弃（写明原因）”，迁移进度以此为准。

2. **迁移方式**：先看 TS 测试 → 在 Rust 写同一组断言 → 通过后才删对应 TS 代码；TS 实现在阶段 5 之前一直是参考实现（oracle）。

3. **兼容性测试**：固定 fixtures + golden 输出（`insta`）；任何 JSON 输出格式变化都要显式评审。

4. **端到端**：

* 核心层：wiremock 模拟 LLM，用 headless 入口自动跑完整回合（工具调用、审批、回滚、压缩、导出）。

* 桌面端：保留 mock 端到端冒烟脚本（用 Tauri 构建产物）；交互细节辅以手测清单。

1. **CI 门禁**（Windows 必跑）：`cargo fmt --check`、`cargo clippy -D warnings`、`cargo test --workspace`；`desktop/` 下跑 `tsc --noEmit`、`vitest run`、`vite build`、`tauri build`。

2. **性能基线**：记录并对比 Electron 版 vs Tauri 版的安装包大小、冷启动时间、空闲内存 / CPU（用同一台机器测，结果放 `docs/`）。



***

## 11. 风险与对策



| 风险                                                       | 影响              | 对策                                            |
| -------------------------------------------------------- | --------------- | --------------------------------------------- |
| 旧数据兼容性出偏差（字段可选性、换行、编码）                                   | 用户会话打不开，最严重     | 兼容语料 + round-trip 测试 + TS 参考实现差分；只增不改格式       |
| 行为规则移植走样（risk 分级、denylist、命令分词、审批作用域、Windows `.cmd`）     | 审批行为不一致，安全或体验问题 | 这些规则 1:1 照测试移植，不 “优化”；每个规则改动都走评审              |
| Electron 与 Tauri 能力差异（对话框、剪贴板、通知、窗口状态、单实例、外链、资源管理器定位、拖拽） | 桌面端功能缺失         | §7 对照表逐项验收；缺的能力先写最小 Rust 命令补齐                 |
| WebView2 在个别老 Windows 上缺失                                | 装完打不开           | 打包配置带 WebView2 bootstrapper；README 写明要求       |
| `tauri-specta`/`specta` 仍是 rc 版本                         | 绑定生成不稳          | 固定版本、生成物进仓库；不行就退回手写 TS 类型 + invoke 封装         |
| Windows 工程细节（长路径、文件占用、防病毒扫描拖慢编译、链接内存）                    | 开发效率、CI 偶发失败    | Windows CI 从阶段 0 开始；release 用 thin LTO；构建缓存分离 |
| 范围蔓延（边重构边加功能 / 改 UI）                                     | 永远迁不完           | 重构期禁止改行为；新需求一律另开分支                            |
| TUI 一直推后，`packages/terminal` 与旧 TS core 长期滞留 | 仓库长期两套实现 | `cli/` 阶段 2 先落地，`tui/` 骨架阶段 0 建好，阶段 6 重写并删除 `packages/terminal` |
| 进度低估                                                     | 拖延              | 每阶段独立可交付、可暂停；阶段 3 结束即可评估是否继续                  |



***

## 12. 里程碑清单



* [ ] **M0** Cargo workspace（`core/`、`cli/`、`tui/`、`desktop/src-tauri/` 四个成员骨架）可构建，CI 双平台绿；31 种事件与兼容语料 round-trip 通过

* [ ] **M1** 配置 / 会话存储 / 快照 / 沙箱 / 风险规则的 Rust 测试全绿；可读真实旧配置与会话

* [ ] **M2** 工具层与 4 个 LLM 适配器全绿；headless 能对 mock LLM 跑通工具调用

* [ ] **M3** `moros-core` 全部用例全绿；完整回合产物与 TS 参考输出一致（Rust 底层完成）

* [ ] **M4** Tauri 桌面跑通主流程；`window.moros` 适配层完成；渲染层测试照旧通过

* [ ] **M5** Electron 与 TS core 删除（`packages/core`、`packages/desktop` 移除，`desktop/` 独立）；Windows 安装包产出；性能对比数据归档；文档更新

* [ ] **M6** `tui/`、`cli/` 替代 `packages/terminal`，`packages/` 删除，仓库结构与 §4 一致