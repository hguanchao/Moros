# Moros 工程基线与审计（阶段 0）



* 日期：2026-12-29

* 基线：`main` @ `66bda20` + 2 个未提交修复（`desktop/src/views/ChatPage.tsx`、`core/src/loop/agent_loop.rs`）

* 环境：Windows，12 逻辑核；release 桌面端 `D:\Environment\Rust\moros-target\release\moros-desktop.exe`

* 硬约束：**功能 100% 不变**（交互行为、事件流契约、磁盘格式不得丢失）

## 1. 代码规模口径

统计范围：`core/`、`cli/`、`tui/`、`desktop/src-tauri/`、`desktop/src/`、`desktop/tests/` 下的

`.rs` / `.ts` / `.tsx` / `.css` 文件，包含测试代码与内联测试。

不含：依赖、构建产物、测试夹具 JSON、生成的 `core/src/config/model_catalog/snapshot.json`（655,897 字节）。



| 区域                   | 文件      | 行数          | 说明                                        |
| -------------------- | ------- | ----------- | ----------------------------------------- |
| `core/`              | 218     | 118,133     | 含 `core/tests` 约 5.5 万行与内联 `#[cfg(test)]` |
| `cli/`               | 1       | 830         |                                           |
| `tui/`               | 79      | 41,639      | 含内联 oracle 测试                             |
| `desktop/src-tauri/` | 46      | 19,650      | src 15,133 + tests 4,513                  |
| `desktop/src/`       | 253     | 44,110      | TS 11,903 / TSX 19,992 / CSS 12,215       |
| `desktop/tests/`     | 51      | 8,733       | Vitest                                    |
| **合计**               | **648** | **233,095** |                                           |

基线时统计为 648 文件 / 233,095 行；本轮补充回归测试、全局错误边界与并发/属性用例、完成 `services/session.rs` 拆分、工具平台收敛、桌面契约类型收拢、桌面组件模块化与 TUI/桌面宿主/核心大模块拆分后为 **581 文件 / 228,034 行**，后续以 `scripts/code-metrics.mjs` 输出为准。

按语言：Rust 180,252 行（77.3%）、TS/TSX 40,628 行（17.4%）、CSS 12,215 行（5.2%）。

测试代码估算：Rust 约 92,387 行 + 桌面测试 8,733 行 = **约 101,120 行（43.4%）**。

**「代码砍 90%」按全源码含测试口径**：基线 233,095 行 → 目标 ≤ **23,310 行**。

仅测试代码就有约 10 万行，且功能 100% 不变是硬约束，因此该目标不能靠删代码 / 删测试达成，

必须走重设计 RFC 论证（见 §6）。

## 2. 性能与资源基线

测量方法：release exe；冷启动为 `Start-Process` 到主窗口句柄出现且 `Responding=True`；

空闲资源为启动后静置 8 秒，再对进程树（含全部 WebView2 子进程）采样 10 秒 CPU 差分，

内存取采样时工作集 / 私有内存之和。

可用 `scripts/bench-desktop.ps1` 复测（默认 3 次冷启动 + 最后 1 次空闲采样，`-LeaveRunning` 可采样后保留进程）。

操作系统缓存热态下实测：冷启动 474 / 395 / 401 ms（平均 423 ms，中位 401 ms）；空闲 CPU 0.13%（单核 1.56%），

工作集 381.7 MB，私有内存 294.3 MB。冷启动与内存随系统磁盘缓存、WebView2 预热波动，对比优化前后须使用同一脚本与条件。



| 指标              | 数值                                                          |
| --------------- | ----------------------------------------------------------- |
| 冷启动至窗口可响应（3 次）  | 1719 / 1201 / 1224 ms，平均 **1,381 ms**，中位 1,224 ms（磁盘冷态首次实测） |
| 空闲 CPU（整机 12 核） | **0.026%**（约 0.31% 单核）                                      |
| 空闲工作集内存         | **373.5 MB**（8 个进程）                                         |
| 空闲私有内存          | **248.6 MB**                                                |
| 桌面端可执行文件        | 34.11 MB                                                    |
| 前端构建产物          | 入口 JS 412.83 KB（gzip 128.52 KB）+ vendor chunks（react 221.97 / lexical 242.34 / markdown 249.73 / icons 24.77 / tauri 1.12 / vendor 4.54 KB）、CSS 180.74 KB、字体资源约 4.6 MB   |
| 前端测试            | 51 文件 / 485 用例，约 50.6 s                                     |
| 前端 `vite build` | 17.76 s（2475 modules）                                       |
| Rust release 构建 | 首次全量 10m26s；增量 3m39s（包含重新嵌入前端资源）                            |
| Rust 测试         | 114 个测试目标 / 1789 通过 / 0 失败 / 0 忽略                           |
| 前端测试            | 52 文件 / 487 通过                                              |

## 3. 质量门禁基线



| 检查                                                      | 结果                                                 |
| ------------------------------------------------------- | -------------------------------------------------- |
| `cargo fmt --all -- --check`                            | 通过                                                 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 修复 1 处后通过                                          |
| `cargo test --workspace`                                | 1789 passed / 0 failed / 0 ignored                 |
| `pnpm --filter @moros/desktop check`                    | 通过（Prettier + ESLint + Vitest 487 用例 + Vite build） |
| `pnpm --filter @moros/desktop typecheck`                | 通过                                                 |

首轮 clippy 失败项：`core/src/loop/agent_loop.rs:1129` 的

`clippy::unnecessary_lazy_evaluations`（`map_or_else` 的默认分支闭包无必要），已改为 `map_or`。

## 4. 已修复问题

### P0：新建任务页无限渲染循环（本会话发现并修复）



* 现象：空闲状态单个 WebView2 渲染进程持续占满 1 个 CPU 核；`MessagePort.postMessage` 约 2.3 万次 / 秒；JS 堆 3 秒增长约 24 MB。

* 根因：`ChatPage.tsx` 在 `current === undefined`（新建任务页）时，`events` / `subagents` / `inlineNotices`

  每次渲染都回退为新的 `[]` / `{}`，导致 `baseTurns → turns → visibleTurns` 的 memo 链每帧失效；

  搜索高亮 effect 依赖 `visibleTurns`，不断 `setSearchMatchTurnKeys([])` 写入新空数组，触发下一轮渲染，形成死循环。

* 修复：改为模块级稳定空常量；`setSearchMatchTurnKeys` 目标已为空时返回原数组。

* 效果：空闲 CPU 由 8.5%～8.6%（单核 101%）降至 **0.026%（单核 0.31%）**；工作集 534 MB → 373.5 MB；私有内存 402 MB → 248.6 MB。

### P1：TUI ANSI 转义解析在非法 ESC 后接多字节字符时 panic（本轮发现并修复）



* 现象：`escape_length` 对未识别的 ESC 序列一律返回 2 字节；若 ESC 后紧跟中文等多字节字符，

  调用方按该长度推进后落在 UTF-8 字符中间，`&line[index..]` 切片 panic（`strip_terminal_styles`、`highlight_selection`、

  `parse_row_links`、`highlight_range` 四条路径都受影响，可被工具输出 / 粘贴内容触发）。

* 修复：仅当 ESC 后随 ASCII 时才吞两字节，否则只吞 ESC 本身，保证索引始终落在字符边界。

* 验证：新增 `malformed_escape_before_multibyte_text_does_not_panic`（selection /links）与

  `highlight_selection_handles_escape_before_multibyte_text` 回归用例；`cargo test -p moros-tui` 291 通过。

* 顺手清理：`tui/src/app/runtime.rs` 中受 `is_some()` 保护的 `payload.get("usage").unwrap()` 改为 `if let Some(...)`。

### P2：并发与异常输入回归保护（本轮补齐）



* **事件流并发追加**：新增 `concurrent_appends_keep_strict_sequence_and_survive_reload`（16 个并发任务 × 20 次追加），

  验证 seq 严格连续为 1..=320、刷盘后行数一致、重新加载事件完整有序。

* **ANSI 解析属性测试**：`selection.rs` 用 200 组随机拼接的 ESC/CSI/OSC/ 中文 / Emoji 组合（每组 40 段）验证

  `escape_length` 返回值始终落在 UTF-8 字符边界且不 panic；`links.rs` 用 100 组随机输入验证链接解析 / 高亮不 panic。

* **全局错误边界**：新增 `desktop/src/components/AppErrorBoundary.tsx`，包裹 `AppProvider`/ 根组件；

  渲染异常时显示兜底说明、错误信息与「重新加载」按钮，不再整窗白屏；新增 `tests/error-boundary.test.tsx`（2 用例）。

  对应 i18n 文案与 `feedback.css` 兜底样式已补。

* **前端 vendor 分包**：`desktop/vite.config.ts` 增加 `manualChunks`，把 react / lexical / markdown / icons / tauri 拆为独立可缓存 chunk；入口 chunk 由 1,160.53 KB 降到 412.83 KB（gzip 128.52 KB），消除 >500 KB 警告。

* **原子写入并发测试**：`core/tests/atomic_file.rs` 新增 `concurrent_writes_leave_one_complete_value_without_temp_files`（8 任务 × 10 次并发写同一文件），验证最终文件是完整单值且无临时文件残留。

* **快照索引并发追加**：`core/tests/session_snapshot_store.rs` 新增 `concurrent_append_records_keep_all_lines_valid`（8 任务 × 10 条记录并发追加），验证 80 条索引记录全部可读且无坏行。

* **租约心跳损坏故障注入**：`core/tests/session_lease.rs` 新增 `heartbeat_reports_corrupt_lock_once_and_does_not_overwrite_it`，验证锁文件被外部改成非法 JSON 后心跳只告警一次、不覆盖损坏内容，释放时能清理。

### P2/重设计阶段 B：`services/session.rs` 单体拆分（已完成）

- 原 `core/src/services/session.rs` 6,535 行（测量口径约 6.8k 原始行），拆为根文件 800 行 + `core/src/services/session/` 下 13 个子模块，全部 ≤932 行：
  - `run.rs` 932、`coordinators.rs` 571、`lifecycle.rs` 553、`runtime.rs` 534、`derived.rs` 527、`config.rs` 505、`workspace.rs` 498、`types.rs` 422、`management.rs` 417、`records.rs` 412、`plan.rs` 303、`mcp.rs` 240、`diagnostics.rs` 225。
- 纯代码搬移 + 可见性收敛（`pub(super)`），公共导出路径 `moros_core::services::session::*` 保持不变。
- 校验：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 通过；`cargo test -p moros-core` 全部测试目标通过（0 失败）。

### 重设计阶段 C（完成）：工具平台收敛

- `Tool` trait 新增 `path_key()` 默认实现，统一 `paths()` / `apply_resolved_paths()` 的单路径逻辑；`edit`、`glob`、`grep`、`lsp`、`read`、`write` 6 个工具移除重复实现。
- `tool_utils` 新增 `json_object()`，替换全部 18 个内置工具里 `json!(...).as_object().expect(...).clone()` 及本地 `schema_object` 的 Schema 收窄样板；`background_task`、`memory`、`subagent_task` 不再各自维护重复 helper。
- 新增 `default_path_helpers_follow_path_key` 单测，覆盖有/无 `path_key` 的默认行为。
- 说明：现有 `Tool` trait 已承担描述职责，不再额外叠加空壳 `ToolSpec` 层；参数解析辅助的去重留待后续按热点处理。
- 校验：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test -p moros-core` 全部通过。

### P3：CLI 启动基准补齐

- 新增 `scripts/bench-cli.ps1`，测量 `moros --version` / `--help` / `doctor` 的进程启动耗时。
- 实测（release `moros.exe`，13.8 MB，5 次）：`--version` 中位 **71.3 ms**、`--help` 中位 **68.6 ms**（主要耗时为 Windows 进程创建，而非 Tokio 初始化）、`doctor` 中位 **434.1 ms**（受子进程探测与缓存影响波动较大）。
- CLI `main` 将 `--help` / `--version` / 参数错误改为同步快速返回，不再为这些命令构建 Tokio 运行时；`cargo test -p moros-cli` 4 通过。

### 重设计阶段 D（契约收拢）：桌面端类型镜像大幅精简

- 原 `desktop/src/shared/core-types/` 有 **124 个文件 / 6,189 行**旧 TS 生成声明（引用已不存在的 `@moros/core/*` 模块，且部分字段已与 Rust 当前契约漂移）。
- 收拢为单文件 `desktop/src/shared/core-types/index.d.ts`（**605 行**），按 Rust serde 当前字段重写桌面实际消费的 34 个类型；删除 123 个旧声明文件。
- `desktop/src` 与 `desktop/tests` 中 44 个文件、87 处 `@moros/core/...` 子路径导入统一为 `@moros/core`；`desktop/tsconfig.json` 移除通配路径映射。
- 修复类型收拢暴露的真实问题：设置页诊断文本读取不存在的 `report.nodeVersion`，改为 Rust 当前字段 `report.coreVersion`，并更新英文文案键。
- 校验：`pnpm --filter @moros/desktop typecheck` 通过；`pnpm --filter @moros/desktop check` 通过（Prettier + ESLint + 52 测试文件 / 487 用例 + Vite build）。
- 说明：本次以单一事实源清单替代旧生成镜像，尚未引入 `ts-rs` / `specta` 等自动代码生成器；后续可在 Rust 命令层增量生成契约类型。

### 重设计阶段 E（进行中）：Transcript 纯时间线模型抽离

- 将 `Transcript.tsx` 中与 React 无关的事件投影逻辑（块/回合 DTO、`buildTimelineBase`、`applyLiveState`、`currentTodoView`、`latestSubagentGroup` 等）抽到 `desktop/src/utils/transcript-timeline.ts`（688 行）。
- `desktop/src/components/Transcript.tsx` 由 **1,992 行降至 1,316 行**（-676 行）；`export * from` 保持对外导入路径与类型兼容。
- 顺手抽出共用字段守卫 `asRecord` / `stringField` / `isSpecStage`，避免投影与渲染各写一份。
- 校验：`pnpm --filter @moros/desktop typecheck`、`pnpm --filter @moros/desktop check`（52 测试文件 / 487 用例 + Vite build）全部通过。
- 继续把展示子组件（`BlockList`、`Thinking*`、`ToolGroup`/`ToolRow`、`PlanRecord`、`SpecCard`、`QuestionAnswerCard`、`UserMessage` 等）抽到 `desktop/src/components/TranscriptBlocks.tsx`（1,080 行）；`Transcript.tsx` 最终 **231 行**，仅保留对外导出的 `Turn` / `Transcript` 壳层；`WorkStepsConfig` 与 `TypingDots` 随归属迁移，对外 `export *` 兼容不变。复测 `pnpm check` 通过（入口 `index-sCnnrvLH.js` 412.83 KB）。
- 继续把 `ChatPage.tsx` 底部面板抽到 `desktop/src/views/ChatPanels.tsx`（750 行）：`ApprovalSlot`/`ApprovalPanel`、`QuestionSlot`/`QuestionPanel`/`QuestionDraft`、`PlanSlot`/`PlanPanel`、`TrustGate`、`ReviewModal`、`PanelResizeHandle`、`useStableCallback`；`ChatPage.tsx` 由 **1,859 行降至 1,129 行**，达到 ≤1,200 行门禁。复测 `pnpm check` 通过（入口 `index-DkHJWFOi.js` 412.83 KB）。
- 继续把 `Composer.tsx` 的模型/推理选择器、审批选择器与 Yolo 二次确认弹窗抽到 `desktop/src/components/ComposerPickers.tsx`（347 行）；`Composer.tsx` 由 **1,443 行降至 1,105 行**，达到 ≤1,200 行门禁。复测 `pnpm check` 通过（入口 `index-DHnKzKhU.js` 412.83 KB）。
- TUI 拆分：`tui/src/main.rs` 由 **5,952 行降至 620 行**；拆出 `support.rs`（870 行：渲染/剪贴板/实时事件/会话操作辅助）、`startup.rs`（644 行：参数解析、启动选择、菜单/剪贴板/启动会话）、`actions.rs`（931 行：`process_action`）；两个测试模块移到 `main_tests.rs`（1,623 行）与 `startup_catalog_tests.rs`（1,275 行）。校验：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test -p moros-tui`（293 通过 / 0 失败）全部通过。
- TUI 第二批拆分（全部生产模块 ≤1,200 行）：
  - `app/input.rs` 2,896 → 780 行，测试外置 `input_tests.rs`（2,114 行）
  - `app/dispatch.rs` 3,802 → 54 行 facade，拆为 `dispatch/basic.rs` 801、`overlays.rs` 914、`transcript.rs` 953 行，测试外置 `dispatch_tests.rs`（1,101 行）
  - `app/runtime.rs` 1,999 → 987 行，历史重放拆到 `runtime/history.rs`（589 行），测试外置 `runtime_copy_tests.rs` / `runtime_plan_tests.rs`
  - `app/state.rs` 1,536 → 1,039 行，`InputBuffer` 拆到 `state/input_buffer.rs`（302 行），测试外置 `state_tests.rs`
  - `app/view_bridge.rs` 1,871 → 1,162 行，`ScreenFrame` 构建拆到 `view_bridge/frame.rs`（714 行）
  - `render/markdown.rs` 2,258 → 1,124 行，语法高亮拆到 `markdown/highlight.rs`（609 行）、块解析拆到 `markdown/blocks.rs`（540 行）
  - `render/transcript/view.rs` 1,390 → 1,171 行，测试外置 `view_tests.rs`
  - 校验：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test -p moros-tui`（293 通过 / 0 失败）通过。
- 桌面 Tauri 宿主：`host/app.rs` 4,539 → 1,205 行，测试外置 `host/app_tests.rs`；`host/sessions_ext.rs` 2,057 → 1,992 行，测试外置 `host/sessions_ext_tests.rs`。
- 最终全量校验：`cargo fmt --all -- --check` 通过、`cargo clippy --workspace --all-targets -- -D warnings` 通过、`cargo test --workspace` **1793 passed / 0 failed**；`pnpm --filter @moros/desktop check` 通过（52 测试文件 / 487 用例 + Vite build）。
- 最终 release 构建：`cargo build --release --workspace` 成功（`moros-desktop.exe` 34.3 MB、`moros-tui.exe` 18.8 MB、`moros.exe` 14.7 MB）。桌面端复测（3 次）：冷启动 416 / 382 / 368 ms（中位 **382 ms**，平均 389 ms）；空闲 CPU **0.065%**（整机 12 核，单核 0.78%）；工作集 **376.4 MB**、私有 **248.3 MB**（8 个进程）。
- 追加收尾拆分：`desktop/src-tauri/src/host/chat.rs` 1,662 → 950 行，拆出 `chat/errors.rs` 262、`chat/app_host.rs` 454；`host/sessions_ext.rs` 1,992 → 927 行，拆出 `sessions_ext/app_host.rs` 1,071；`host/sessions.rs` 1,963 → 530 行（测试外置 `sessions_tests.rs`）；`core/src/harness/pipeline.rs` 1,831 → 1,066 行，拆出 `pipeline/review_rollback.rs` 550、`pipeline/helpers.rs` 213（测试外置 `pipeline_tests.rs`）；`core/src/config/settings.rs` 1,262 → 647 行，拆出 `settings/parse.rs` 614；并外置 9 个核心模块的内联单元测试（`background_task` / `hooks` / `lsp` / `mcp` client+manager / `lsp/client` / `subagent_task` / `event_store` / `pipeline`）。最新全量门禁再次通过：fmt、clippy `-D warnings`、**1793 passed / 0 failed**。

## 5. 风险审计清单（待后续批次处理）

静态扫描（生产代码，排除内联 `#[cfg(test)]` 块）：



* Rust 生产代码：`.unwrap()` 37 处、`.expect()` 67 处、`panic!` 0 处、`unsafe` 3 处。

* `core` 生产代码 0 处 `.unwrap()`；`expect` 集中在静态正则初始化、serde 序列化、UTF-8 切片不变量。

* TS/TSX：0 处 `@ts-ignore` / `@ts-expect-error` / `eslint-disable`；无真实 `any` 类型；无 `#[ignore]` 测试。



| 优先级 | 风险项                                                                          | 位置 / 数量                                                                                                                                                | 状态                                                   |
| --- | ---------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------- |
| P1  | TUI ANSI 转义越界 panic（ESC 后接多字节字符）                                             | `tui/src/render/transcript/selection.rs:escape_length` 及 4 条调用链                                                                                        | **已修复**（含 3 条回归测试）                                   |
| P1  | TUI 渲染链路其余 `unwrap()`：静态正则初始化、`peek()` 后 `next()`、captures.get (0)、有界循环字符取首等 | `markdown.rs` 9、`command_summary.rs` 8、`term/keys.rs` 7、`transcript/view.rs` 4、`markers.rs` 3、`detail.rs` 2                                            | 已复核为不变量（保留）                                          |
| P2  | Windows 控制台输入 3 处 `unsafe` FFI                                               | `tui/src/term/win_input.rs:74/89/103`                                                                                                                  | 已复核：均先判空句柄、无指针解引用，仅整数模式位 API，安全                      |
| P2  | `core` 生产 `expect` 不变量（追加句柄、租约 owner、快照路径、子进程管道）                             | `event_store.rs:596`、`session_lease.rs:222`、`snapshot_store.rs:213/224/293`、`background_task.rs:305/306`、`bash.rs:158/159`、`output_collector.rs:171` 等 | 已抽样复核为紧邻分支保证；静态正则 /serde 序列化 expect 为常量不变量；后续可做类型化收敛 |
| P2  | 并发 / 可靠性：会话租约、事件 250ms 合并刷盘、附件 / 快照原子写入缺少故障注入与属性测试                           | `core/src/session/*`、`core/src/harness/*`                                                                                                              | 已补事件流并发追加、原子写并发/失败清理、快照索引并发追加、租约损坏心跳故障注入、ANSI 属性测试                |
| P2  | 前端单 chunk 1.16 MB                                                            | `desktop/vite.config.ts`、`desktop/src/main.tsx`                                                                                                           | **已缓解**：入口 chunk 降至 412.83 KB + 领域 vendor chunks；全局错误边界已补                               |
| P3  | 性能回归缺少 benchmark；CLI/TUI 启动耗时尚未纳入基线                                          | 已建 `scripts/bench-desktop.ps1`、`scripts/code-metrics.mjs`                                                                                              | 桌面端已有脚本；CLI/TUI 待补                                   |

## 6. 下一阶段可验证目标（讨论稿）



1. **性能批量**：先搭可重复 benchmark（冷启动、空闲资源、400 会话列表、长对话滚动、流式渲染、大文件 diff 的 P50/P95），

   再按热点逐项优化并复测。说明：空闲 CPU 已为 0.026%，不存在「再快 100 倍」的空间；

   100x 只对基线足够高的单项指标有意义，须先测出基线再承诺。

2. **代码精简**：在功能 100% 不变与 90% 目标（≤23,310 行）之间，先做重设计 RFC 评估可行路径与真实上限；

   每个批次必须通过全量测试 + 行为对齐验收后方可合并。

3. **Bug 清零**：按上表 P1→P2 逐项审计修复并补回归测试，优先 panic 路径、并发竞态、IO 异常分支。

4. **全项目重设计**：单独立项输出架构 RFC（模块边界、数据契约、迁移与回滚、验收门槛），不直接改现有实现。

5. **极致打磨**：以本基线为对照，每批次记录指标变化与测试结果，未达门槛不合入。

## 7. 复测命令



```
# 质量门禁
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm --filter @moros/desktop check
pnpm --filter @moros/desktop typecheck

# 桌面端基准复测（3 次冷启动 + 10 秒空闲采样）
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/bench-desktop.ps1 -LeaveRunning
node scripts/code-metrics.mjs

# 桌面端构建（本机缓存目录）
$env:PATH = "D:\Environment\Rust\.cargo\bin;$env:PATH"
$env:CARGO_HOME = "D:\Environment\Rust\.cargo"
$env:RUSTUP_HOME = "D:\Environment\Rust\.rustup"
$env:CARGO_TARGET_DIR = "D:\Environment\Rust\moros-target"
pnpm --filter @moros/desktop build
cargo build --release --manifest-path desktop/src-tauri/Cargo.toml
```

## 8. WebView2 内存专项优化

统一口径：工作集（WS）包含共享页、私有字节（Private）为提交量、USS 为私有工作集（更接近任务管理器「内存」）。

- 空闲基线：WS 约 382 MB、Private 约 331 MB、USS 约 122 MB；其中 Rust 主进程 USS 约 5.5 MB，大头为 WebView2 GPU / 浏览器 / 渲染进程。
- GPU 参数实验：`--disable-gpu` 使 USS 从约 122 MB 降到约 112 MB（约 8%），但工作集从约 382 MB 升到 408 MB，并引入软件合成风险，因此未硬编码到配置；保留硬件加速。
- 已落地优化：
  1. `desktop/src-tauri/src/webview_memory.rs`：窗口最小化或不可见时通过 `ICoreWebView2_19::SetMemoryUsageTargetLevel(Low)` 降低内存目标级别，恢复/聚焦时切回 `Normal`；仅保留这一处最小范围 unsafe COM 调用。
  2. `desktop/src/store/state.tsx`：非当前会话事件缓存裁剪为最近 200 条并最多保留 4 个会话；后台会话实时推送也只保留最近一页，切回会话时由 hydrate 重新加载。
  3. `desktop/src/components/TranscriptBlocks.tsx`：历史图片 Data URL 缓存按「会话 + attachmentId」隔离，切换会话时释放旧会话附件内存。
  4. `desktop/src/App.tsx`：设置页 `SettingsApp` 改为按需加载，入口 JS 从 413.67 KB 降到 340.89 KB，设置页拆为 75.14 KB 独立 chunk。
- 最终复测：活跃 WS 383.5 MB / Private 297.8 MB / USS 120.1 MB；最小化后 WS 308.5 MB / USS 92.3 MB（USS 下降约 23%）；恢复后界面正常渲染，USS 95.4 MB。
- 校验：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 通过，`cargo test --workspace` **1794 passed / 0 failed**；`pnpm --filter @moros/desktop check` 通过（52 文件 / 488 用例 + Vite build）。