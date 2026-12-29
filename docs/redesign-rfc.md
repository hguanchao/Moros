# Moros 重设计 RFC（功能 100% 等价约束下）

> 状态：讨论稿 / 规划文档，未开始实施。前置依据见 `docs/engineering-baseline.md`。

## 1. 结论摘要

- 当前规模：650 个源码文件 / 233,475 行（全部源码含测试）；其中测试代码约 10 万行，生产代码约 13 万行。
- **「性能提升 100 倍」**：空闲 CPU 已从 8.6% 修到 0.026%（整机 12 核），不存在再快 100 倍的空间；冷启动约 400–500 ms，主要耗时在 WebView2 初始化，100 倍即 4 ms 内完成 Tauri 窗口创建，技术上不可达。现实目标是消除剩余热点，把冷启动稳定在 ≤400 ms、空闲 CPU ≤0.2%、内存不增长。
- **「代码量砍 90% 且功能一个不能少」**：90% 即 ≤23,350 行。仅现有测试代码就约 10 万行，生产代码约 13 万行；在不删功能、不删测试的前提下，该目标与「功能 100% 不变」直接矛盾，**无法诚实达成**。
- 本 RFC 给出可诚实执行的重设计路线：**功能 100% 等价的激进重构**，现实目标是总代码量降至约 153,000–178,000 行（下降 24%–35%，估算 ±20%），同时改善模块边界、生成重复契约、降低单文件复杂度并保证性能不退化。
- 若必须把 90% 当作硬指标，只能二选一：**缩减产品范围**（例如砍掉桌面端/TUI/LSP/MCP 等大块能力）或**改变统计口径**（只算核心手写生产代码、不计测试与生成代码）。这需要产品决策，不能由工程侧偷偷完成。

## 2. 现状盘点

### 2.1 面积与文件分布（`scripts/code-metrics.mjs`）

| 区域 | 文件数 | 行数 | 说明 |
| --- | ---: | ---: | --- |
| `core/` | 218 | 118,288 | 唯一业务逻辑层，含大量单元/集成测试 |
| `cli/` | 1 | 830 | 单一 `main.rs`，参数解析 + exec/doctor/sessions + 拉起 TUI |
| `tui/` | 79 | 41,741 | ratatui/crossterm 自绘终端界面 |
| `desktop/src-tauri/` | 46 | 19,650 | Tauri 命令层 + host 适配 + 测试 |
| `desktop/src/` | 254 | 44,194 | React 渲染层 |
| `desktop/tests/` | 52 | 8,772 | Vitest 测试 |
| 合计 | 650 | 233,475 | — |

### 2.2 主要结构性问题

1. **超大单体文件**
   - `core/src/services/session.rs` 6,535 行：会话生命周期、租约协调、模型目录、配置摘要、活动状态、检查点、审批/问答转发等混在一起。
   - 桌面端 `Transcript.tsx` 1,914 行、`ChatPage.tsx` 1,783 行、`Composer.tsx` 1,391 行、`ProvidersTab.tsx` 1,208 行、`state.tsx` 1,181 行。
   - `core/src/harness/pipeline.rs` 1,801 行；`tools/builtins/background_task.rs` 1,476 行。
2. **重复契约与手写镜像**
   - Rust 侧事件/命令结构 → `desktop/src/shared/core-types/*.d.ts`（约 1,650 行手写/生成声明）+ `desktop/src/shared/contract.ts`（798 行）。
   - Tauri `commands/*` 与 `host/*` 分层存在大量相似转发函数，容易新增一个命令要改 3–4 处。
3. **工具平台重复样板**
   - 22 个内置工具各自处理参数解析、结果截断、图片收集、审批/沙箱/路径校验、错误格式；`tools/` 区域 14,257 行。
   - 缺少统一 `ToolSpec` 描述（名称、schema、只读/危险级别、审批策略、输出上限），策略分散在 harness 与各工具里。
4. **配置与文案多处维护**
   - 配置加载、校验、默认值、写回（`config/` 5,000 行）与桌面设置页、i18n 文案分别维护字段清单。
5. **TUI 自绘协议体量大**
   - `tui/` 4.1 万行中相当比例用于选择/高亮/链接/折叠/样式解析等底层细节，缺少统一的「渲染原语 + 快照」约束。
6. **测试体量接近生产代码**
   - 大量逐分支重复用例可改为表驱动、属性测试、黄金回放，但压缩空间有限（估算测试可从 ~10 万降到 ~6–7 万行）。

### 2.3 不能动的边界（来自 `AGENTS.md` 与本轮澄清）

- 顶层只保留 `core/`、`cli/`、`tui/`、`desktop/` + Cargo workspace。
- `core/` 仍是唯一业务逻辑实现；`cli/`、`tui/`、`desktop/src-tauri/` 只做适配与展示。
- 前端只通过 `desktop/src/bridge/tauri.ts` 的 Tauri IPC 契约访问 Rust；`core-types` 只做类型声明，不写运行时逻辑。
- 所有现有功能（会话、事件流、租约、快照/回滚、MCP、LSP、技能、计划/规格、后台任务、子代理、桌面 UI、TUI、CLI）100% 保留。

## 3. 重设计原则

1. **契约先行**：先冻结对外行为（CLI 输出、Tauri 命令、事件 schema、会话落盘格式），再动内部结构。
2. **单一事实源**：类型、默认值、工具元数据、事件 schema 只定义一次，其余由生成或派生得到。
3. **薄适配层**：命令/视图只做参数映射与展示；业务状态机收敛到 `core` 内聚模块。
4. **小模块 + 明确所有权**：单文件目标 ≤800 行（硬上限 1,200 行），超过即拆分；每个模块单一职责。
5. **删除优于新增**：每次重构以「净删行数」为完成标准之一，不再叠一层包装。
6. **可验证**：每个阶段都有黄金会话回放、前端快照/交互测试、性能门禁三项出口条件。

## 4. 目标架构

### 4.1 `core/` 内部分层（不新增顶层目录）

```
core/src/
  domain/        # 纯数据与规则：session/events/plan/spec/compaction/diff
  app/           # 用例编排：turn runner、approval/question broker、session use-cases
  infra/         # 外部边界：llm providers、mcp、lsp、storage、config、workspace
  tools/         # 工具平台：ToolSpec 注册表 + builtins
  api/           # 对 cli/tui/desktop 的稳定 facade（保留现有 pub use 兼容路径）
```

- 现有 `core/src/services/session.rs` 按职责拆为：
  - `app/session_lifecycle.rs`（创建/恢复/归档/删除/分页）
  - `app/session_lease_coordinator.rs`（租约协调与活动状态）
  - `app/model_catalog.rs`（模型列表/选择）
  - `app/config_summary.rs`（配置摘要）
  - `app/session_run.rs`（运行会话、审批/问答转发、检查点）
- 对外 re-export 保持路径兼容，先用新模块实现、旧文件变薄壳，最后删除壳。

### 4.2 工具平台统一

- 定义 `ToolSpec`：`name`、`description`、`input_schema`、`risk`（只读/写/执行/网络）、`approval_policy`、`max_output_bytes`、`supports_images`。
- 注册表集中生成工具列表、schema 与前端展示元数据。
- 把路径沙箱、输出截断、结果图片收集、错误归一化上收到 `tools/pipeline` 统一实现；内置工具只保留核心逻辑。
- 预计 `tools/` 可缩减 25%–35%，且新增工具只需实现一个结构体 + 一个执行函数。

### 4.3 配置与类型生成

- `core/src/config` 的 schema 作为唯一来源，通过 build script / 代码生成产出：
  - 默认值与校验；
  - 桌面端设置页字段描述与 TS 类型；
  - 配置写入白名单。
- Rust → TS 契约（事件、命令入参/出参、会话/检查点结构）用生成器（如 `specta`/`ts-rs` 或自研 JSON Schema 生成）替换手写镜像：
  - 目标删除 `core-types/*.d.ts` 与 `contract.ts` 中 60%+ 手工声明；
  - 保留 `bridge/tauri.ts` 为唯一 IPC 入口。
- 预计减少 2,500–4,000 行重复/易漂移代码。

### 4.4 桌面端结构

- 路由级懒加载 + 现有 vendor 分包：首屏只加载聊天壳，设置/变更/Trace/文件页按需加载。
- 按功能拆 `ChatPage`：
  - `features/chat/session-header`、`message-list`、`composer`、`search`、`approval`、`questions`、`spec-review`；
  - 状态集中在 `store/` 的领域切片，组件只读选择器，减少 props 透传。
- `Transcript.tsx` 拆为虚拟列表容器 + 消息渲染器 + 折叠/分组策略；Markdown 渲染单独 memo 化。
- 统一基础组件与样式 token，合并相似 CSS；目标 `desktop/src` 减少 20%–30%。

### 4.5 TUI 结构

- 固定三层：`term/`（输入输出）→ `app/`（状态机与 reducer）→ `render/`（纯函数视图模型）。
- 抽取公共渲染原语（单元格样式、行裁剪、文本测量、选区映射），去掉逐调用点重复处理。
- 用黄金快照测试覆盖关键页面布局，替换重复单测；目标 `tui/` 减少 20%–30%。

## 5. 代码量目标测算（估算，±20%）

| 区域 | 现状 | 目标区间 | 主要手段 |
| --- | ---: | ---: | --- |
| `core/` | 118,288 | 75,000–85,000 | 拆 6.5k 单体、工具平台去样板、表驱动/属性测试替代重复用例 |
| `cli/` | 830 | 700–850 | 参数解析小幅整理 |
| `tui/` | 41,741 | 29,000–34,000 | 公共渲染原语、合并重复视图逻辑、快照测试 |
| `desktop/src-tauri/` | 19,650 | 12,000–15,000 | 命令/host 分层合并、宏生成转发、类型派生 |
| `desktop/src/` | 44,194 | 30,000–35,000 | 拆大组件、生成契约类型、样式去重 |
| `desktop/tests/` | 8,772 | 6,000–8,000 | 合并重复用例、保留关键交互覆盖 |
| 合计 | 233,475 | 152,700–177,850 | 下降约 24%–35% |

**为什么到不了 23,350 行**：

- 23,350 行低于现状 `core/` 生产代码的估计下限，也低于现有测试代码的 1/4；保留功能与测试就必然超过。
- 即使把生产代码压缩 45%（13 万 → 7.2 万），加测试后仍约 13 万行，距离 90% 目标差约 5.5 倍。
- 因此工程上可承诺的是「同功能下显著精简（约 25%–35%）」，而不是 90%。

## 6. 迁移阶段与出口条件

### 阶段 A：冻结契约与黄金基线（预计 1–2 周）
- 导出全部 Tauri 命令与事件 JSON Schema；录制 10 个关键会话（普通对话、工具审批、计划/规格、子代理、回滚、MCP、LSP、导出）。
- 补齐 CLI/TUI/desktop 启动与核心交互冒烟脚本。
- 出口：黄金回放全部通过；`cargo test --workspace`、`pnpm check` 绿。

### 阶段 B：拆分 `core/services/session.rs`（已完成）
- 按 4.1 拆模块，保持 `services::session::*` 公共导出不变。
- 落地结果：根文件 6,535 → 800 行，拆出 13 个 `core/src/services/session/*.rs` 子模块（225–932 行）；`core` 全量测试通过、clippy `-D warnings` 通过。
- 出口：该文件 <1,000 行；现有测试零修改通过；无新增 clippy 告警。**已达成。**

### 阶段 C：工具平台收敛（已完成第一批并收口）
- 完成：`Tool::path_key()` 统一 6 个单路径工具的路径解析/回填逻辑；`tool_utils::json_object()` 统一全部 18 个内置工具的 Schema 对象收窄样板，并删除 `background_task` / `memory` / `subagent_task` 的重复 `schema_object`；新增默认路径行为单测。
- 架构取舍：现有 `Tool` trait 已承担工具描述与策略钩子职责，不额外引入无消费方的 `ToolSpec` 壳层；重复参数解析工具仅在出现明确复用热点时再抽取。
- 出口：内置工具行为测试全部通过；`cargo clippy -D warnings` 通过。

### 阶段 D：契约与配置代码生成（已完成契约收拢）
- 已完成：将 `desktop/src/shared/core-types/` 124 个旧声明文件（6,189 行）收拢为单文件 `index.d.ts`（605 行），按 Rust serde 当前字段重写桌面实际消费的 34 个类型；44 个桌面文件共 87 处 `@moros/core/...` 导入统一为 `@moros/core`；修复设置页读取已不存在的 `report.nodeVersion` 的类型/展示漂移。
- 结果：总源码量 **663 文件 / 233,509 行 → 540 文件 / 227,851 行**（净减 123 文件、5,658 行）。
- 待做：引入 `ts-rs` / `specta` 等生成器从 Rust 命令层自动产出契约类型，避免单文件声明再次漂移。
- 出口：`pnpm typecheck`、`pnpm check`（含 487 个前端测试与 Vite build）通过。**契约收拢已达成。**

### 阶段 E：桌面端与 TUI 结构整理（进行中）
- 第一步已完成：`Transcript.tsx` 的事件投影模型（类型 + `buildTimelineBase` + `applyLiveState` + 派生查询）抽到 `utils/transcript-timeline.ts`（698 行）；展示子组件抽到 `components/TranscriptBlocks.tsx`（1,080 行）；`Transcript.tsx` 由 1,992 行降至 **231 行**（仅保留 `Turn` / `Transcript` 壳层与导出）；`WorkStepsConfig` 归位到 `transcript-timeline.ts`，对外 `export *` 保持兼容；前端 typecheck、487 测试与 Vite build 通过。
- 第二步已完成：`ChatPage.tsx` 底部的 `ApprovalSlot`/`ApprovalPanel`、`QuestionSlot`/`QuestionPanel`、`PlanSlot`/`PlanPanel`、`TrustGate`、`ReviewModal`、`PanelResizeHandle`、`useStableCallback` 抽到 `views/ChatPanels.tsx`（750 行）；`ChatPage.tsx` 1,859 → 1,129 行，达到单文件 ≤1,200 行门禁；typecheck、487 测试与 Vite build 通过。
- 第三步已完成：`Composer.tsx` 的 `ModelEffortPicker`、`ApprovalPicker`、`YoloConfirmModal` 与相关文案 helper 抽到 `components/ComposerPickers.tsx`（347 行）；`Composer.tsx` 1,443 → 1,105 行；typecheck、487 测试与 Vite build 通过。
- 第四步已完成（TUI 入口拆分）：`tui/src/main.rs` 5,952 → 620 行，拆出 `support.rs` 870 行、`startup.rs` 644 行、`actions.rs` 931 行；测试模块外置为 `main_tests.rs`（1,623 行）与 `startup_catalog_tests.rs`（1,275 行）；`cargo clippy -D warnings`、`cargo test -p moros-tui`（293 通过）通过。
- 第五步已完成（TUI 模块化）：`app/input.rs` 2,896→780（测试外置 `input_tests.rs`）；`app/dispatch.rs` 3,802→54 行 facade + `dispatch/{basic,overlays,transcript}.rs`（801/914/953 行）；`app/runtime.rs` 1,999→987 + `runtime/history.rs`（589 行）；`app/state.rs` 1,536→1,039 + `state/input_buffer.rs`（302 行）；`app/view_bridge.rs` 1,871→1,162 + `view_bridge/frame.rs`（714 行）；`render/markdown.rs` 2,258→1,124 + `markdown/{highlight,blocks}.rs`（609/540 行）；`render/transcript/view.rs` 1,390→1,171（测试外置）。TUI 全部生产模块 ≤1,200 行；`cargo clippy -D warnings` 与 `cargo test -p moros-tui`（293 通过）通过。
- 第六步已完成（桌面宿主与收尾）：`host/app.rs` 4,539→1,205 行、`host/sessions_ext.rs` 2,057→1,992 行，测试外置到 `app_tests.rs` / `sessions_ext_tests.rs`；桌面 `Transcript.tsx` 231 行、`TranscriptBlocks.tsx` 1,080 行、`ChatPage.tsx` 1,129 行、`ChatPanels.tsx` 750 行、`Composer.tsx` 1,105 行、`ComposerPickers.tsx` 347 行；全量门禁：Rust **1793 passed / 0 failed**，前端 **487 passed**，fmt / clippy `-D warnings` / typecheck / Vite build 全绿。
- 收尾状态：阶段 E 主体与阶段 F 文档/基线收口完成；追加拆分 `host/chat.rs`（1,662→950）、`host/sessions_ext.rs`（1,992→927）、`host/sessions.rs`（1,963→530）、`harness/pipeline.rs`（1,831→1,066）、`config/settings.rs`（1,262→647），并外置 9 个核心模块内联测试；剩余超大生产文件主要是 CSS 样式表、`agent_loop.rs`（约 1,334 行）与少量 UI 组件/状态模块，保留为后续增量整理项，不阻塞功能与质量门禁。
- 出口：包体与首屏指标不退化；交互测试全绿；单文件 ≤1,200 行。

### 阶段 F：删减与收口（1 周）
- 删除废弃适配层、重复 helper、空壳模块；更新文档与指标脚本。
- 出口：`scripts/code-metrics.mjs` 达成目标区间；性能门禁通过。

## 7. 性能预算与验证

| 指标 | 当前基线 | 重设计后门禁 |
| --- | --- | --- |
| 空闲 CPU（12 核整机） | 0.026%–0.10% | ≤0.2% |
| 空闲工作集内存 | 373–384 MB | ≤420 MB（不显著增长） |
| 冷启动至窗口可响应 | 398–427 ms（缓存热）/ 1.2–1.7 s（磁盘冷） | 中位数不高于当前，方差收窄 |
| 前端入口 chunk | 412.83 KB | ≤450 KB（gzip ≤140 KB） |
| `cargo clippy -D warnings` / `fmt` / `typecheck` | 通过 | 始终通过 |
| 全量测试 | Rust + 前端全绿 | 黄金回放 + 现有用例不减少关键断言 |

## 8. 需要决策的事项

1. **90% 是硬指标还是方向性目标？**
   - 选 A（推荐）：接受「功能 100% 不变 + 现实精简 25%–35%」的 RFC 目标。
   - 选 B：坚持 90%，需要明确允许删减哪些功能/端，或调整统计口径（是否含测试/生成代码）。
2. 是否允许引入代码生成依赖（如 `ts-rs`/`specta`）进入 `core` 构建链。
3. 桌面端是否接受路由级懒加载带来的首次切换设置页轻微延迟（通常 <100 ms）。
4. 重构期间是否保持当前 `main` 单分支推进，还是每个阶段独立分支 + 合并前跑全量门禁。

## 9. 结语

本 RFC 不粉饰「100 倍 / 90%」在现有约束下的不可达性，也不以删功能、删测试的方式凑指标。可执行的部分已经拆成阶段、指标和出口条件；确认第 8 节决策后即可按阶段 B 开始落地。
