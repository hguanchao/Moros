# Rust 重构日志

> 约定：**一次只迁一个功能**。动手前先去 GitHub 看同类项目怎么做，回答五个问题并记录结论，再写代码；测试绿了才进下一个。

## 每个功能的固定流程

1. **调研**：这个功能在成熟项目里怎么实现（贴源码路径/链接）。
2. **五问**：
   - 是否做复杂了？（先区分产品需求和实现复杂度）
   - 有没有更好的实现方案？
   - 能否用最小代码实现？
   - 性能是否已经最好？（多余分配、拷贝、阻塞、系统调用）
   - 主流 agent harness 这个功能是否同一套逻辑？有没有差异、是否需要对齐？（**必须参考这 6 个：Grok Build、pi agent、codex、claude code、zcode、deepseek harness；GitHub 上有开源仓库就直接看源码，没有开源仓库则查其官方参考文档**；若不一致，由实现方结合 Moros 既有契约判断是否对齐并写明理由）
3. 把结论写进本文件对应条目，再开始实现。
4. 只改这一个功能，跑通测试。

## 进度

| 阶段 · 功能 | 状态 | 备注 |
| --- | --- | --- |
| 阶段 0 · Cargo workspace 骨架 + 工具链/格式/CI | 已完成 | 见下方 2026-12-19 |
| 阶段 0 · 事件模型（31 种事件） | 已完成 | 见下方 2026-12-19 第二条 |
| 阶段 1 · `support/atomic-file` | 已完成 | 见下方 2026-12-19 第三条 |
| 阶段 1 · `support/fs-error` | 已完成 | 见下方 2026-12-19 第四条 |
| 阶段 1 · `support/guards` | 已评估，不单独建模块 | 见下方 2026-12-19 第五条 |
| 阶段 1 · `support/version` | 已完成 | 见下方 2026-12-19 第六条 |
| 阶段 1 · `diff/line_diff` | 已完成 | 见下方 2026-12-19 第七条 |
| 阶段 1 · `config/keys` | 已完成 | 见下方 2026-12-19 第八条 |
| 阶段 1 · `config/secrets` | 已完成 | 见下方 2026-12-19 第九条 |
| 阶段 1 · `config/bootstrap` | 已完成 | 见下方 2026-12-19 第十条 |
| 阶段 1 · `config/model_ref` | 已完成 | 见下方 2026-12-19 第十一条 |
| 阶段 1 · `mcp/config` | 已完成 | 见下方 2026-12-19 第十二条（`config/schema` 的前置依赖） |
| 阶段 1 · `config/schema` | 已完成 | 见下方 2026-12-19 第十三条 |
| 阶段 1 · `config/loader` | 已完成 | 见下方 2026-12-19 第十四条 |
| 阶段 1 · `config/writer` | 已完成 | 见下方 2026-12-19 第十五条 |
| 阶段 1 · `config/settings` | 已完成 | 见下方 2026-12-19 第十六条 |
| 阶段 1 · `config/model_discovery` | 已完成 | 见下方 2026-12-19 第十七条 |
| 阶段 1 · `config/resolve_providers` | 已完成 | 见下方 2026-12-19 第十八条 |
| 阶段 1 · `config/model_catalog` | 已完成 | 见下方 2026-12-19 第十九条 |
| 阶段 2 · `llm/retry` | 已完成 | 见下方 2026-12-19 第二十条 |
| 阶段 2 · `llm/json` | 已完成 | 见下方 2026-12-19 第二十一条 |
| 阶段 2 · `llm/types` | 已完成 | 见下方 2026-12-19 第二十二条 |
| 阶段 2 · `llm/messages` | 已完成 | 见下方 2026-12-19 第二十三条 |
| 阶段 2 · `llm/sse` | 已完成 | 见下方 2026-12-19 第二十四条 |
| 阶段 2 · `llm/http` | 已完成 | 见下方 2026-12-19 第二十五条 |
| 阶段 2 · `llm/protocol` + `adapter/shared` + `adapter/chat-completions` | 已完成 | 见下方 2026-12-19 第二十六条 |
| 阶段 2 · `adapter/anthropic-messages` | 已完成 | 见下方 2026-12-19 第二十七条 |
| 阶段 2 · `adapter/responses` | 已完成 | 见下方 2026-12-19 第二十八条 |
| 阶段 2 · `adapter/google-generative-ai` | 已完成 | 见下方 2026-12-19 第二十九条 |
| 阶段 2 · `llm/client` | 已完成 | 见下方 2026-12-19 第三十条 |
| 阶段 2 · `llm/client_identity` | 已完成 | 见下方 2026-12-19 第三十一条 |
| 阶段 2 · `llm/image_limits` | 已完成 | 见下方 2026-12-19 第三十二条 |
| 阶段 3 · `tools/output_collector` | 已完成 | 见下方 2026-12-19 第三十三条 |
| 阶段 3 · `tools/tool_utils` | 已完成 | 见下方 2026-12-19 第三十四条 |
| 阶段 3 · `tools/environment` | 已完成 | 见下方 2026-12-19 第三十五条 |
| 阶段 3 · `session/image_file` | 已完成 | 见下方 2026-12-19 第三十六条 |
| 阶段 3 · `session/attachment_store` | 已完成 | 见下方 2026-12-19 第三十七条 |
| 阶段 3 · `tools/tool_images` | 已完成 | 见下方 2026-12-19 第三十八条 |
| 阶段 3 · `tools/mod`（Tool trait / 注册表） | 已完成 | 见下方 2026-12-19 第三十九条 |
| 阶段 3 · `tools/builtins/read`（read 工具） | 已完成 | 见下方 2026-12-19 第四十条 |
| 阶段 3 · `tools/builtins/glob`（glob 工具） | 已完成 | 见下方 2026-12-19 第四十一条 |
| 阶段 3 · `tools/builtins/grep`（grep 工具） | 已完成 | 见下方 2026-12-19 第四十二条 |
| 阶段 3 · `tools/builtins/write`（write 工具） | 已完成 | 见下方 2026-12-19 第四十三条 |
| 阶段 3 · `tools/builtins/edit`（edit 工具） | 已完成 | 见下方 2026-12-19 第四十四条 |
| 阶段 3 · `tools/builtins/todo`（任务清单工具） | 已完成 | 见下方 2026-12-19 第四十五条 |
| 阶段 3 · `tools/builtins/bash`（平台 Shell 工具） | 已完成 | 见下方 2026-12-19 第四十六条 |

---

## 2026-12-19 · 阶段 0：Cargo workspace 骨架

**调研来源**

- OpenIDEA 根 `Cargo.toml`（https://github.com/l0ng-ai/openidea/blob/main/Cargo.toml）：`resolver = "3"`、`edition = "2024"`、`[workspace.package]` 与 `[workspace.dependencies]` 集中管理；`[profile.dev]` 依赖 `opt-level = 2` + `debug = false`、`debug = "line-tables-only"`；`[profile.release]` `codegen-units = 1`、`lto = "thin"`、`panic = "unwind"`、`strip = "debuginfo"`。
- OpenIDEA `src-tauri/Cargo.toml`（https://github.com/l0ng-ai/openidea/blob/main/src-tauri/Cargo.toml）：宿主 crate 用 `version.workspace = true`、`edition.workspace = true`、`license.workspace = true`，内部核心库走 workspace 依赖，`[lib] crate-type = ["staticlib", "cdylib", "rlib"]`（阶段 4 接入 Tauri 时照此）。
- Grok Build 根 `Cargo.toml`（https://github.com/xai-org/grok-build/blob/main/Cargo.toml）：`edition = "2024"`、`[workspace.dependencies]` 集中版本、`[workspace.lints]`、release 用 thin LTO + `codegen-units = 1`，dev 依赖不产 debug 信息。

**四问结论**

- 是否做复杂了？没有。只建 4 个 workspace 成员的最小骨架 + 共享 profile；不抄 OpenIDEA 的 50+ crate 拆分，也不引入 xtask / justfile。
- 更好的方案？Cargo 原生 workspace + 继承字段就是最简方案；`rust-toolchain.toml` 声明 `stable` + `rustfmt`/`clippy`（本机 stable 即 1.100.1），CI 里显式固定 `1.100.1`；格式化、lint 直接用 rustfmt / clippy。
- 最小代码？每个骨架 crate 只有一个 `Cargo.toml` + 几行入口文件，零第三方依赖，`cargo check` 很快；**不预建空模块目录**，迁到哪个领域再在 `core/src/` 建哪个目录。
- 性能最好？骨架无运行时逻辑；profile 配置保证 dev 编译快（依赖开 `opt-level = 2`、依赖不产完整 debug 信息），release 兼顾体积和性能（thin LTO、单 codegen unit、strip debuginfo），`panic = "unwind"` 让桌面端单个 panic 不至于整个进程退出。

**产出**

- 根 `Cargo.toml`（workspace：`core`、`cli`、`tui`、`desktop/src-tauri`）、`rust-toolchain.toml`、`rustfmt.toml`、`clippy.toml`
- `core/`（`moros-core`）、`cli/`（`moros-cli`，bin `moros`）、`tui/`（`moros-tui`）、`desktop/src-tauri/`（`moros-desktop`）最小骨架
- `.github/workflows/rust.yml`：windows + ubuntu 跑 `cargo fmt --check`、`clippy -D warnings`、`cargo test --workspace`
- `.gitignore` 增加 `/target/`

**与方案的偏差**

- `rust-toolchain.toml` 的 channel 先写 `stable` 而不是精确 `1.100.1`：本机只装了 `stable`（版本就是 1.100.1），写精确版本会让 rustup 去外网重新下载整套工具链（实测卡在下载），等网络条件合适再改成精确版本；CI 已固定 `1.100.1`。
- 方案阶段 0 写“按 §4 建好模块目录”；按“一次只做一件事、最小代码”的原则，空模块目录不在骨架阶段预建，随对应功能迁入时创建。
- `desktop/src-tauri` 阶段 0 先做无依赖的最小 crate，Tauri 2 依赖与 `tauri.conf.json` / `build.rs` / `capabilities/` 留到阶段 4，避免提前引入整套桌面构建链。

---

## 2026-12-19 · 阶段 0：事件模型（`events/schema.ts` → `core/src/events/schema.rs`）

**调研来源**

- Grok Build `xai-grok-session-events/src/types.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-session-events/src/types.rs）：一个 `Event` enum + `#[serde(tag = "type")]`；可选字段用 `skip_serializing_if = "Option::is_none"`；线名例外用 `#[serde(rename = "...")]`；测试逐个钉住线名、省略规则。
- Grok Build `xai-grok-session-events/src/log.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-session-events/src/log.rs）：外层 `EventEntry { ts, #[serde(flatten)] event: Event }`，测试按 JSON 行解析并断言字段与省略。

**四问结论**

- 是否做复杂了？没有。TS `EVENT_TYPES` 实际是 **31 种**（方案原写 29 是漏了 `background-task.started/finished`，已修正方案）：1 个 `Event` enum + 各事件 payload 结构体 + 少量共用枚举；不搭 zod 式运行时 schema 框架。
- 更好方案？serde 内部标签 enum（`#[serde(tag = "type")]` + 每变体 `#[serde(rename = "session.created")]` 保留点号 / 连字符线名），payload 结构体 `#[serde(rename_all = "camelCase")]`；外层 `EventRecord { seq, ts, corr?, #[serde(flatten)] event }` 让 JSON 字段顺序保持 TS 的 `seq, ts, corr?, type, payload`。
- 最小代码？约 450 行（含注释）；可选字段统一 `Option` + `default` + `skip_serializing_if`；`file.changed` 的 `before/after` 不加 skip，保证 `null` 照写；只有 `args` / `toolCalls` 这类任意 JSON 用 `serde_json::Value`。
- 性能最好？纯 serde 派生，无中间 `Value` 重建；读取零多余拷贝，事件结构直接反序列化。

**产出**

- `core/src/events/{mod.rs, schema.rs}`：`EventRecord`、`Event`（31 变体）、payload 结构体、共用枚举、`EVENT_TYPES`（31 项）
- `core/tests/fixtures/events-sample.jsonl`：31 种事件各一条的兼容样本
- `core/tests/events_schema.rs`：9 个测试（样本逐行 round-trip 字节一致、覆盖全部事件类型且顺序一致、可选字段省略、可空字段保留 `null`、未知事件 / 非法枚举 / 非正 `seq` 与 `targetSeq` 拒绝）

**踩到的坑（写测试抓出来的）**

- TS schema 有两个枚举值是连字符不是下划线：`breakpoint.*.reason` 的 `circuit-break` / `turn-limit`、`limit.blocked.rule` 的 `rate-limit`；Rust 里用 `#[serde(rename_all = "snake_case")]` + 对这两个变体显式 `#[serde(rename = "...")]`。
- `llm.response.toolCalls` 是任意 JSON，`serde_json::Value` 默认按字母序重排对象键；不影响 JSON 结构等价，样本里按字母序写以便做逐字节 round-trip 断言。
- 校验放宽（有意为之）：`ts` 日期格式、uuid 格式、字符串长度等 zod 约束不做逐项校验（不引入 uuid / jiff 依赖）；`seq`、`targetSeq`、`replacesInputSeq` 用两个小函数保持“必须正整数”。

**下一步**：阶段 1 · `support/fs-error`（先调研再动手）。

---

## 2026-12-19 · 阶段 1：`support/atomic-file`（`packages/core/src/atomic-file.ts` → `core/src/support/atomic_file.rs`）

**调研来源**

- uv `crates/uv-fs/src/lib.rs`（https://github.com/astral-sh/uv/blob/main/crates/uv-fs/src/lib.rs）：`write_atomic` = 同目录临时文件 → 写入 → rename（`persist`）；Windows 上 rename 遇到瞬时占用错误（杀软 / 其他句柄）按指数退避重试（`PermissionDenied` 判定，10 次、10ms 起翻倍，总约 10s）；失败时保留临时文件句柄以便重试并负责清理；另外提供 `write_atomic_sync` / `persist_path_with_retry_sync` 两套入口。

**四问结论**

- 是否做复杂了？没有。TS 原实现 55 行只做三件事：同目录临时文件 `wx` 排他创建 → 写入 + fsync + 关闭 → rename 覆盖（瞬时错误退避重试），出错删临时文件。uv 那一套额外做了权限/符号链接保留、跨平台错误包装（`fs-err`）、`backon` 重试框架，Moros 这里没有这些需求，不照搬框架。
- 有没有更好的实现方案？**同目录临时文件 + `create_new(true)` 排他创建 + `write_all` + `sync_all` + rename 退避重试**，和 uv 的 `write_atomic` 思路一致。差异取舍：
  - 不引 `tempfile` / `backon` / `fs-err` 生产依赖：临时文件用 `pid + 进程内 AtomicU64 计数 + 纳秒时间戳` 命名，避免引入 uuid/rand；重试就是一个循环（5 次、第 n 次等 n×20ms，与 TS 语义一致），用不了几十行。
  - 用 tokio 异步 IO（`tokio::fs`）：与 core 其余异步 API 一致，写入/fsync 不阻塞调用方；uv 的 async 版本同样走 tokio。
  - 错误判定：Rust `ErrorKind::PermissionDenied` 覆盖 EPERM/EACCES；Windows 额外用原始错误码兜底 32/33（ERROR_SHARING_VIOLATION / ERROR_LOCK_VIOLATION），Unix 额外看 EBUSY(16)。
- 最小代码？约 80 行（含注释）+ 8 个测试；对外只暴露 `atomic_write_file(path, content)`，内容用 `impl AsRef<[u8]>` 同时接 `&str`/`String`/`&[u8]`/`Vec<u8>`。
- 性能最好？临时文件与目标同目录（rename 不跨盘）；成功路径一次创建、一次 `write_all`、一次 `sync_all`、一次 rename，无中间 buffer 拷贝（直接借用内容）；失败重试只 `sleep`，不忙等；临时文件名不调用随机数生成器，只有一次 `AtomicU64::fetch_add` + 一次时间戳读取。rename 重试循环为可测试性接受每次尝试克隆两个 `PathBuf`（≤5 次，仅在写盘路径上，相对 fsync 开销可忽略）。

**产出**

- `core/src/support/{mod.rs, atomic_file.rs}`、`core/src/lib.rs` 新增 `pub mod support;`
- `core/tests/atomic_file.rs`：4 个公开行为测试（新建 + 递归建父目录、覆盖旧文件不留 `.tmp`、二进制内容原样写入、replace 失败时清理临时文件且不动目标）
- `atomic_file.rs` 内 4 个单元测试：瞬时错误重试后成功、超过 5 次放弃、非瞬时错误不重试、瞬时错误判定
- 依赖变更：workspace 新增 `tokio`（features: `fs`/`io-util`/`time`/`macros`/`rt`）与 dev 用 `tempfile = "3"`；`core/Cargo.toml` 引入

**踩到的坑 / 说明**

- `Path::parent()` 对相对文件名返回空路径 `""`，`create_dir_all("")` 行为不直观，统一回退到 `"."`（对应 TS `dirname("x") === "."`）。
- `tokio::fs::rename` 返回的 future 借用参数，无法直接作为可注入 mock 的泛型闭包返回值（生命周期限制）；重试循环抽出 `replace_file_with`，闭包接收 `PathBuf` 所有权，既能让生产代码用 `tokio::fs::rename`，也能在单元测试里注入失败两次 / 永远失败的 rename 模拟 TS mock。
- 与 TS 差异：没有 `ERRNO code` 字符串错误对象，改为标准 `std::io::Error`（`kind()` 判定，与 Rust 生态一致）。

**下一步**：阶段 1 · `support/fs-error`（先调研再动手）。

---

## 2026-12-19 · 阶段 1：`support/fs-error`（`packages/core/src/fs-error.ts` → `core/src/support/fs_error.rs`）

**调研来源**

- uv `crates/uv-fs/src/lib.rs`（https://github.com/astral-sh/uv/blob/main/crates/uv-fs/src/lib.rs）：文件系统错误一律用 `err.kind() == io::ErrorKind::NotFound` / `PermissionDenied` 判定，不比对 errno 字符串。
- Rust std `library/std/src/io/error.rs`（https://github.com/rust-lang/rust/blob/master/library/std/src/io/error.rs）：`Error::kind()` 把各平台的 raw OS error（Unix errno / Windows error code）统一映射为 `ErrorKind`，跨平台判断应基于 `ErrorKind`。

**四问结论**

- 是否做复杂了？没有。TS 是 4 个一行小函数；Rust 同样是 4 个一行函数，不造 `FsError` 包装类型 / 错误码枚举 / 宏。
- 更好方案？用 `std::io::ErrorKind`：`is_missing_path` → `NotFound`（ENOENT）；`is_not_found` → `NotFound | NotADirectory`（ENOENT / ENOTDIR）；`is_directory_error` → `IsADirectory`（EISDIR）；`is_exists` → `AlreadyExists`（EEXIST）。参数从 TS 的 `unknown` 收窄为 `&std::io::Error`，因为 Rust 侧所有文件 API 统一返回 `io::Error`，不需要运行时 `typeof` / `"code" in error` 检查。
- 最小代码？4 个函数共 24 行（含文档注释）；模块无新增依赖。
- 性能最好？纯 `ErrorKind` 枚举比较（单条整数比较），全部 `#[inline]`，零分配、零字符串匹配、零 error chain 遍历。

**产出**

- `core/src/support/fs_error.rs`、`core/src/support/mod.rs` 注册 `pub mod fs_error;`
- `core/tests/fs_error.rs`：5 个测试（ENOENT 只算 missing、ENOTDIR 算 not_found、EISDIR、EEXIST、Windows 原始错误码 2/3/183 映射；Unix 另有 2/20/21/17 的 `cfg(unix)` 测试）

**说明**

- 原 TS 没有对应测试文件，这里的测试是补的；本机 Windows 跑的 raw error code 测试已验证 `ERROR_FILE_NOT_FOUND` / `ERROR_PATH_NOT_FOUND` 映射为 `NotFound`、`ERROR_ALREADY_EXISTS` 映射为 `AlreadyExists`。

**下一步**：阶段 1 · `support/guards`（先调研再动手）。

---

## 2026-12-19 · 阶段 1：`support/guards`（`packages/core/src/guards.ts` → 评估后不单独迁移）

**调研来源**

- serde_json `src/value/mod.rs`（https://github.com/serde-rs/json/blob/master/src/value/mod.rs）：`Value` 是 `Null / Bool / Number / String / Array / Object(Map)` 枚举，自带 `is_object()` / `as_object()` / `as_object_mut()`，数组、null、对象天然区分。
- 逐个查看了 TS 调用方（`config/schema.ts`、`lsp/protocol.ts`、`mcp/json-rpc.ts`、`harness/hooks.ts`、`loop/message-replay.ts`）：`isRecord` 的用途都是在 `unknown` 上收窄类型后再取属性。

**四问结论**

- 是否做复杂了？TS 的 `isRecord(value)` 是因为 JS 的 `typeof null === "object"` 且数组也是对象，需要手写守卫并借类型谓词收窄 `unknown`。Rust 侧绝大多数入口是 `serde_json::Value`，枚举匹配 / `is_object()` / `as_object()` 本身就是守卫；强类型配置走 serde 反序列化，非对象会直接报错。再包一层 `is_record(&Value) -> bool` 只是 `value.is_object()` 的空壳，是多余抽象。
- 更好方案？不建 `support/guards.rs`；后续用到的地方直接 `Value::is_object()`、`as_object()` 或 `match Value::Object(map)`。（`harness/hooks.ts` 的 `errorText(error)` 在 Rust 侧错误本就是类型化的 `Error`/`String`，不涉及 record 判定。）
- 最小代码？0 行新增代码、0 新依赖。
- 性能最好？不增加函数调用包装，直接使用 serde_json 已有内联判断。

**产出**

- 无代码改动；`docs/rust-refactor-plan.md` §4 / §9 中 `guards` 的落位说明已同步为“不单独迁移”。

**下一步**：阶段 1 · `support/version`（先调研再动手）。

---

## 2026-12-19 · 阶段 1：`support/version`（`packages/core/src/version.ts` → `core/src/support/version.rs`）

**调研来源**

- Codex `codex-rs/cli/src/main.rs`（https://github.com/openai/codex/blob/main/codex-rs/cli/src/main.rs）：`#[clap(author, version)]` 用 clap 的 `version` 默认值，即 `CARGO_PKG_VERSION`；版本号只存在 Cargo 包清单一处。
- Grok Build `xai-grok-version/src/lib.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-version/src/lib.rs）：`pub const VERSION: &str = match option_env!("GROK_VERSION") { Some(v) => v, None => env!("CARGO_PKG_VERSION") };`——发布流水线可注入 `GROK_VERSION`，源码构建回退 Cargo 包版本；另有 commit 后缀 / 渠道标签 / 测试环境变量覆盖，属于发版展示需求。

**五问结论**

- 是否做复杂了？没有。Moros 只需要一个编译期版本字符串常量（HTTP `User-Agent: moros/<VERSION>`、MCP `clientInfo.version`）。
- 有没有更好的实现方案？不照抄 TS 的“手写常量 + 和 package.json 人工同步”：Rust 侧直接 `pub const VERSION: &str = env!("CARGO_PKG_VERSION");`，`core/Cargo.toml` 继承 workspace 的 `version.workspace = true`（当前 `0.1.0`），Cargo 在编译期注入，天然单一来源、不会漂移，也没有像 TS 那样“常量 + 一致性测试”的额外维护。
- 最小代码？1 个常量 + 8 行注释；0 新依赖。
- 性能最好？编译期常量，运行时零开销（内联到使用处，无分配）。
- 主流 agent harness 是否一致？**核心逻辑一致**：Codex、Grok Build 都以 Cargo 包版本为默认来源（`CARGO_PKG_VERSION`），Moros 对齐。**差异**：Grok Build 额外支持发版环境变量 `GROK_VERSION` 注入和 commit 短哈希 / 渠道标签展示；Moros 目前没有独立发版流水线与自动更新，不引入这些字段（以后需要发版注入时再加一个 `option_env!` 分支即可，不影响调用方）。**需对齐的点**：TS 的 `VERSION` 与 Cargo workspace 版本目前同为 `0.1.0`，`User-Agent` / MCP `clientInfo.version` 输出保持一致；阶段 4 接入 Tauri 时 `tauri.conf.json` 的应用版本也要对齐 workspace 版本（届时加一致性测试）。

**产出**

- `core/src/support/version.rs`、`core/src/support/mod.rs` 注册 `pub mod version;`
- `core/tests/version.rs`：1 个测试，断言 `VERSION == env!("CARGO_PKG_VERSION")` 且非空（不绑死 `"0.1.0"`，避免每次发版改测试；也不读旧 `package.json`，因为阶段 5 会删除 `packages/`）
- 日志流程从“四问”升级为“五问”，后续条目都回答主流 agent harness 一致性。

**下一步**：阶段 1 · `diff/line_diff`（先调研再动手）。

---

## 2026-12-19 · 阶段 1：`diff/line_diff`（`packages/core/src/diff/line-diff.ts` → `core/src/diff/line_diff.rs`）

**调研来源**

- Grok Build `xai-grok-pager-diff/src/lib.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-pager-diff/src/lib.rs）：用 `similar::TextDiff` 做行级 diff；`MAX_CONTEXT = 3`；整文件 diff 带 `WHOLE_FILE_DIFF_TIMEOUT = 500ms`，超时 `similar` 返回更粗但正确的结果；hunk 每行带 `text/lo/ln/tag`（旧行号/新行号/equal|insert|delete），并负责把重叠 hunk 拼接成 unified diff。
- Grok Build `xai-grok-pager-diff/Cargo.toml`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-pager-diff/Cargo.toml）：直接依赖 `similar`，不手写 LCS DP。
- `similar` 3.3 API 文档（https://docs.rs/similar/latest/similar/struct.TextDiff.html）：`TextDiff::from_slices` / `from_lines`、`iter_all_changes`（`ChangeTag` + `old_index/new_index`）、`grouped_ops(n)`（等价 unified diff 分组）；`similar` 3.3 只启 `std`+`text` 特性时零传递依赖。

**五问结论**

- 是否做复杂了？没有。TS 文件本身承担 4 件事：整文件行级 diff（含二进制/超大降级）、hunk 切分（3 行上下文）、快照文本解码（8KiB NUL 嗅探 + 2MiB 文本上限）、会话级增删行汇总。Rust 一一对应，不额外引入 UI 概念；输出结构体用 serde camelCase + `skip_serializing_if` 保持与 TS/桌面 IPC 完全一致的 JSON 形状（`oldLine/newLine` 缺失时省略）。
- 有没有更好的实现方案？用 `similar`（Myers O(ND)）替换 TS 手写的 LCS 二维 DP（O(NM)、4M 单元格时分配 16MB `Uint32Array`）；与 Grok Build 选型一致。前后缀裁剪、4M 单元格上限与 `degraded` 语义、3 行上下文窗口合并规则全部保留，保证行为/数据契约与 TS 一致（`similar` 只替换 `lcsOps` 这一段）。`summarize_change_stats` 的异步快照读取用 Rust 1.85+ 的 `AsyncFn(&str) -> io::Result<Vec<u8>>`，调用方传 `async |hash| ...` 即可，不需要 `BoxFuture`/`async_trait` 装箱。
- 最小代码？源码 365 行（含注释和结构体定义），测试 400 行 18 个用例；对外导出 `diff_lines / summarize_change_stats / looks_binary / decode_diff_text` + 数据类型。`decode_diff_text(buffer, max_bytes: Option<usize>)` 保留 TS 的可选上限参数，不额外造 Options 结构体。
- 性能最好？`similar::TextDiff::from_slices` 直接借用 `Vec<&str>` 行切片，不重新拼接整段文本；Myers 最坏情况受 4M 单元上限约束，避免大输入卡顿；`build_hunks` 消费 `Vec<Operation>` 并移动 `String` 进 hunk，不二次克隆行文本；`split_lines` 仅在含 CRLF 时拷贝一次文本；`decode_diff_text` 先按上限截断再 `from_utf8_lossy`，`looks_binary` 只看前 8KiB。
- 主流 agent harness 是否一致？**核心逻辑一致**：Grok Build 同样用 `similar` + 3 行上下文 + 带旧/新行号的 Equal/Insert/Delete 行标签，最终拼 unified diff；Moros 对齐了同一套 diff 引擎与上下文规则。**差异**：① Grok Build 的输入是 edit 工具的 `SearchReplaceEditDetail`（带 context_before/after、line_prefix，且会把多次编辑的重叠 hunk 拼接），整文件 diff 用 500ms 时间上限；Moros 当前只对完整文件 before/after 做展示 diff 和会话统计，用 TS 的矩阵单元格上限 + `degraded` 标记。② Grok Build 不做 8KiB NUL 二进制嗅探/2MiB 文本截断和按快照哈希汇总增删行，这些是 Moros 自己的展示/统计需求。**对齐结论**：diff 引擎与上下文规则已对齐；保留 Moros 的 `degraded`/`binary`/字节数字段和 camelCase 数据契约，不引入 structured edit hunk 拼接/500ms deadline（Moros 的 4M 上限已给确定性最坏边界，且无相应调用方）。

**产出**

- `core/src/diff/{mod.rs, line_diff.rs}`、`core/src/lib.rs` 新增 `pub mod diff;`
- `core/tests/line_diff.rs`：18 个测试 —— 原 `change-stats.test.ts` 的 7 个用例全部平移（路径去重净 diff、新建后删除不计、新建全增、删除全减、连续空行、多文件累加、快照缺失跳过），另补 11 个 diff 展示契约测试（CRLF 归一与行号、3 行上下文、相邻变更合并、新建/删除文件 0 起始范围、相同/空文本无 hunk、binary 选项、4,004,001 单元格降级、camelCase 序列化与行号省略、8KiB NUL 边界、解码截断与 UTF-8 替换字符）
- 依赖：workspace 新增 `similar = "3"`（`default-features = false, features = ["std", "text"]`，3.3.0 零传递依赖），`core/Cargo.toml` 引入

**踩到的坑 / 说明**

- clippy `needless_range_loop`：前后缀补 equal 操作时改用迭代器，不使用下标循环访问 `before[index]`。
- `similar` 对连续替换的 `iter_all_changes` 顺序是先 Delete 后 Insert，与原 TS LCS 回溯的 tie-break（移除优先）一致；`from_slices` 的 `old_index/new_index` 是行切片下标，加前缀 `offset + 1` 即 1 起的文件行号。
- `decode_diff_text` 的 `bytes` 始终是完整缓冲区长度（即使文本被上限截断），`text` 才按上限截断，与 TS 一致。

**下一步**：阶段 1 · `config/*`（先调研 config 目录，按依赖顺序选第一个文件动手）。

---

## 2026-12-19 · 阶段 1：`config/keys`（`packages/core/src/config/keys.ts` → `core/src/config/keys.rs`）

**调研来源**

- Codex `codex-rs/core/src/config/mod.rs`（https://github.com/openai/codex/blob/main/codex-rs/core/src/config/mod.rs）：多层配置先合并成 `TomlValue`，再用 `ConfigToml::try_from(effective_config())`（serde 强类型）解析；TOML 原生键是 snake_case，没有运行时 snake_case/camelCase 双拼写归一化。
- Moros 旧实现与测试（`config-models.test.ts`、`mcp/config.test.ts`）：配置键支持 snake_case 别名归一到 camelCase；同层双拼写必须报错；`mcp_servers` 只归一键名，server 名与条目内字段保持原样。

**五问结论**

- 是否做复杂了？没有。逻辑就是 26 个别名映射 + 递归遍历对象/数组；不引入通用配置框架。
- 有没有更好的实现方案？用 `serde_json::Value` 作为动态配置树（后续 loader 把 TOML 解析结果转成 Value 后共用这套归一化；`mcp_servers` 归一成 `mcpServers` 后原样搬运子树）；别名用 `match` 静态映射，编译成跳转表，不建 HashMap。冲突错误定义小型 `ConfigKeyConflict`（`path/previous/current` + `Display` + `Error`），文案与 TS 完全一致。按值消费 `Value`，插入新 Map 时移动子节点，避免整棵树克隆。
- 最小代码？源码 109 行（含文档注释与错误类型），测试 92 行 8 个用例；复用已有 `serde_json`，0 新依赖。
- 性能最好？单次递归遍历；`match` 查别名无哈希；子节点移动而非克隆；路径字符串只在进入分组 / 数组时构造（与 TS 一样用于报错定位）。
- 主流 agent harness 是否一致？**有差异但无需对齐**：Codex 等 Rust harness 直接 serde 反序列化强类型配置，TOML 键固定 snake_case，不处理 camelCase 别名；Moros 因为历史配置/桌面端同时存在两种拼写，必须保留递归归一化与“双拼写同层即报错”的硬拒语义（TS 数据契约）。`mcpServers` 不递归改写 server 名这一点与“MCP server 由独立解析器校验”的产品约束一致。

**产出**

- `core/src/config/{mod.rs, keys.rs}`、`core/src/lib.rs` 新增 `pub mod config;`
- `core/tests/config_keys.rs`：8 个测试（顶层别名、嵌套分组别名、`mcp_servers` 不递归改写 server 条目、数组递归、原样透传原始值与未知键、同层双拼写冲突文案、数组内冲突路径带下标、`mcpServers` 与 `mcp_servers` 同层冲突）

**踩到的坑 / 说明**

- `canonical_key` 返回借用自 `key` 的 `&str`，随后需要把 `key` move 进错误对象；先把原始键 `clone` 进 `original_by_canonical` 解决借用冲突。
- 已知轻微差异：`serde_json::Map` 默认是 `BTreeMap`，输出键和冲突判定顺序按字典序，而 TS/TOML 是插入顺序；JSON 对象语义等价，仅“双拼写冲突时报 previous/current 的先后”可能与 TS 相反（两者键名都会写出）。后续若发现 skipped 列表顺序依赖插入顺序，再统一启用 `serde_json` 的 `preserve_order` 或改用有序 map。
- TOML 一侧暂未引入 `toml` crate（本模块只处理动态 `Value`）；loader 迁移时再一并引入并验证 `toml::Value` → `serde_json::Value` 转换。

**下一步**：阶段 1 · `config/secrets`（先调研再动手）。

---

## 2026-12-19 · 阶段 1：`config/secrets`（`packages/core/src/config/secrets.ts` → `core/src/config/secrets.rs`）

**调研来源**

- 原实现 `packages/core/src/config/secrets.ts`（80 行）及调用方：`config/model-discovery.ts`、`config/resolve-providers.ts`、`mcp/config.ts`、`core.ts`。生产调用只传 `env` / `signal`，`runCommand` 仅 `core.ts` 传默认的 `runSecretCommand`，没有外部自定义 runner。
- Grok Build `xai-grok-secrets/src/lib.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-secrets/src/lib.rs）与 `src/sanitizer.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-secrets/src/sanitizer.rs）：定位是“出站遥测/日志脱敏”（Sentry / Mixpanel / product-event scrubbing），用 `regex` 静态正则集（`LazyLock<RegexSet>` + `walk_json_strings`）扫描字符串值里的真实密钥形状（`sk-`/`ghp_`/JWT/PEM/URL query 等），命中替换成 `[REDACTED_SECRET]`；它**不做** `${ENV}` / `!command` 密钥解析。
- tokio 文档与 `tokio-util` 特性页：子进程用 `tokio::process::Command`（tokio 需开启 `process` 特性）；取消统一用 `tokio_util::sync::CancellationToken`（`tokio-util` 开启 `rt` 特性，带来 `futures-util`/`slab` 等少量传递依赖，后续阶段也会复用）。

**五问结论**

- 是否做复杂了？没有。功能就是三件小事：① 整串 `${NAME}` 读环境变量；② `!command` 调 shell 取首行并 trim；③ `redact_secrets` 递归替换疑似密钥字段的字符串值为 `***`。不引入通用表达式模板、不解析 shell、不内嵌密钥库；不做 TS 里的可注入 `runCommand` 公开选项（生产没有自定义 runner 调用方，测试注入留在私有 `resolve_secret_with`，避免 API 为测试多开洞）。
- 有没有更好的实现方案？错误用两个小枚举对齐 TS 文案：`SecretError::{MissingEnv, EmptyCommand, CommandFailed}` 与 `SecretCommandError::{Aborted, Start, Io, Exited, OutputTooLarge}`；`${NAME}` 用 `parse_env_placeholder` 手写校验 `[A-Za-z_][A-Za-z0-9_]*`（不引入 `regex`）；`redact_secrets` 对 `serde_json::Value` 按值递归，键名用小写包含 + 手写 `api.?key`（`api` 与 `key` 之间 0 或 1 个 Unicode 字符）判定，按键名匹配并只替换字符串值；shell 选择保持 TS 一致（Windows `ComSpec ?? "cmd.exe"` + `["/d","/s","/c"]`，Unix `SHELL ?? "/bin/sh"` + `["-lc"]`），Windows 加 `CREATE_NO_WINDOW`，子进程设 `kill_on_drop(true)`。
- 最小代码？源码约 340 行（含注释与 3 个内部单测），测试约 190 行 12 个集成用例；复用已有 `serde_json`/`tokio`，仅新增 `tokio` 的 `process` 特性与 `tokio-util`（`rt`）。
- 性能最好？环境变量/字面量路径零子进程、零多余分配（仅返回 `String`）；`redact_secrets` 按值移动 `Map`/数组元素，仅对命中字段写入静态 `"***"`，不克隆整棵 JSON；`!command` 用 8 KiB 缓冲区流式读 stdout，超过 64 KiB 立即 `start_kill` + `wait`，避免无界缓冲；`CancellationToken` 用 `tokio::select!` 在读取输出和等待退出两个阶段都能即时中止子进程（`biased` 优先取消）；stdout 按 `from_utf8_lossy` 解码，与 Node `setEncoding("utf8")` 的替换字符行为一致。
- 主流 agent harness 是否一致？**不一致，判断后无需对齐解析语义，只保留脱敏思想上的共性**。Grok Build `xai-grok-secrets` 做的是“出站遥测字符串按密钥形状脱敏”，Moros 做的是“配置对象按键名脱敏 + `${ENV}`/`!command` 取密钥”；两者目标不同：Moros 的 `redactSecrets` 结果会经 `parseProvidersFile` 回填并被桌面端展示/日志使用，必须保留“键名命中替换为 `***`、保留对象结构、只替换字符串值”的既有契约，不能改成 Grok 的 `[REDACTED_SECRET]` 字符串扫描，否则会改变配置展示/落盘语义；`!command` 与 `${ENV}` 是 Moros 现有配置格式的一部分，保持 TS 语法与错误文案，不按 Grok/Codex 的纯环境变量/鉴权文件模式删掉。**差异记录**：① TS 的 64 KiB 上限按 UTF-16 字符数，Rust 按 UTF-8 字节数，超限同样终止命令并被 `resolve_secret` 折叠为 `Secret command failed`；② TS 把 stderr 设为 pipe 但不读，Rust 直接设为 `Stdio::null()`（输出不可观测，且避免 stderr 写满导致子进程卡死）；③ `run_secret_command` 的 I/O 错误直接暴露为带原因的 `SecretCommandError::Io`（JSON 配置解析结果一致，经 `resolve_secret` 仍统一为 `Secret command failed`），被信号杀死时的 `Exited(None)` 文案对齐 Node 模板的 `Secret command exited with code null`。

**产出**

- `core/src/config/secrets.rs`（导出 `resolve_secret`、`run_secret_command`、`redact_secrets`、`SecretResolverOptions`、`SecretError`、`SecretCommandError`；含 3 个内部单测）
- `core/src/config/mod.rs` 注册 `pub mod secrets;` 并 re-export；`core/Cargo.toml` 引入 `tokio-util`
- 依赖：workspace `tokio` 增加 `process` 特性；新增 `tokio-util = { version = "0.7", default-features = false, features = ["rt"] }`
- `core/tests/config_secrets.rs`：12 个测试（`${ENV}` 精确解析、缺失/空值报错含变量名、非占位符原样透传、空命令报错、真实 shell `echo hello` 取首行、非零退出与空输出折叠为 `Secret command failed`、`run_secret_command` 非零退出码文案、预取消令牌不启动子进程、运行中取消杀掉子进程、输出超 64 KiB 杀进程、递归脱敏嵌套对象/数组/非字符串值、非容器原样透传）；另 `secrets.rs` 内 3 个单测覆盖默认 runner 的命令参数 trim/首行裁剪、错误折叠及 `api.?key` 边界

**踩到的坑 / 说明**

- `tokio::process::ChildStdout` 不是 `tokio::io::ChildStdout`，导入路径要写对。
- `resolve_secret_with` 的临时 runner 闭包若返回借用 `cancel` 的 future，会触发闭包生命周期不满足（`'1` 必须活得比 `'2` 长）；改为把 `CancellationToken` clone 后按值传入 runner（`CancellationToken::clone` 只是引用计数），future 自包含且不引入额外开销。
- `tokio::process::Command::creation_flags` 是 tokio `Command` 的固有方法（Windows），不需要再 `use std::os::windows::process::CommandExt`，否则 clippy 报 unused import。
- 跨平台测试命令不能假定 `echo` 空参数：Windows `cmd` 下裸 `echo` 会输出回显状态（且受代码页影响）；空输出用 `ver > nul`（Windows）/ `true`（Unix），超限输出用 `for /L`（Windows）/ `yes x | head -c 70000`（Unix）。
- `cargo test -p moros-core config_secrets` 是“按测试函数名过滤”，会把集成测试文件里的 12 个测试全部过滤掉；跑指定集成测试应使用 `cargo test -p moros-core --test config_secrets`。

**下一步**：阶段 1 · `config/bootstrap`（先调研再动手）。

---

## 2026-12-19 · 阶段 1：`config/bootstrap`（`packages/core/src/config/bootstrap.ts` → `core/src/config/bootstrap.rs`）

**调研来源**

- 原实现 `packages/core/src/config/bootstrap.ts`（104 行）与调用方 `packages/terminal/src/cli/bin.ts`：只有 CLI 真实进程入口调用 `ensureConfigFiles(homedir())`，且 `--version` / `--help` / `-v` 不触发；目前 `boot` 结果未消费，初始化失败静默不影响启动。
- Grok Build `xai-dirs/src/lib.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-dirs/src/lib.rs）：`grok_home()` 用 `OnceLock` 缓存，`std::fs::create_dir_all(&home)` 失败只 `tracing::warn`，不返回错误；不生成本地配置文件骨架。
- Grok Build `xai-grok-config/src/loader.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-config/src/loader.rs）：`load_toml_file` 对 `NotFound` 返回空表，空文件也返回空表；配置文件缺失是正常路径，不靠启动时写模板兜底。
- OpenIDEA `src-tauri/src/lib.rs`（https://github.com/l0ng-ai/openidea/blob/main/src-tauri/src/lib.rs）：启动/headless 入口用 `let _ = std::fs::create_dir_all(&config_dir)` 创建配置/数据目录，忽略失败，同样不写默认配置文件。
- Codex `codex-rs/config/src/lib.rs`、`config_toml.rs`（https://github.com/openai/codex/blob/main/codex-rs/config/src/lib.rs）：配置由多层可选 TOML 合并（`ConfigToml` 全字段 `Option`/`Default`），用户文件只在显式编辑命令（`ConfigEditsBuilder`）时用 `toml_edit` 写回，启动不自动生成模板。

**五问结论**

- 是否做复杂了？没有。原 TS 是 104 行：建 `.moros` 目录 + 用排他写 `wx` 尝试创建两个固定文件（`providers.json` 空注册表、`config.toml` 注释模板），已存在跳过、其它失败收集到 `errors` 返回，全程不抛。Rust 不做模板引擎、不做配置合并/校验（那是 loader/schema 的事），只保留这两个固定常量和 best-effort 行为。
- 有没有更好的实现方案？目录用 `tokio::fs::create_dir_all`；文件用 `tokio::fs::OpenOptions::new().write(true).create_new(true)` 对应 Node 的 `wx`（`O_CREAT|O_EXCL`），并发启动时只有一个进程能创建成功，另一个得到 `AlreadyExists` 后静默跳过；复用已有 `support::fs_error::is_exists` 判断 `AlreadyExists`。**不用** `support::atomic_file`：它通过临时文件 + rename 覆盖目标，与“已存在绝不覆盖”冲突且多一次落盘。返回类型 `BootstrapResult { created: Vec<PathBuf>, errors: Vec<String> }`，字段与 TS 对应，路径用 Rust 原生 `PathBuf`，错误文案保持 `Cannot create {path}: {error}` 前缀。模板内容通过旧 TS 实现生成夹具文件（`providers.json` 22 字节、`config.toml` 1394 字节，含最后换行和 `${DOCS_TOKEN}` 示例）逐字节对齐。
- 最小代码？源码约 130 行（其中 65 行是原样配置模板常量），0 新依赖；对外只导出 `ensure_config_files` 与 `BootstrapResult`，不暴露模板常量。
- 性能最好？启动时只做 1 次 `create_dir_all` + 2 次 `open(create_new)`，不读取已有文件内容、不解析、不序列化；无额外内存分配（除新建路径字符串）；异步 I/O 不阻塞运行时；模板是 `'static` 常量，写失败即返回结果继续启动。
- 主流 agent harness 是否一致？**核心容错逻辑一致，但“写模板文件”是 Moros 自己的产品设定，判断无需对齐成主流做法**。Grok Build 只确保 home 目录存在、配置缺失按空配置处理；OpenIDEA 也只 best-effort 建目录；Codex 启动只读可选分层配置，不自动写模板。Moros 首次运行给用户两个可见的落点/带注释示例（且 `apiKey: ""` 不写密钥），这是现有 CLI 用户体验与文案契约的一部分，改了会改变首次运行磁盘结果；因此保留 TS 行为。**差异记录**：① Grok Build 用 `dunce::canonicalize` + 全局缓存解析 home；Moros 由调用方显式传 `home_dir`（CLI 传 `homedir()`，桌面端未来传 `MOROS_HOME`），函数本身不缓存、可注入，便于测试与迁移；② OpenIDEA 忽略错误完全不返回，Moros 沿用 TS 把 best-effort 失败放进 `BootstrapResult.errors`（不抛出，调用方可选择展示）；③ 错误详情文本来自 Rust `io::Error`（含 `(os error N)` 且本地化），前缀 `Cannot create {path}: ` 与 TS 一致，未逐字复制 Node 的 `EACCES: ...` 文本。

**产出**

- `core/src/config/bootstrap.rs`（`ensure_config_files`、`BootstrapResult`；模板常量与 TS 逐字节一致）
- `core/src/config/mod.rs` 注册 `pub mod bootstrap;` 并 re-export
- `core/tests/fixtures/bootstrap/{providers.json, config.toml}`（由旧 TS 实现真实生成后拷贝，作为字节级夹具）
- `core/tests/config_bootstrap.rs`：Windows 本地 4 个用例（首次创建目录与两文件并逐字节比对夹具、重复调用幂等且不覆盖、只缺一个时只补缺的且保留已有内容、`.moros` 被普通文件占位时报错但不 panic）；另有 1 个 `#[cfg(unix)]` 用例覆盖“单个文件非 EEXIST 失败记录错误并继续建另一个文件”（只读目录模拟权限错误，root 环境自动跳过），Linux CI 生效

**踩到的坑 / 说明**

- TS 模板里的 `\${DOCS_TOKEN}` 在 JS 模板字符串中实际写成 `${DOCS_TOKEN}`，Rust raw string 直接按最终落盘内容写；用 Node 直接 import 旧 `bootstrap.ts` 导出夹具，避免手抄长模板出错。
- Node 的 `wx` 与 Rust `create_new(true)` 都基于 `O_CREAT|O_EXCL`：目标已存在（包括同名目录）都返回 `AlreadyExists` 并静默跳过，与 TS `isExists` 语义一致。
- 文件错误分支测试在 Windows 难以无特权稳定模拟（目录 ACL 繁琐）；用 `#[cfg(unix)]` + 0o555 目录在 Linux CI 覆盖，并在测试里对 root 环境做早退保护，避免 CI 以 root 运行时误报。
- 写入模板未调用 `sync_all`：TS `writeFile` 普通写也不 fsync，这两个文件只是首次展示示例，loader 容忍缺失/空；保持最小行为，不做额外落盘开销。

**下一步**：阶段 1 · `config/model_ref`（先调研再动手）。

---

## 2026-12-19 · 阶段 1：`config/model_ref`（`packages/core/src/config/model-ref.ts` → `core/src/config/model_ref.rs`）

**调研来源**

- 原实现 `packages/core/src/config/model-ref.ts`（27 行）、测试 `model-ref.test.ts`（5 个用例）与调用方 `core.ts`（`review_model`、`compact_model` 两处，解析后 `provider ?? 当前 provider` 处理缺省）。
- Codex `codex-rs/config/src/config_toml.rs`（https://github.com/openai/codex/blob/main/codex-rs/config/src/config_toml.rs）：`model: Option<String>` 与 `model_provider: Option<String>` 是两个独立字段，模型 id 原样作为字符串使用，不按 `/` 拆供应商。
- OpenIDEA `crates/ide-agent/src/lib.rs`（https://github.com/l0ng-ai/openidea/blob/main/crates/ide-agent/src/lib.rs）：任务里 `task.provider` 与模型选项 `model` 分开保存；唯一对模型 id 的 `/` 处理是显示短名 `rsplit('/').next()`，不承担“从组合串解析供应商”的职责。
- Grok Build `xai-grok-models/src/lib.rs`（https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-models/src/lib.rs）：默认模型是 `default_models.json` 里的纯模型 ID 字符串（`default` / `models[].model`），没有 `provider/model` 组合串拆分的解析器。

**五问结论**

- 是否做复杂了？没有。原功能就 10 行逻辑：trim → 找首个 `/` → 前缀和后缀都非空且前缀在已注册供应商里才拆成 `provider/model`，否则整串当模型 id。Rust 不引入通用 provider 路由、不做模型存在性校验、不做回退，缺省 provider 仍由调用方用会话当前供应商补齐。
- 有没有更好的实现方案？返回值用借用结构体 `ModelRef<'a> { provider: Option<&'a str>, model: &'a str }`（原 TS 返回新对象里的子串，Rust 侧零拷贝），实现为 `Copy`；用 `split_once('/')` 一次找首个斜杠，保留后缀里其余斜杠；供应商存在性通过 `impl Fn(&str) -> bool` 闭包注入（调用方传 `|name| providers.providers.contains_key(name)`），这样**不依赖尚未迁移的 `schema::ProvidersFile`**、不临时造 `HashSet`、闭包单态化后就是一次 map 查询；补 `Serialize` 且 `provider` 加 `skip_serializing_if = "Option::is_none"`，保持 TS 对象“缺省时不带 provider 键”的 JSON 形状（当前仅内部使用，不改变任何现有行为）。
- 最小代码？源码约 45 行（含注释与类型），测试 8 个用例（原 5 个全部平移 + 3 个边界），0 新依赖；对外只导出 `parse_model_ref` 与 `ModelRef`。
- 性能最好？单次 `trim` + 单次 `split_once` 扫描，无堆分配、无字符串拷贝、无临时集合；`ModelRef` 是 24 字节左右的 `Copy` 值；闭包查询直接命中调用方 map，复杂度等于 map 查找本身。注释写明调用方传入查表闭包，避免误以为每次构造集合。
- 主流 agent harness 是否一致？**主流把 provider 与 model 分开存字段（Codex 的 `model_provider`/`model`、OpenIDEA 的 `task.provider`/模型选项、Grok Build 的纯模型 ID），没有 Moros 这种“单个字段可写 `provider/model`”的组合串解析，判断无需对齐成主流做法**。Moros 的 `compact_model` / `review_model` 是单字符串配置项，且 OpenRouter 等模型 id 本身常含 `/`（`meta-llama/llama-3-70b`），因此必须保留“只有前缀确实是已注册供应商才拆”的启发式，不能简单按 `/` 一刀切；TS 现有行为就是数据/配置契约，逐条保留。**差异记录**：① TS 在运行时用 `providers.providers[candidate] !== undefined` 判断；Rust 用注入闭包，调用方语义等价（含大小写敏感，键名精确匹配）；② Rust 的 `ModelRef` 借用输入切片，调用方需要长期保存或跨任务移动时自行 `to_owned()`，对解析结果本身无行为差异；③ TS 测试只比较普通对象；Rust 额外钉死 `Serialize` 时缺省 provider 不出现 `provider: null`，与 TS JSON 化结果一致。

**产出**

- `core/src/config/model_ref.rs`（`parse_model_ref`、`ModelRef<'a>`）
- `core/src/config/mod.rs` 注册 `pub mod model_ref;` 并 re-export
- `core/tests/model_ref.rs`：8 个测试（已注册前缀拆分、纯模型 id 省略 provider、未注册前缀整串保留、空前缀/空后缀不拆、首尾空白 trim、已注册前缀后保留模型 id 内的额外斜杠、大小写敏感与空/纯空白输入、序列化省略缺省 provider）

**踩到的坑 / 说明**

- 不要用 `split('/')` 收集所有段：TS 只按**第一个**斜杠切，`hiyo/org/model` 应得到 provider=`hiyo`、model=`org/model`；`split_once('/')` 正好对应 `indexOf` + `slice`。
- 测试里闭包捕获局部 `BTreeMap` 时返回的 `ModelRef<'_>` 生命周期只绑定输入 `value`、不绑定闭包或表，Rust 会自动推断；不需要把模型引用存进闭包或额外克隆 map。
- `Serialize` 的 `skip_serializing_if` 不能省略，否则 `provider: None` 会输出 `"provider": null`，与 TS 对象缺键不同。

**下一步**：阶段 1 · `config/schema`（先调研并评估其依赖的 `mcp/config` 校验解析顺序，再动手）。

---

## 2026-12-19 · 阶段 1：`mcp/config`（`packages/core/src/mcp/config.ts` → `core/src/mcp/config.rs`）

**为什么先迁它**

- `config/schema.ts` 的 `parseConfig` 直接调用 `parseMcpServers(mcpServers)`；先把 `mcp/config` 作为独立功能迁完并测试通过，`config/schema` 才能只做自己那层配置校验，不把两块逻辑搅在一起。

**调研来源**

- 原实现 `packages/core/src/mcp/config.ts`（183 行）、`packages/core/src/mcp/types.ts`、测试 `packages/core/tests/mcp/config.test.ts`（配置解析/环境变量/草稿校验部分；项目级装载用例留到 `config/loader`）。
- Grok Build `xai-grok-config/src/mcp_server_config.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-config/src/mcp_server_config.rs）：serde 模型用 untagged transport enum `Stdio`/`StreamableHttp`，`McpConfig` 读 `mcpServers`（`IndexMap` 保序），有 `KNOWN_MCP_SERVER_FIELDS` 字段清单、blank command/url 检查、`enabled` 默认 true、额外 OAuth 字段，并对 transport 字符串做 `$VAR` 展开。
- Codex `codex-rs/config/src/mcp_types.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/config/src/mcp_types.rs）：`RawMcpServerConfig` + 自定义 `TryFrom` 校验，`Stdio`/`StreamableHttp` untagged enum，`command` 与 `url` 互斥，`throw_if_set` 报 `"{field} is not supported for {transport}"`，两者都缺报 `"invalid transport"`；`enabled` 默认 true，另有 `env_vars`/`cwd`/`bearer_token_env_var` 等字段。
- Claude Code 官方文档（https://code.claude.com/docs/en/mcp）：`.mcp.json` 顶层 `mcpServers`；stdio 用 `command`/`args`/`env`，http/sse 用 `type`+`url`+`headers`；`type` 接受 `streamable-http` 别名；**有 url 但无 type 会按配置错误跳过该 server**；环境变量支持 `${VAR}` 与 `${VAR:-default}`。
- pi agent（开源仓库 https://github.com/earendil-works/pi，官方文档 https://docs.pi.dev/latest/mcp）：`mcpServers` 结构；server 名只允许字母、数字、`_`、`-`；`type` 可省略，`command` 推断 stdio、`url` 推断 http；显式 `type` 支持 `stdio`/`http`/`streamable-http`（拒绝 `sse`）；无效条目报告后跳过、不阻止其它 server；`env`/`headers` 值支持 `${ENV}` 与整串 `!command`；另有 cwd/OAuth/exposure 等额外字段，项目配置按名覆盖用户配置。
- ZCode 开源仓库（https://github.com/zai-org/ZCode）`apps/zcode-cli/docs/usage/07-mcp.md`：运行配置用 `mcp.servers` 映射，**每个 server 必须声明 `type`**（`stdio`/`http`/`sse`），字段有 `command`/`args`/`url`/`headers`/`enabled`/`timeoutMs`/`oauth` 等；同名 server 用户配置优先于项目配置。
- deepseek harness：查了 GitHub `deepseek-ai` 组织与公开搜索，截至本次调研未找到官方开源 coding agent harness 仓库，也未找到官方 MCP 配置规范文档；本次无法做逐字段对比，不编造其配置规则。

**五问结论**

- 是否做复杂了？没有。原功能是 183 行：`parseMcpServers` 逐条容错解析 `[mcp_servers]`、推断传输类型并给默认值；`resolveMcpEnvironment` 解析 env/headers 里的 `${ENV}` 与 `!command`；`validateMcpServerDraft` 复用前者的规则校验设置页草稿。Rust 不引入 zod 式通用 schema 框架，不把主流 harness 的 OAuth/cwd/exposure 等 Moros 没有的字段带进来。
- 有没有更好的实现方案？类型用 `McpServerType` enum（`stdio`/`http`/`sse`，小写 serde 线名）+ `McpServerConfig`（`camelCase` 线名，`type` 映射到 `server_type`，可选字段 `skip_serializing_if`，保持 TS JSON 形状）；解析入口仍接收 `Option<&Value>` 并**手写严格字段校验**，因为需要 zod 那种“逐条跳过 + 首条可读原因（字段路径）”的诊断粒度，直接 `serde` 反序列化整个映射做不到逐条原因；URL 校验用 `url` crate（`Url::parse` + `http`/`https` 协议判断），避免手写半吊子 URL 解析，后续 `config/schema` 的 `baseUrl`/`httpProxy` 与 HTTP 客户端也会复用它；`${ENV}` 内嵌替换手写单次扫描，不引入 `regex`；`!command` 直接复用 `config::secrets::resolve_secret`；`ConfigSkip` 先放在 `config/mod.rs` 作为配置诊断共用类型，后续 `config/schema`/`loader` 直接复用；`validate_mcp_server_draft` 使用带 `#[serde(deny_unknown_fields)]` 的 `McpServerDraft`（字段名与 TOML 一致）序列化后复用 `parse_mcp_servers`，避免两处规则漂移。
- 最小代码？新增 `core/src/mcp/{mod.rs,types.rs,config.rs}` 三个小文件，约 360 行源码 + 测试；只新增 `url = "2"` 一个 workspace 依赖（主要因 URL 校验，后续配置 schema/LLM 适配层会继续用）。不实现 MCP 传输/连接/管理器，那些仍属阶段 2 的 `mcp` 模块。
- 性能最好？每层只做一遍 `serde_json::Value` 遍历，不为校验克隆整棵对象；通过的字段直接 move 进 `McpServerConfig`，`headers`/`env` 用 `BTreeMap`（数据契约无键序要求）；环境变量展开单次扫描、无正则编译、无中间正则匹配；`url` 只在出现 `url` 字段时解析一次；异步环境解析按顺序 await，不额外 spawn（server 配置通常只有几个 env/header，保持最小调度开销）。
- 主流 agent harness 是否一致？**大方向一致（`mcpServers` 表、stdio 用 command、远程用 url+headers、`${ENV}`/`!command` 语法、无效条目跳过），细节各有差异，判断保持 Moros 既有契约、不对齐其它 harness 的私有字段**：
  - 与 pi agent 最接近：同样的名称规则、`type` 省略时按 command/url 推断、逐条跳过、`${ENV}` 内嵌替换、整串 `!command`。**差异**：pi 拒绝 `sse`、支持 `streamable-http` 别名与 cwd/OAuth/exposure，并保留未知字段；Moros 保留 `sse` 解析（连接阶段再明确不支持，现有测试契约），拒绝 `streamable-http` 别名，严格拒绝未知字段并跳过该条目。**对齐判断**：保留 Moros 的 `sse` 解析态和严格字段校验（手写配置拼错字段名能立即看到诊断，比静默接受更安全）；不加入 Moros 不需要的 `streamable-http` 别名/OAuth/cwd。
  - 与 Claude Code 一致的是 `mcpServers` 形状、stdio/HTTP 字段与 `${VAR}` 语法；Claude 要求 URL 条目显式 `type`、支持 `${VAR:-default}`，Moros 现有契约允许省略 `type` 自动推断且只支持 `${VAR}`（与 `config/secrets` 的语法一致），**不对齐**：避免同一项目里出现两套变量语法，也不破坏现有 `providers.json` 示例的 `${DOCS_TOKEN}` 写法。
  - 与 Grok Build/Codex/ZCode 的差异主要是配置形状与额外能力：Grok/Codex 用类型化 transport enum/额外设置字段，ZCode 用嵌套 `mcp.servers` 且强制声明 `type`；Moros 沿用扁平 `mcp_servers`/`mcpServers`、`type` 可推断、`timeout`（秒）字段名与逐条跳过返回诊断列表。**对齐判断**：配置键和磁盘格式属于既有数据契约，不能改；逐条容错并把 skipped 返回给调用方（Codex 是校验失败整体报错）对桌面端诊断更友好，保留。
  - deepseek harness 未找到官方开源实现/官方 MCP 配置文档，无法对比，不做臆测对齐。

**产出**

- `core/src/mcp/types.rs`：`McpServerType`（`stdio`/`http`/`sse` 小写线名）、`McpServerConfig`（`camelCase` JSON 形状，`type` 来自 `server_type`，`command`/`url`/`timeoutSeconds` 为 `None` 时省略，`args`/`headers`/`env` 始终输出，`disabled` 默认 `false`）。
- `core/src/mcp/config.rs`：`parse_mcp_servers`、`resolve_mcp_environment`、`validate_mcp_server_draft`、`McpServerDraft`、`ParsedMcpServers`、`ResolvedMcpEnvironment`、`McpEnvironmentError`。
- `core/src/mcp/mod.rs`：注册并 re-export；`core/src/lib.rs` 注册 `pub mod mcp;`。
- `core/src/config/mod.rs`：新增共用的 `ConfigSkip { path, reason }`（后续 `config/schema`/`loader` 直接复用）。
- 依赖：workspace 新增 `url = "2"`（`core` 引用；锁定 `url 2.5.9` 及其 `idna`/`icu_*` 传递依赖，共 29 个 lock 条目）。
- `core/tests/mcp_config.rs`：13 个测试（stdio 推断 + 序列化形状、http 推断与 headers、sse 保留、command/url 互斥与缺失、非法名称/未知字段/类型错误逐条跳过、顶层非表输入与缺失区分、URL 协议与传输必填校验、`${ENV}` 内嵌替换、缺失变量报错含变量名、`!command` 与空环境变量及非法占位符原样保留、草稿默认值规范化、草稿 http/timeout/disabled 与非法名称/互斥/缺传输报错、草稿未知字段与 ftp URL 拒绝）。

**踩到的坑 / 说明**

- `parse_mcp_servers` 接收的是 `mcpServers` 表本身（`Option<&Value>`），不是整个 `config` 对象；`None` 表示未配置返回空结果，`Some(Value::Null)`/数组/字符串等非对象值返回 `mcp_servers: expected a table of server entries`（对应 TS `undefined` 与 `null` 的区分）。`config/schema` 调用时传 `value.get("mcpServers")`。
- 环境变量展开语义与 `config/secrets` 有一处刻意区别：内嵌 `${ENV}` 只有变量“未定义”才报错（`Environment variable X is not set`），值为空串时替换成空串；整串 `${ENV}` 走 `resolve_secret`，空值仍算缺失（`Secret environment variable X is not set`）。测试已钉住空串行为。
- 手写 `${ENV}` 扫描器只按字节推进 ASCII 占位符边界，非 ASCII 文本原样切片，UTF-8 安全；不匹配的 `${BAD-NAME}` 保留原文，与 JS 全局正则 `replace` 一致。
- 已知差异：`serde_json::Map` 默认是 `BTreeMap`，`parse_mcp_servers` 遍历 `[mcp_servers]` 时按名称字典序输出 `servers`/`skipped`（TS `Object.entries` 保持源对象插入顺序）；配置对象本身没有顺序契约，与 `config/keys` 已记录的差异同源。若后续桌面端要求严格保持配置文件行顺序，再在 loader 层决定是否启用 `preserve_order`。
- 字段校验失败原因采用简洁英文并把字段路径写进 reason（如 `timeout must be a positive integer at timeout`），没有逐字复刻 zod 英文模板；对外契约固定的原因文案（名称规则、command/url 互斥/缺失、`a {type} server must set url`、`url must use http or https at url`、`Unrecognized key: "..."`、草稿中文名称错误）均与 TS 对齐。
- `McpServerDraft` 加 `#[serde(deny_unknown_fields)]`，类型层已经拒绝未知字段；`validate_mcp_server_draft` 通过 `serde_json::to_value` 复用 `parse_mcp_servers`，避免规则两处漂移。

**下一步**：阶段 1 · `config/schema`（先调研并记录五问，再动手）。

---

## 2026-12-19 · 阶段 1：`config/schema`（`packages/core/src/config/schema.ts` → `core/src/config/schema.rs`）

**调研来源**

- 原实现 `packages/core/src/config/schema.ts`（283 行，末尾重复声明了一次 `ParsedProvidersFile`，无行为影响）、`config/loader.ts`、`config/settings.ts`、`core.ts` 调用点；验收测试 `config-models.test.ts`、`provider-models.test.ts`、`mcp/config.test.ts` 的 `parseConfig` 用例。
- Grok Build `xai-grok-config/src/lib.rs` / `loader.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-config/src/loader.rs）：多层 TOML（managed/requirements/user）深层合并，单层坏掉只告警跳过，不拖死其它层；`xai-grok-models` 有独立类型化模型配置；配置层以原始 `toml::Value` 为主，再做校验/归一。
- Codex `codex-rs/config/src/config_toml.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/config/src/config_toml.rs）：`ConfigToml` 用 serde 强类型字段 + `Option`/`Default`，`model_providers: HashMap<String, ModelProviderInfo>` 独立注册表，部分字段有 `#[schemars(deny_unknown_fields)]` / range 约束；加载时统一校验，错误会阻止配置生效。
- Claude Code 官方 docs `https://code.claude.com/docs/en/settings`：`settings.json` 严格 JSON（注释/尾逗号直接 Settings Error），提供 JSON Schema（`json.schemastore.org`）做编辑器补全；按 managed / 命令行 / project-local / shared-project / user 优先级覆盖。
- pi agent 官方 docs `https://docs.pi.dev/latest/settings`：`settings.json` 有公开 JSON schema、每项字段列出类型和默认值（如 `retry.maxRetries=3`、`compaction` 默认值、`httpProxy` 仅 agent 目录可设），项目配置覆盖用户配置。
- ZCode 开源仓库 `apps/zcode-cli/docs/usage/03-config.md`（https://github.com/zai-org/ZCode）：个人模型配置与运行配置分文件、按内置默认/用户/项目/环境变量叠加；错误字段可能整份失效或部分跳过。
- deepseek harness：仍未检索到官方开源 coding agent harness 仓库或官方配置 schema 文档，本次无法逐字段对比，不编造规则。

**五问结论**

- 是否做复杂了？没有。原功能是“一份 schema 定义 + 两个逐条容错解析入口”：`parseProvidersFile` 校验供应商注册表（供应商骨架与每个模型独立容错、重名保留首个、空 models 保留供应商、模型全坏则整供应商一条 skip）；`parseConfig` 校验 TOML 合并后的应用配置（类型/默认值/范围/枚举，未知顶层键与 6 个嵌套组未知键剥离并记录，复用 `parseMcpServers` 解析 MCP 表）。Rust 不引入运行时通用 schema 框架，直接用强类型结构体 + serde 反序列化 + 补齐范围校验；不把 Codex/Grok 的多层合并、profile、feature toggle 等 Moros 没有的配置带进来。
- 有没有更好的实现方案？类型全部落地为 Rust 结构体/枚举（`AppConfig`、`ProviderConfig`、`ModelConfig`、`ModelInputType`、`ModelCapability` 及各分组配置），字段 `camelCase` 线名与 TS JSON 形状逐一对齐；默认值放在 `Default` 实现 + serde `default` 上；范围/URL 校验在反序列化后集中做，错误用可读字符串（`Err(String)`，后续 loader/settings 直接映射为现有错误展示）。针对 zod `.optional()` 拒绝显式 `null` 而 serde `Option` 默认把 `null` 当 `None` 的差异，用 `deserialize_with = "deserialize_some"` 让“缺字段用默认、显式 null 报类型错误”；未知字段保持 serde 默认忽略（对应 zod 剥离）。URL 校验复用已引入的 `url` crate。`serde_json` 开启 `preserve_order`（引入 `indexmap` 及其少量传递依赖），让 `Value` 对象按输入顺序遍历，`skipped` 路径顺序与 TS 的 `Object.keys` 测试一致，同时也修正了之前 `config/keys`、`mcp/config` 记录的键序差异；模型/供应商解析后的 `Map` 输出仍用 `BTreeMap`/结构体，不承诺 provider 条目顺序（与原 TS 对象键序差异记录在案）。
- 最小代码？只新增 `core/src/config/schema.rs` 一个实现文件 + `core/tests/config_schema.rs`，复用已有 `ConfigSkip`、`parse_mcp_servers`、`url`；不新增独立 schema 抽象层；`parseConfig` 与带显式 MCP 参数的入口拆成 `parse_config` / `parse_config_with_mcp_servers` 两个薄包装（Rust 没有默认参数，且 `loader` 后续需要显式传入项目外提的 `globalMcpServers`）。依赖仅给 `serde_json` 打开 `preserve_order` 特性。
- 性能最好？serde 直接从 `Value` 反序列化到最终结构体，未成功前不构建中间 map；`parse_providers_file` 解析供应商骨架时只为 5 个基字段做小 map 拷贝，不复制整段 `models` 数组，再逐模型反序列化；未知键检查直接遍历原始 `Value` 对象，一次 O(k) 集合查找；不含正则/临时字符串拼接（错误路径除外）；`preserve_order` 的 `IndexMap` 相比 `BTreeMap` 查找仍为 O(1)，对象条目很少，开销可忽略。
- 主流 agent harness 是否一致？**“强类型 schema + 默认值 + 加载时校验”方向一致；但 Moros 的“逐条容错 + 未知键剥离上报 + 双文件 TOML/JSON 契约”是既有 ADR-15 产品设计，不对齐成其它 harness 的整文件失败或分层 schema**：
  - Codex `ConfigToml` 强类型 + 默认值 + 范围约束与 Moros 一致；但 Codex 对很多字段用 `deny_unknown_fields`/整体校验，一个坏字段会让配置校验失败；Moros 保留容错：配置未知键剥离并进 `skipped`，供应商/模型逐条跳过（明确空 models 保留供应商，否则清空模型后设置页无法继续编辑，这是既有测试契约）。**不对齐 Codex 的整文件失败**。
  - Grok Build 的多层 TOML 合并、每层坏配置跳过；Moros 的合并与 loader 属下一功能，schema 只接收合并后的值，不提前引入分层概念；字段默认/校验思路一致。
  - pi agent 与 Claude Code 的 JSON schema 都提供类型/默认值/range，Claude 的严格 JSON 报 Settings Error；Moros 配置是 TOML + providers.json，且用户手工编辑容错优先，保留现有 unknown-key 剥离诊断与 provider 逐条跳过；不引入它们的 scoped settings 合并机制（Moros 是 project > global，由 loader 负责）。
  - ZCode 的 provider 配置/运行配置分离与 Moros `providers.json`/`config.toml` 分离同思路，但其规则文件结构与字段不同，无法直接对齐；保留 Moros 字段名与默认值。
  - deepseek harness 无官方资料可对比，不做臆测。

**产出**

- `core/src/config/schema.rs`：
  - 类型：`ModelInputType`、`ModelCapability`、`ReasoningEffort`、`ModelReasoningEffort`、`ProviderApi`、`ApprovalPolicy`、`ClientIdentity`、`ProxyMode`、`MemoryMode`、`UiTheme`、`UiLanguage`、`UiNotify`、`WorkStepDetail`、`ModelCost`、`ModelConfig`、`ProviderConfig`、`ProvidersFile`、`ParsedProvidersFile`、`LimitsConfig`、`MemoryConfig`、`LspConfig`、`RetryConfig`、`CompactionConfig`、`UiConfig`、`AppConfig`、`ParsedConfig`。
  - 校验入口：`parse_model`、`parse_provider`、`parse_providers_file`、`parse_config`、`parse_config_with_mcp_servers`。
  - 配置默认值：`AppConfig::default()` 及各分组 `Default` 与 TS 完全一致；未知顶层键与 6 个分组未知键按原对象顺序写入 `skipped`，并把 MCP skip 追加在后。
- `core/src/config/mod.rs`：注册 `pub mod schema;` 并 re-export 上述公开类型/函数。
- 依赖：`serde_json` 开启 `preserve_order`（新增 lock 条目 `indexmap`/`equivalent`/`hashbrown`/`foldhash` 共 4 个）。
- `core/tests/config_schema.rs`：23 个测试（默认值、compact/reviewModel、snake_case 归一联动、旧 compaction.model 剥离、旧 ui 9 个微调键按源顺序剥离、未知顶层/分组键与 trusts/httpProxy、httpProxy 协议与 URL、数值范围边界与超界、错误枚举/类型/显式 null、MCP 表接入与双参数语义、model 输入/能力/推理档/旧 reasoningEffort/cost/默认 input/未知字段剥离/非法值、provider 空 models 保留/默认值/URL/timeout/models 形状/未知字段剥离、注册表缺失或非数组 models、全无效模型供应商、部分有效模型、重名模型、单坏供应商不影响好供应商、顶层损坏报错、结果序列化形状）。
- 全量校验通过：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`（共 112 个测试）。

**踩到的坑 / 说明**

- zod `.optional()` 拒绝显式 `null`，serde `Option` 默认把 `null` 当 `None`；所有可选字段统一加 `#[serde(default, deserialize_with = "deserialize_some", skip_serializing_if = "Option::is_none")]`，缺字段走默认、显式 `null` 报类型错误（测试覆盖 `provider: null`、`trusts: null`、`httpProxy: null`、model `capabilities: null`）。
- `parseConfig(value, mcpServers)` 在 JS 里传 `undefined` 会触发默认参数回退读取 `value.mcpServers`；Rust `parse_config_with_mcp_servers(value, None)` 也回退读取 `value.mcpServers`，要显式覆盖传 `Some(&json!({}))` / `Some(&Value::Null)`。**下一步 `config/loader` 必须沿用 TS loader 做法：先从合并后的配置值里删掉归一化后的 `mcpServers`，再把 `globalMcpServers` 传入；否则项目级 MCP 检查逻辑会混在一起。**
- `parse_providers_file` 解析供应商骨架时只拷贝 `api`/`baseUrl`/`apiKey`/`headers`/`timeoutMs` 五个字段到临时 map，不复制整段 `models`；`ModelConfig`/`ProviderConfig` 的派生 `Deserialize` 只做类型反序列化，范围校验只在 `parse_model` / `parse_provider` 里执行，后续代码写入/读取供应商必须走这两个入口（或先补统一校验）。
- `serde_json` 开启 `preserve_order` 后 `Value::Object` 是 `IndexMap`，`skipped` 顺序已对齐 TS 的源对象键序（旧 ui 测试 9 个路径精确顺序通过）；之前 `config/keys`、`mcp/config` 记录的键序差异已由此消除。但 `ProvidersFile.providers` 仍是 `BTreeMap`，供应商键遍历按字典序，TS 对象是插入序；该差异留到桌面端/设置页确实依赖顺序时再决定是否换 `IndexMap`。
- 范围校验按 TS 区分整数与浮点：`streamIdleTimeoutSec`、`compaction.compactAt`、`keepRecent`、`summaryTimeoutSec` 是允许小数的 `f64`（序列化 0 会输出 `0.0`，JS 端仍读成数字 0）；其余数量字段是 `u64`，serde 会自然拒绝负数与小数。
- 错误文案：顶层固定错误（`providers.json must contain an object field \`providers\``、`No valid models`、`All models invalid`、`Duplicate model id: ...`、`httpProxy must use HTTP or HTTPS`、`Unknown config key (stripped)`）与 TS 逐字对齐；zod 通用校验错误（provider/model 字段类型/缺失、配置字段类型/枚举）改为 serde/手写可读英文，保留字段名但不再带 zod 的 `Invalid input: ...` 模板与完整 issue JSON。

**下一步**：阶段 1 · `config/loader`（先调研并记录五问，再动手）。

---

## 2026-12-19 · 阶段 1：`config/loader`（`packages/core/src/config/loader.ts` → `core/src/config/loader.rs`）

**调研来源**

- 原实现 `packages/core/src/config/loader.ts`（110 行）、调用点 `core.ts`/`settings.ts`、验收用例 `mcp/config.test.ts` 的「只采纳用户级 MCP 配置」与 `provider-models.test.ts` 的 Core 重新加载。
- Grok Build `xai-grok-config/src/loader.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-config/src/loader.rs）：按 managed / requirements / user 多层 TOML 深合并；`load_toml_file` 对缺失文件返回空表，单层解析失败告警跳过，不拖死其它层。
- Codex `codex-rs/core/src/config/mod.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/config/mod.rs）：`load_config_layers_state` 收集 codex home / 项目目录 / CLI 覆盖层，合并成 `config_layer_stack.effective_config()` 后再反序列化为 `ConfigToml`；缺省配置从 `ConfigToml::default()` 生成，路径相对项目/配置目录解析。
- Pi 官方 docs `https://docs.pi.dev/latest/configuration`：用户级在 `<agent-dir>`（默认 `~/.pi/agent`），项目级 `.pi` 在工作目录；项目配置在授予 project trust 后加载，同名文件如 SYSTEM.md 由项目覆盖用户；settings/MCP 等按文件拆开。
- Claude Code 官方 docs `https://code.claude.com/docs/en/settings`：managed / 命令行 / project-local / shared-project / user 五级优先级，严格 JSON 语法错误在启动时作为 Settings Error 报出；`~/.claude.json` 保存 MCP 与项目状态。
- ZCode 开源仓库 `apps/zcode-cli/docs/usage/03-config.md`（https://github.com/zai-org/ZCode）：个人模型配置与运行配置分文件，运行配置按内置默认/用户/项目/环境变量/入口参数叠加；项目 Hook 需工作区信任；同名 MCP server 用户配置优先。
- deepseek harness：仍未检索到官方开源 coding agent harness 仓库或官方配置加载文档，本次无法逐条对比，不编造规则。

**五问结论**

- 是否做复杂了？没有。原功能就是三件小事：① 读取 `~/.moros/providers.json`（缺失→空注册表，读取/JSON 语法错误→`Cannot load configuration file {path}`）；② 读取 `~/.moros/config.toml` 与可选 `<project>/.moros/project.toml`（缺失→`{}`，读取错误→`Cannot read configuration file {path}`，TOML 解析/非表→`Invalid TOML configuration in {path}`）；③ 两份 TOML 归一化键名后把 `mcpServers` 表单独摘出（只允许用户级），其余按 project > global 深合并，再调 `parseConfig(merged, globalMcpServers)` 与 `parseProvidersFile`，返回 `{ config, providers, skipped }`（顺序 providerSkips → configSkips → projectMcpSkip）。不引入文件监听、缓存、多层 managed/requirements、环境变量覆盖或 trust 拦截（信任判定属于后续 `trust` 模块）。
- 有没有更好的实现方案？直接复用已完成的 `normalize_config_keys`、`parse_providers_file`、`parse_config_with_mcp_servers`、`support::fs_error::is_missing_path`；新增 `ConfigLoaderOptions { home_dir: PathBuf, project_root: Option<PathBuf> }`、`LoadedConfig` 和带源错误链的 `ConfigLoaderError`（`CannotLoadProviders` / `CannotReadConfig` / `InvalidToml` / `ConfigKeyConflict` / `Schema(String)`），`Display` 文案与 TS 的路径前缀错误一致。TOML 解析引入 `toml` crate（启用 `preserve_order`），解析成 `toml::Value` 后手工转 `serde_json::Value`（表保序、数组/标量移动转换、datetime 转字符串；非有限浮点归为 `InvalidToml`）；深合并直接原地合并 `serde_json::Map`，标量/数组用 override 替换、对象递归、已有的 key 原位更新保持键序，与 TS `deepMerge` 语义一致。
- 最小代码？只新增 `core/src/config/loader.rs` 与 `core/tests/config_loader.rs`，不新增中间层；只增加一个 `toml` workspace 依赖（`preserve_order` 特性，后续 `config/writer` 的 TOML 读写也会复用）；`load_config` 是单一 async 入口。
- 性能最好？只读 3 个小文件，顺序 `tokio::fs::read_to_string` 不阻塞运行时，保持 providers→global→project 的读取顺序与错误优先级；TOML 解析后直接 move 转 `serde_json::Value`，不二次 stringify/parse；归一化、浅表摘除 MCP、深合并都在 owned map 上完成，无整棵配置深拷贝；`providers.json` 只在最后 parse 一次，`parse_config` 只调一次。评估过 `join!` 并行读三个文件，但都是 KB 级配置且并发会带来错误优先级/额外调度不确定性，收益可忽略，保持顺序最小实现。
- 主流 agent harness 是否一致？**大方向一致（用户级 + 项目级配置分层，项目覆盖用户，缺失按空配置，配置损坏可诊断），但 Moros 只做两层合并和独立 providers 文件，判断不向其它 harness 的多层/信任门控对齐**：
  - Codex 是多层 `ConfigLayerStack`（home / 项目 / CLI 覆盖），Pi 项目 `.pi` 配置在 project trust 之后才加载，Claude Code 有 managed/CLI/project-local/shared/user 五级，Grok Build 有 managed/requirements/user 多层且坏层跳过，ZCode 还叠加环境变量和入口参数；Moros 现有 loader 只做 `project > global > defaults` 两层，且 `project.toml` 读取本身不检查信任（信任模块后续负责资源/信任判定，当前契约不改），保持在 loader 内简单两层合并；不加入 managed/requirements/CLI 层。
  - 错误策略：Claude Code 严格语法错误作为 Settings Error 报出、Grok Build 坏层告警跳过，Moros 保持既有约定——`providers.json` 与两份 TOML 读取/语法损坏直接抛带路径前缀的错误，而内容级未知键/坏供应商条目仍按 ADR-15 逐条进 `skipped`，不对齐 Grok 的“坏层跳过”。
  - MCP 安全边界：Moros 明确只允许用户级 `mcp_servers`，项目里写了也忽略并上报（含准确 reason），这一条比主流“项目配置按名覆盖/合并”更严格，属于既有安全契约，保留并对齐现有测试；不按 Pi/ZCode 的项目级覆盖行为改。
  - deepseek harness 仍无官方公开实现/文档，无法对比，不臆测。

**产出**

- `core/src/config/loader.rs`：`ConfigLoaderOptions { home_dir, project_root }`、`LoadedConfig { config, providers, skipped }`、`ConfigLoaderError`（`CannotLoadProviders` / `CannotReadConfig` / `InvalidToml` / `ConfigKeyConflict` / `Schema(String)`，前三种 Display 文案保持 TS 路径前缀并保留 `source()`）、`load_config(&options)` async 入口；`core/src/config/mod.rs` 导出 `load_config`、`LoadedConfig`、`ConfigLoaderOptions`、`ConfigLoaderError`。
- `Cargo.toml` 新增 `toml = { version = "0.8", features = ["preserve_order"] }`（实际锁 `toml 0.8.23`，带 `toml_edit 0.22.27` / `toml_datetime 0.6.11` / `winnow 0.7.15` 等 6 个新 lock 条目；cargo 提示有 `1.2.3+spec-1.1.0`，本次先用 API 稳定的 0.8 并启用保序，后续 writer 复用同一版本）；`core/Cargo.toml` 引入 `toml.workspace = true`。
- `core/tests/config_loader.rs`：14 个测试，覆盖缺失文件默认、缺失项目文件、providers+全局配置归一化/浮点布尔数组、项目覆盖全局深合并与 trusts 合并、项目 MCP 忽略及 reason、skipped 顺序（providers → config → project mcp）、providers JSON 损坏/目录不可读/顶层形状错误、全局与项目 TOML 语法错误、配置路径不可读、键冲突（含前后原始键名）、schema 错误透传。
- 校验：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 112 → **126**（新增 14）。

**踩到的坑**

- `toml` 既要加 workspace 依赖，也要在 `core/Cargo.toml` 引用；第一次漏了后者报 `unresolved module or unlinked crate toml`。`toml` 的 `preserve_order` 与 `serde_json` 的 `preserve_order` 都开启后，TOML 对象键序、`normalize_config_keys` 冲突先后、深合并后 key 位置都与 TS 一致。
- 测试里用 `Path::join(".moros/providers.json")` 拼路径在 Windows 会产生 `.moros/providers.json` 混用分隔符，与 loader 的嵌套 `join(".moros").join("providers.json")` 生成的 `\` 路径字符串不相等；已统一改成嵌套 `join`，loader 本身行为无问题。
- TOML 转换细节：`toml::Value::Float` 的 NaN/Inf 用 `serde_json::Number::from_f64` 拒绝，归为 `InvalidToml`（带源错误）；`Datetime` 暂转字符串；`toml::Value::Integer` 原样进 `serde_json::Number`。已知极端差异：TS 的 zod 把 TOML 浮点 `1.0` 当整数接受，而 serde `u64` 会拒绝 `1.0`；配置文件正常写整数即可，暂不做特殊兼容。
- 读取使用 `tokio::fs::read_to_string`，非法 UTF-8 会作为读取错误抛出（带 `Cannot load/read configuration file` 前缀）；Node 的 `readFile(..., "utf8")` 会替换非法字节，这属于极端损坏文件场景，不另做兼容。

**下一步**：阶段 1 · `config/writer`（先调研 `packages/core/src/config/writer.ts` 并记录五问，再动手）。

---

## 2026-12-19 · 阶段 1：`config/writer`（`packages/core/src/config/writer.ts` → `core/src/config/writer.rs`）

**调研来源**

- 原实现 `packages/core/src/config/writer.ts`（580 行，4 个公开写入口：`updateGlobalConfig` / `updateGlobalTrusts` / `updateGlobalSettings` / `updateGlobalMcpServers`）、调用点 `core.ts`（模型/供应商/推理强度/MCP/信任写回）、`settings.ts`（设置页整体补丁、供应商重命名同步 provider、清理失效默认选择）、验收用例 `config-writer.test.ts`（4 个 MCP 保注释写回用例）；用 Node + 项目内 `smol-toml` 实测了 `stringifyToml` 对字符串转义、数字、数组、内联表的输出格式（如 `args = [ "-y", "mcp-server-files" ]`、`env = { TOKEN = "a=b" }`、控制字符与 DEL 用 `\u00xx`）。
- Codex `codex-rs/core/src/config/edit.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/config/edit.rs）与 `codex-rs/core/src/config/mod.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/config/mod.rs）：`ConfigEditsBuilder` 批量 `ConfigEdit`，基于 `toml_edit::DocumentMut` 解析并保留注释/格式，`apply_blocking` 无改动不写文件、有改动走 `write_atomically`；`set_project_trust_level` 写 `[projects."<path>"]` 并显式转成普通表；MCP 用 `set_mcp_server` / `remove_mcp_server` 局部编辑。
- Grok Build `xai-grok-config/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-config/src/lib.rs）：公开模块只有配置加载/分层/合并/校验与 managed/campaign 覆盖，未发现公开的用户配置写回 API（推测写回逻辑不在该 crate 或未开源）；尝试 `writer.rs` 路径不存在，不编造。
- Pi 官方 docs `https://docs.pi.dev/latest/settings` 与 `https://docs.pi.dev/latest/configuration`：设置通过 `/settings` 或手工编辑 `settings.json`，用户级/项目级分层合并；文档未规定写回时保留注释/原子写细节。
- Claude Code 官方 docs `https://code.claude.com/docs/en/settings`：settings JSON 要求严格语法（注释非法），`/config` 与文件编辑修改；未见公开写回算法细节。
- ZCode 开源仓库 `apps/zcode-cli/docs/usage/03-config.md`（https://github.com/zai-org/ZCode）：运行配置是 JSON（明确不支持注释），个人 provider 配置单独 JSON；无 TOML 注释保留写回问题。
- deepseek harness：仍未检索到官方开源 coding agent harness 仓库或官方配置写回文档，本次无法对比，不编造。

**五问结论**

- 是否做复杂了？功能本身不复杂但细节多：4 个入口都做「按行局部补写 + 保留注释排版 + 临时文件原子替换」；难点是保序/保留非目标行、别名键（snake_case/camelCase）识别、原位替换/末尾插入、冲突与删除语义、TOML 值格式化。逐条照 TS 行为迁移，不额外加文件锁、缓存、managed 层或配置对象模型。特别确认两个实际行为：① `updateGlobalConfig` 会扫描顶层作用域并在同一逻辑键出现两次时抛 `Conflicting config keys in {path}: {key} appears more than once`（`key` 为 `provider`/`model`/`reasoningEffort`）；② `updateGlobalSettings` 里 `applyTopLevelValue`/`applySectionValue` 的“重复即冲突”分支在首次命中后就 `return true`，实际不可达——真实行为是只改/删第一条命中行、后续重复行保持不动，本次按真实行为实现并在测试中固定，不擅自新增报错。`updateGlobalTrusts`/`updateGlobalMcpServers` 即使无实际行变化（例如 remove 不存在的名字）仍会原子重写并规整结尾换行，`updateGlobalSettings` 则只在 `changed` 时写，均保持一致。
- 有没有更好的实现方案？考虑过引入 `toml_edit` 做 AST 级编辑（与 Codex 同思路），但不选：TS 行补写器不要求整份 TOML 可解析、支持同一文件内 snake/camel 别名并输出固定风格（数组 `[ "a", "b" ]`、内联表 `{ K = V }` 且不加引号键），AST 重写会改变排版/异常容忍度，无法保持现有字节级契约。选择无新依赖的按行移植：手写 ASCII 键/表头/字符串扫描器（不引入 `regex`），复用 `support::atomic_file::atomic_write_file`（自带 `sync_all` 与 Windows rename 重试，比 TS 直接 rename 更稳）、`support::fs_error::is_missing_path`、`mcp::McpServerDraft`/`McpServerType`，JSON 引号化复用 `serde_json::to_string`；自写与 `smol-toml` 对齐的基础格式化器（字符串转义含 `\b`/`\t`/`\n`/`\f`/`\r` 与控制字符/DEL 的 `\u00xx`；数组非空 `[ ... ]`、空 `[]`；内联表 `{ k = v }`、空 `{}`；整数/浮点/bool 直接输出）。错误类型 `ConfigWriterError`：`CannotReadConfig { path, source }`（Display 精确 `Cannot read configuration file {path}`）、`Conflict(String)`、`Write(io::Error)`，带 `source()`。
- 最小代码？只新增 `core/src/config/writer.rs` 与 `core/tests/config_writer.rs`，`config/mod.rs` 导出公开类型与 4 个函数；不新增 workspace 依赖（TOML 解析用于 loader，writer 纯行编辑不需要）。类型映射：`GlobalConfigPatch { provider, model, reasoning_effort }`；`TrustsPatch { set: Vec<(String, bool)>, remove: Vec<String> }`（Vec 保留调用方顺序，对齐 JS 对象/数组顺序）；`McpServersPatch { set: Vec<(String, McpServerDraft)>, remove: Vec<String> }`；`SettingsPatch` 顶层 8 个标量 + 6 个嵌套表结构体，字段用 `Option<SettingEdit<T>>`（`None` 跳过、`SettingEdit::Set(v)` 写入、`SettingEdit::Delete` 删除）替代 TS 的 `undefined/null/value` 三态，类型上限制每个字段只能是 string/number/bool；`SettingEdit<T>` 简单枚举。共享辅助只保留 `read_config_lines`、`write_config_lines`、`is_any_header`、`is_table_header_for`、`parse_assignment_key`、`locate_section`、`split_lines`、格式化函数，不抽象额外 trait 层（仅私有的 `FormatSettingValue` 用于 section 值格式化）。
- 性能最好？每次写只读一次文件、在 `Vec<String>` 上原地替换/删除/插入、只写一次临时文件并原子 rename；不解析/序列化整份 TOML，不做整文件 stringify；扫描 O(行数 × 补丁键数)（`updateGlobalConfig` 最多 3 个键；settings 每个字段独立定位，配置通常几百行以内）；格式化仅在真正写入时进行；无多余 clone（仅编辑行生成新字符串，其余行保留）。原子写 `sync_all` 换可靠性，文件 KB 级，成本可忽略。
- 主流 agent harness 是否一致？**方向一致（局部编辑、保留用户注释与排版、缺失文件当空、原子替换），实现路线按 Moros 既有契约保持行补写**：
  - Codex 最接近：`ConfigEditsBuilder` 用 `toml_edit::DocumentMut` 保留注释/格式、批量编辑、无改动不写、原子写；Moros 同样保留注释与无关键、原子写，但因 TS 行补写契约（非完整 TOML 容忍、别名键、固定插入位置/格式）不换成 AST 重写，也不引入 symlink 解析。
  - Grok Build 未查到公开写回实现，仅确认配置加载/分层；Pi、Claude Code、ZCode 写回面向 JSON（Claude 严格 JSON、ZCode 明确 JSON 不支持注释、Pi 文档未规定保留注释），与 Moros 的 TOML 保注释需求不同，不对齐。
  - Moros 专项契约保留：`[trusts]` 键以 JSON 双引号转义、已有条目的原引号拼写不改只换值；`[mcp_servers.<name>]` 只改草稿里给出的字段，未知字段/注释原样保留，headers/env 写内联表；项目级配置不可写（写入口只接受 `homeDir`，固定 `~/.moros/config.toml`）；`updateGlobalSettings` 的删除语义、首条命中更新行为与 TS 一致。
  - deepseek harness 无公开资料，无法对比，不臆测。

**产出**

- `core/src/config/writer.rs`（约 780 行）：
  - 公开类型：`GlobalConfigPatch`、`TrustsPatch`（`set: Vec<(String, bool)>` / `remove: Vec<String>`）、`McpServersPatch`（`set: Vec<(String, McpServerDraft)>` / `remove: Vec<String>`）、`SettingEdit<T> { Delete, Set(T) }`、`SettingsPatch` 及 6 个嵌套表补丁结构体（`LimitsSettingsPatch`、`RetrySettingsPatch`、`MemorySettingsPatch`、`LspSettingsPatch`、`CompactionSettingsPatch`、`UiSettingsPatch`）、`ConfigWriterError`。
  - 4 个 async 入口：`update_global_config(&patch, home_dir)`、`update_global_trusts(&patch, home_dir)`、`update_global_settings(&patch, home_dir)`、`update_global_mcp_servers(&patch, home_dir)`；固定写 `home_dir/.moros/config.toml`，缺失文件按空行列表处理，读写错误和显示文案对齐 TS；写文件复用 `support::atomic_file::atomic_write_file`（同目录临时文件 + `sync_all` + rename 重试）。
  - 共享行编辑辅助：`split_lines` 对齐 `/\r?\n/`、`write_config_lines` 对齐“去尾部换行再补一个 `\n`”、`is_any_header`/`is_table_header_for`、`parse_assignment_key`/`match_assignment`、`next_multiline_state`、`locate_section`、`parse_trust_entry` 等；无 `regex` 依赖。
  - 格式化：`format_toml_string` 对齐 smol-toml 基本字符串转义（`\b \t \n \f \r \" \\` 及控制字符/DEL 的 `\u00xx`，Unicode 原样）；`format_string_array` 输出 `[ "a", "b" ]` / `[]`；`format_inline_table` 输出 `{ TOKEN = "a=b" }` / `{}`；信任键报价使用 `serde_json::to_string` 对齐 `JSON.stringify`；u64/bool/String/f64 标量格式化。
- `core/src/config/mod.rs` 导出上述 4 个函数与公开类型。
- `core/tests/config_writer.rs`：27 个测试，覆盖：
  - `update_global_config`：顶层原位替换/缺失插到首个表头前、别名改 canonical、缺失文件创建、多行字符串内假赋值忽略、表作用域不误改、空补丁不读不写、重复键冲突报错路径与 `reasoningEffort` 文案、表内重复不冲突、读错误。
  - `update_global_trusts`：新建 `[trusts]` 与空行分隔、缺失文件创建、更新已有条目保留注释/其他表、删除条目、保留已有引号拼写与 JSON 转义、remove-only 缺失文件写 `\n` 的既有行为、空补丁不建文件。
  - `update_global_settings`：同时改/删顶层标量与嵌套表（用 Node + `smol-toml` 实测输出逐字节对齐，包括尾部空行导致的插入位置/空行）、新建 4 个 section 的声明顺序与空行、重复键只改首条且不冲突、只删不存在键不写文件保留尾部空行、带注释 section 头与转义字符串格式化、空补丁仍先读文件（目录不可读报错）且不写缺失文件。
  - `update_global_mcp_servers`：TS 原 4 个用例对应场景（新建保留注释、原位更新保留未覆盖字段与注释、删除整段保留后续表、空补丁不写）、缺失字段追加到 section 末尾、空 `args = []`/`headers = {}`/`disabled = false` 格式化、空补丁不读不写。
- 校验：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 126 → **153**（新增 27），未新增任何依赖。

**踩到的坑 / 已知差异**

- Node oracle 实测发现写回结果受“文件末尾换行产生的空行元素”影响：例如 last section 末尾本来就有 `""` 行，新增字段会插在该空行之后，看起来多一行空行；`settings` 插入 `notify`/`window_messages`/`stream_idle_timeout_sec` 都出现这个现象。这是 TS 现有行为，Rust 按同一行数组逻辑复现，并在测试里逐字节锁定。
- `applyTopLevelValue` / `applySectionValue` 在 TS 里的“重复即 `Conflicting config keys`”分支实际不可达（首次命中就 `return true`）；Rust 按真实行为只改/删第一条命中行。`updateGlobalConfig` 的重复冲突检测是真实可达的，照常报错并保持文件不变。
- `updateGlobalTrusts` 的 `remove` 与 `set` 命中同一 key 时：循环先因 `remove` 跳过旧行，但 `remaining` 未消费，随后仍会追加 `set` 的值（等于 set 生效且旧位置行被删）；Rust 按相同顺序实现。
- `updateGlobalTrusts` / `updateGlobalMcpServers` 非空补丁即使实际没有改动也会原子重写并规整尾部换行；`remove` 不存在且文件缺失会创建内容为 `\n` 的 `config.toml`；`updateGlobalSettings` 只在 `changed` 时写；均按 TS 实际行为保留，不擅自“修正”。
- 类型差异：`GlobalConfigPatch` 字段顺序固定为 `provider → model → reasoning_effort`（与接口声明及实际调用顺序一致），TS 依赖对象插入顺序；`SettingsPatch` 的字段/section 处理顺序对齐 `SCALAR_KEYS` / `SECTION_KEYS` 固定顺序，而非任意对象键序；`mcp` 的 `headers` / `env` 复用现有 `BTreeMap`（按键字典序输出），TS record 是插入序；TOML 语义一致，若后续桌面端依赖显示顺序再评估。
- `f64` 使用 Rust `Display` 输出，常规配置值（`0.5`、`90.5`、`1.0`→`1`）与 smol-toml 一致；极端科学计数法值（如 `1e-7`）Rust 输出小数形式，TOML 数值语义相同。
- 读取仍用 `tokio::fs::read_to_string`，非法 UTF-8 归为读取错误（Node `readFile("utf8")` 会替换非法字节）；与 loader 的记录一致。

**下一步**：阶段 1 · `config/settings`（先调研 `packages/core/src/config/settings.ts` 与设置并发/模型选择相关测试，记录五问后再动手）。

---

## 2026-12-19 · 阶段 1：`config/settings`（`packages/core/src/config/settings.ts` → `core/src/config/settings.rs`）

**调研来源**

- 原实现 `packages/core/src/config/settings.ts`（296 行）：`SettingsPatchSchema`、`ProviderDraftSchema`、`readSettings`、`writeSettings`、`revealProviderSecret`、`upsertProvider`、`renameProvider`、`deleteProvider`、`clearInvalidDefaultSelection`、`readProvidersJson`、`writeProvidersJson`、`describeSecret`、`maskHeaders`、`stripUndefined`。
- 调用点与验收用例：`core.ts` 的 `#settingsWrites` 串行队列（`updateSettings`/`upsertProvider`/`deleteProvider`/`renameProvider` 共用）、`packages/core/tests/config-models.test.ts`（`writeSettings`/`readSettings` ui 配置）、`provider-models.test.ts`（空模型列表保存/保留/清理失效默认选择）、`settings-concurrency.test.ts`（Core 层串行写）、`packages/desktop/tests/core-host.test.ts`（幽灵默认模型拒绝、删除供应商清理默认模型、重命名同步 provider）。
- 用 Node 直接跑原 TS 做了多组 oracle 实测：
  - `SettingsPatchSchema.parse`：顶层 `.strict()` 拒绝未知键；嵌套 `limits/ui/...` 非 strict，未知键静默剥离；`shellPath`/`httpProxy` 允许 `null`，其余可选字段显式 `null` 报错；`provider`/`model` 只要求 `min(1)`（`" "` 通过，`""` 拒绝）；`httpProxy` 只接受 http/https；整数校验接受 JS 数值整数（JSON `2.0` 与 `2` 等价，`2.5`/负数拒绝）。
  - `ProviderDraftSchema`：`ProviderSchema.partial().extend({ apiKey: optional, models: optional }).strict()`；顶层未知键拒绝，模型里的未知键被 `ModelSchema` 剥离，模型 `input` 缺省补 `["text"]`；**`timeoutMs` 缺省会被 `.partial()` 保留的 default 补成 `120000`，所以每次 `upsertProvider` 不传 `timeoutMs` 都会把已有供应商的 `timeoutMs` 重置为 120000**（实测 `timeoutMs: 5000` + `{ models: [] }` 或 `{}` 都变成 120000）；`apiKey` 被 `.extend` 改为无默认的 optional，传 `"***"` 或省略时保留原密钥。
  - `upsertProvider`：新供应商写出的默认 `apiKey` 为 `""`、`timeoutMs` 为 `120000`；保留已有条目的未知字段和其余字段顺序；`models` 总是先 `delete` 再赋回，因此固定落在对象末尾；`headers` 整体替换；`candidate = { providers: { ...raw.providers, [name]: merged } }` 会丢弃 `providers.json` 顶层多余字段；校验失败时若 `parseProvidersFile` 没保留目标供应商，抛出 `Invalid provider {name}: {reason}` 且不写文件；写后调用 `clearInvalidDefaultSelection`，失效的默认 provider/model 用 `updateGlobalSettings({ provider: null, model: null })` 删除。
  - `renameProvider`：`to.trim()` 为空报 `Provider name must not be empty`；旧名不存在报 `Unknown provider: {from}`；原名不等于裁剪后新名且新名已存在报 `Provider {next_name} already exists`；`from === next_name` 也会删掉再加到对象末尾（实测 key 顺序变化）；写入后若当前默认 `provider === from` 则 `updateGlobalConfig({ provider: to })`；再清理失效默认选择。`deleteProvider`：不存在报 `Unknown provider: {name}`；删除后直接写 `{ providers }`，不先做整表校验，再清理失效默认选择。
  - `revealProviderSecret`：原始读取 `providers.json`，缺失/无 apiKey 返回 `""`，原样返回 `${ENV}` / `!cmd` / 明文 / `***`；缺失供应商报 `Unknown provider: {name}`。`readProvidersJson`：文件缺失返回空表；合法 JSON 但顶层或 `providers` 非对象也返回空表；JSON 语法错误或非 ENOENT 读取错误抛 `Cannot read provider registry {path}`（带 cause）。`writeProvidersJson` 用 `JSON.stringify(value, null, 2) + "\n"` 原子替换。
  - `readSettings`：经 `loadConfig({ homeDir })`（不读项目配置）；`ProviderView` 去掉 `apiKey`/`headers` 后用 `describeSecret` 脱敏 apiKey（空 / `${ENV}` / `!command` / 其余 `***`），headers 按 `/api.?key|authorization|cookie|secret|token|password/i` 脱敏；`SettingsSnapshot` 含 `config/providers/skipped/configPath/providersPath`。
  - `writeSettings`：先 `SettingsPatchSchema.parse`，再 `updateGlobalSettings`，最后重新 `readSettings`，所以 `null` 删除也走同一个写入入口；`clearInvalidDefaultSelection` 直接调 `updateGlobalSettings`，用 `null` 删除 `provider/model` 两行。
- Codex `codex-rs/config/src/config_toml.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/config/src/config_toml.rs）与 `codex-rs/core/src/config/edit.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/config/edit.rs）：`model_provider` + `model_providers: HashMap<String, ModelProviderInfo>` 定义在 `config.toml`（内置 ID 不可覆盖、校验非空 name、支持 auth command/环境凭据）；`ConfigEditsBuilder::set_model` 只写 `model` 与 `model_reasoning_effort`，用 `toml_edit` 保留注释并原子写。
- Grok Build `xai-grok-config/src/loader.rs` / `effective_config.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-config/src/loader.rs、`effective_config.rs`）：配置按层加载合并（含托管/requirements 签名层、parsed error 不泄露含密钥的源片段），未查到公开的 provider 注册表 CRUD/settings 快照脱敏 API。
- Pi 官方 docs `https://docs.pi.dev/latest/settings`、`https://docs.pi.dev/latest/models`：`settings.json` 存用户设置；`/login` 写 `auth.json` 凭据（也可环境变量）；`models.json` 存自定义 provider/model，`apiKey` 与 header 值支持 `$NAME`/`${NAME}`、字面量或 `!command`，运行时解析；`/model` 打开时重载文件。
- Claude Code 官方 docs `https://code.claude.com/docs/en/settings`：`~/.claude/settings.json`、项目 `.claude/settings.json`、`.claude/settings.local.json`、managed 多层优先级；设置用严格 JSON；未规定 provider 注册表 CRUD/脱敏快照实现。
- ZCode 开源仓库 `apps/zcode-cli/docs/usage/03-config.md`（https://github.com/zai-org/ZCode）：个人 provider 配置与运行配置分文件（`~/.zcode/v2/provider_config.json` / `config.json`），JSON 不支持注释，明文 apiKey 提示限制权限，凭据存储不作为普通模型配置公开。
- DeepSeek Harness：已确认官方开源仓库 `https://github.com/deepseek-ai/deepseek-harness`（master 分支，MIT）与官方文档 `https://deepseek-harness.github.io/deepseek-harness/en/guide/quickstart`（此前“未查到”作废）；Web UI 有 Settings → Models，可配置/保存 API key 并即时生效，配置走 `$DSH_HOME/settings.yaml` + 本地凭据引用（`apiKeyEnv`），官方文档说明凭据不写进配置、Web UI 保存后只返回脱敏后的凭据描述（第三方接入文档也描述为 credential store + redacted descriptor）。本次未逐文件核对源码，只作行为层对比。

**五问结论**

- 是否做复杂了？不复杂，但有两处容易误解的既有行为必须照搬：① `ProviderDraftSchema` 的 `timeoutMs` 默认值 120000 会在每次 upsert 时覆盖旧值（即便草稿没传 timeoutMs）；② `upsertProvider` 先写 `providers.json`，再 `clearInvalidDefaultSelection` 可能追写 `config.toml`，不是事务性双写，保留原顺序和步骤，不加锁/事务/缓存层。`readProvidersJson` 对“合法 JSON 但形状不对”返回空表、对“语法损坏”抛带路径 cause 的错误也按原样保留。本次只迁 `config/settings.ts` 的 6 个公开函数与 2 个 schema；`Core` 层的 `#settingsWrites` 串行队列属于后续 `core.ts`/services 迁移，不在本功能里重复造锁（`settings.ts` 本身也没有锁）。
- 有没有更好的实现方案？考虑过把读写都换成 typed `ProviderConfig` 后整文件序列化，但会丢未知字段、丢顶层未识别内容/字段顺序，且无法复现“先写原始候选再校验目标”的 TS 行为；最终采用与 TS 等价的“原始 JSON `Map`（开启 `preserve_order`）读写 + 局部合并 + 复用现有 `parse_providers_file` 校验 + 复用 `atomic_write_file`”。`config.toml` 写入直接复用刚完成的 `update_global_settings`/`update_global_config`，不重复实现行编辑。`SettingsPatchSchema`/`ProviderDraftSchema` 用 `serde_json::Value` 手写校验函数（对齐现有 `schema.rs` 的 `parse_*` 风格），不引入 `regex`，`maskHeaders` 用字符串扫描等价实现 `api.?key|authorization|cookie|secret|token|password`（大小写不敏感）。
- 最小代码？只新增 `core/src/config/settings.rs` 和 `core/tests/config_settings.rs`，在 `config/mod.rs` 导出；不新增任何依赖。公开 API：
  - 类型：`SecretSource`（lowercase 枚举）、`SecretView`、`ProviderView`、`SettingsSnapshot`、`ProviderDraft`（camelCase、`deny_unknown_fields` 风格由解析函数校验）、`SettingsError`；`SettingsPatch` 直接复用 `writer::SettingsPatch`（`Option<SettingEdit<T>>`）。
  - 函数：`read_settings(home_dir) -> Result<SettingsSnapshot, SettingsError>`、`write_settings(home_dir, &SettingsPatch) -> Result<SettingsSnapshot, SettingsError>`、`reveal_provider_secret(home_dir, name) -> Result<String, SettingsError>`、`upsert_provider(home_dir, name, &ProviderDraft) -> Result<SettingsSnapshot, SettingsError>`、`rename_provider(home_dir, from, to) -> Result<SettingsSnapshot, SettingsError>`、`delete_provider(home_dir, name) -> Result<SettingsSnapshot, SettingsError>`；外加边界解析 `parse_settings_patch(&Value) -> Result<SettingsPatch, String>`、`parse_provider_draft(&Value) -> Result<ProviderDraft, String>`（处理 strict/嵌套剥离/默认值/`null` 语义）。内部辅助：`read_providers_json`、`write_providers_json`、`describe_secret`、`mask_headers`、`clear_invalid_default_selection`、`validate_settings_patch` 等；错误枚举 `SettingsError::{Message, Validation, CannotReadProviderRegistry, Loader, Writer, WriteProviders}` 文案对齐 TS（`Cannot read provider registry {path}`、`Provider name must not be empty`、`Unknown provider: {name}`、`Provider {name} already exists`、`Invalid provider {name}: {reason}`）。
- 性能最好？设置读写是低频操作：`readSettings` 只读一份 `providers.json` + 一份 `config.toml`（经 `load_config`），`upsertProvider` 为一次 JSON 读取 + 一次校验（逐条已有 provider 校验按 TS 语义需跑整表）+ 一次原子写 + 一次 loadConfig + 可能的 `config.toml` 局部行写；`writeProvidersJson` 直接 `to_string_pretty` + 原子写；没有正则编译、没有重复 TOML 全量序列化、没有多余整文件解析。`providers.json` 用 `serde_json::Map` + 现有 `preserve_order` 特性保持插入顺序与 TS 对象 spread/delete/assign 的键序一致（读快照仍走既有 `ProvidersFile` 的 `BTreeMap` 字典序，这是 loader 已记录的已知差异，本次不改 schema 数据结构）。
- 主流 agent harness 是否一致？**大方向一致（设置/供应商集中在用户级配置 + 敏感凭据与普通设置分离/脱敏展示 + 写配置走原子替换）**：
  - Codex 最接近 Rust 实现：`config.toml` 中 `model_provider` + `model_providers`，`ConfigEditsBuilder::set_model` 只写选定键、`toml_edit` 保注释 + 原子写；不提供 `providers.json` 式的独立注册表文件，凭据走 auth store/keyring/环境（不是把密钥与设置快照一起返回），Moros 保留自己的 `providers.json` + 脱敏快照契约。
  - Pi 与 Moros 最像：自定义 provider/models 放 `models.json`，密钥支持环境变量/`!command`/字面量，`/login` 存 `auth.json`；Moros 的 `describeSecret`（`${ENV}`/`!command`/literal 脱敏）与其思路一致，但我们额外保留 `upsertProvider` 合并、`timeoutMs` 默认语义与失效默认模型清理，不照搬 Pi 的 `/login` 凭据文件。
  - DeepSeek Harness：Web UI Settings → Models 配置 provider/API key，配置落 `settings.yaml`、凭据走引用/本地凭据存储并只返回脱敏描述；与 Moros“设置页读写全局配置 + providers 脱敏视图”的产品模型一致，但格式/字段/引用语法不同，不做格式对齐。
  - Grok Build、Claude Code、ZCode：均确认配置分层/用户级配置与凭据分离；Grok Build 未查到公开 settings CRUD；Claude Code 是严格 JSON 多层 settings；ZCode 是 provider_config.json 明文 key + 凭据存储；均无 Moros 的 `providers.json` 写回语义，参考思路即可，不对齐格式。
  - Moros 专项契约保留：`providers.json` 路径固定 `homeDir/.moros/providers.json`、2 空格 JSON + 结尾换行；`upsertProvider` 的 `apiKey: "***"` 保留原密钥、草稿字段覆盖/缺省规则、`timeoutMs` 默认重置、目标 provider 校验失败不落盘、写后 `clearInvalidDefaultSelection`、`renameProvider` 同步当前激活 provider 引用；`writeSettings` 的 strict 顶层 schema（未知顶层拒绝、嵌套未知剥离、仅 `shellPath/httpProxy` 可 `null`）。

**产出**

- `core/src/config/settings.rs`（约 950 行）：
  - 公开枚举/类型：`SecretSource`（`Empty / Env / Command / Literal`，lowercase 序列化，`PartialEq/Eq`）、`SecretView { display, source }`、`ProviderView`（camelCase：`name, api, baseUrl, timeoutMs, models, apiKey, headers`，`headers` 为 `Option<BTreeMap<String, String>>` 且为空/None 时省略）、`SettingsSnapshot`（camelCase：`config, providers, skipped, configPath, providersPath`）、`ProviderDraft`（camelCase：`api, baseUrl, apiKey, headers, timeoutMs, models` 全为 `Option`，实现 `Default`，只 derive `Serialize`，反序列化统一走 `parse_provider_draft(&Value)`）、`SettingsError`（`Message / Validation / CannotReadProviderRegistry { path, source: Box<dyn Error + Send + Sync> } / Loader(ConfigLoaderError) / Writer(ConfigWriterError) / WriteProviders(io::Error)`，实现 `std::error::Error::source`、`Display` 与 `From<ConfigLoaderError>`/`From<ConfigWriterError>`）。`SettingsPatch` 直接复用 `writer::SettingsPatch`。
  - 常量与校验：`MAX_SAFE_INTEGER = 9_007_199_254_740_991`、`DEFAULT_TIMEOUT_MS = 120_000`；枚举集合 `REASONING_EFFORTS`、`APPROVAL_POLICIES`、`CLIENT_IDENTITIES`、`PROXY_MODES`、`MEMORY_MODES`、`UI_THEMES`、`UI_LANGUAGES`、`UI_NOTIFY_MODES`、`WORK_STEP_DETAILS`；`SETTINGS_PATCH_KEYS`（14 个顶层键）、`PROVIDER_DRAFT_KEYS`（6 个草稿键）。
  - `parse_settings_patch`：顶层必须为对象且键必须在白名单（未知键报 `Unrecognized key: "x"`）；嵌套 section 未知键静默剥离；`shellPath`/`httpProxy` 支持 `null`（`SettingEdit::Delete`），其余可选字段显式 `null` 报错；`provider`/`model` 只要求 `min(1)`（`" "` 通过、`""` 拒绝）；`httpProxy`/`baseUrl` 用 `url::Url` 且只允许 http/https；整数支持 JSON 整数或整数值浮点（`2.0` 等价 `2`）、拒绝 `2.5`/负数/超 `MAX_SAFE_INTEGER`；范围与 TS schema 对齐（`limits.maxParallelToolCalls` 1..32；`memory.windowMessages` 1..500、`maxInjectChars` 512..25000；`lsp.requestTimeoutMs` 200..30000、`maxResults` 1..500；`compaction.compactAt/keepRecent` 0..1、`summaryTimeoutSec >= 0`；`ui.fontSize` 12..20；`streamIdleTimeoutSec >= 0`）。
  - `parse_provider_draft`：顶层 strict；`api` 合法枚举、`baseUrl` 校验、`apiKey` 必须字符串、`headers` 必须 `string -> string` 对象、`timeoutMs` 缺省补 `Some(120_000)` 且必须正 safe int、`models` 逐项调用现有 `parse_model`（补 `input` 默认 `["text"]`、剥离模型未知字段）；解析后调用 `validate_provider_draft`。
  - `read_settings`：`load_config(ConfigLoaderOptions { home_dir, project_root: None })` 只读用户级配置；provider 视图通过 `describe_secret` 脱敏 apiKey（空 `Empty`；严格 `${[A-Za-z_][A-Za-z0-9_]*}` 为 `Env` 且 display 原样；以 `!` 开头为 `Command`；其余 `Literal` display `***`），`mask_headers` 保留非敏感 header，敏感判定等价 `/api.?key|authorization|cookie|secret|token|password/i`（大小写不敏感；`.` 不匹配 `\n/\r/U+2028/U+2029`，实测 `api\nkey` 保持原文）。
  - `write_settings`：先 `validate_settings_patch`（仅 `shellPath/httpProxy` 允许 `Delete`，其余 `Delete` 报错；范围/URL/枚举/safe int 再校验）→ 复用 `update_global_settings` → 重新 `read_settings`。
  - `upsert_provider`：名字 `trim` 为空报 `Provider name must not be empty` → 校验草稿 → 原始 JSON `Map` 局部合并（`api/baseUrl/headers/timeoutMs` 按草稿写入，`timeout_ms` None 按 120000；`apiKey` 为 Some 且不等于 `"***"` 才覆盖，合并后仍无则补 `""`；`models` 先移除再插入使其固定到对象末尾，草稿省略时保留原值/缺失或 null 变 `[]`）→ `providers.insert`（已有键保持原位，新键追加；`serde_json` 开启 `preserve_order`）→ 用现有 `parse_providers_file` 构造候选整表校验目标供应商，失败报 `Invalid provider {name}: {reason}` 不写文件 → 原子写 2 空格 JSON + 结尾换行 → `clear_invalid_default_selection` → `read_settings`。
  - `rename_provider`：`to.trim()` 空报错；读取原始注册表；旧名需存在且 JS truthy；`from != next_name && 已存在 next_name` 报 `Provider {next_name} already exists`；先删旧键再插入裁剪后的新名（`from == next_name` 也会移到末尾，与原 TS delete+assign 一致）；候选整表校验目标供应商；原子写；若 `from != next_name` 且 `load_config` 默认 provider 等值则用 `update_global_config` 更新 `provider` 引用；清理失效默认选择；返回快照。
  - `delete_provider`：不存在或值非 JS truthy 报 `Unknown provider: {name}`；按序删除后直接原子写（不做整表校验）；清理失效默认选择；返回快照。
  - `clear_invalid_default_selection`：经 `load_config` 检查 `provider`/`model` 是否仍成对有效（provider 已注册且其 models 包含该 model id）；无效时构造 `writer::SettingsPatch { provider: Some(Delete), model: Some(Delete), .. }` 调 `update_global_settings`，保留注释/其他 UI 设置。
  - `read_providers_json`：固定读 `home_dir/.moros/providers.json`；NotFound 返回空 `Map`；其他 IO 错误/JSON 语法错误/非 UTF-8 归为 `CannotReadProviderRegistry { path, source }`；合法 JSON 但顶层或 `providers` 非对象返回空表。`write_providers_json`：`{ providers }` 经 `to_string_pretty` + `"\n"` 后复用 `atomic_write_file`，错误映射 `WriteProviders`。
- `core/src/config/mod.rs`：新增 `pub mod settings;`，并导出 `ProviderDraft, ProviderView, SecretSource, SecretView, SettingsError, SettingsSnapshot, delete_provider, parse_provider_draft, parse_settings_patch, read_settings, rename_provider, reveal_provider_secret, upsert_provider, write_settings`；`SettingsPatch` 继续从 `writer` 导出，不重复定义。
- `core/tests/config_settings.rs`（15 个集成测试），覆盖：
  - 快照默认值/字段 camelCase/路径拼接（缺失文件不报错）；
  - `parse_settings_patch` 顶层 strict、嵌套未知键剥离、可空字段、URL/枚举/整数/范围边界、typed patch 直传校验（拒绝删除 `provider`、拒绝非法 UI 值且不落盘）；
  - `parse_provider_draft` 默认 `timeoutMs=120000`、模型未知字段剥离与 `input` 默认、顶层 strict、各类非法输入；
  - `read_settings` 对空/`${ENV}`/`!command`/明文/`***` 的 `SecretSource` 脱敏，及 11 种 header 名称的脱敏/保留，坏 provider 进入 `skipped`；序列化快照不含明文 key；
  - 新建 provider 的持久化文本逐字节匹配 TS 格式（2 空格缩进、字段顺序 `api/baseUrl/headers/timeoutMs/apiKey/models`、`timeoutMs=120000`、结尾换行），ProviderView 字段顺序；
  - 局部更新：省略 `timeoutMs` 被默认 120000 覆盖、`apiKey: "***"` 与省略保留旧密钥、typed `ProviderDraft::default()` 的 `timeout_ms: None` 也回落 120000、明文更新后脱敏但 `reveal_provider_secret` 返回原值；
  - 空模型数组清空、省略 `models` 保留清空后的空表；
  - 保留已有 provider 未知字段/headers 原始键序、丢弃 `providers.json` 顶层多余字段、新 provider 追加到末尾且补 `apiKey: ""`；
  - `rename_provider` 校验文案、更新 `config.toml` 中激活 `provider` 并保留 `model`、裁剪后同名仍删后重插到末尾（原始 JSON 键序 `["renamed","other"]`）；
  - `delete_provider` 与 `upsert_provider` 清理失效默认 provider/model、空表写 `{"providers": {}}` 的 2 空格格式、默认引用有效时不误删；
  - 空白名字/非法草稿/缺少 `api` 校验失败不创建 `providers.json`；
  - 缺失/损坏注册表错误路径与 cause（`reveal`/`upsert` 报 `Cannot read provider registry ...` 带 `source`，`read_settings` 走 loader 报 `Cannot load configuration file ...`），合法但形状不对的 JSON 在 mutation 中按空表处理并可重建。
- 校验：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 153 → **168**（新增 15），`Cargo.toml`/`Cargo.lock` 未改，未新增依赖。

**踩到的坑 / 已知差异**

- 原 TS 的对象键顺序行为容易记反：`renameProvider(from, to)` 对 `from.trim()` 后同名（如 `other -> " other "`）也会 `delete providers[from]` 再 `providers[nextName] = provider`，因此原始 `providers.json` 中该键会移到对象末尾；测试最初写错预期，后用 Node oracle 与实测修正为 `["renamed", "other"]`。而 `read_settings` 返回的 `providers` 来自既有 `ProvidersFile.providers`（`BTreeMap`），列表仍按名称字典序排列，两者不要混淆。
- `ProviderDraftSchema.partial()` 仍保留 `timeoutMs` 的 default 120000，导致省略 `timeoutMs` 的 `parse_provider_draft` 输出 `Some(120000)`，所以每次 upsert 都会把旧 timeout 重置为 120000；`timeout_ms: None` 的 typed `ProviderDraft` 也按 `120000` 合并，与 TS 行为一致。`apiKey` 只有 `Some(v)` 且 `v != "***"` 才覆盖，缺失时新 provider 补 `""`、已有 provider 保留原值。
- `SettingsError::Validation(String)` 用于 `write_settings` 入口对 typed patch 的二次校验；从 JSON 边界进入先走 `parse_settings_patch`（错误为 `String`，由调用方包装），两者都不会触碰磁盘。`parse_settings_patch` 的枚举/范围错误文案为人类可读文本，未逐字复刻 zod issue JSON 结构。
- `mask_headers` 原实现没有引入 `regex` 依赖，用 ASCII 小写 + 子串扫描实现 `/api.?key|authorization|cookie|secret|token|password/i` 等价语义；`api.?key` 的 `.` 不匹配换行，因此 `api\nkey` 按 TS 实测保留原文，同时 `APIKEY`/`apiXkey`/`api_key`/`api-key` 都会脱敏。
- 已知结构顺序差异（延续 loader/schema 既有记录）：快照 `providers` 及 `ProviderView.headers` 为 `BTreeMap` 字典序，TS 为插入顺序；`upsert_provider` 原始 JSON 读写用 `serde_json::Map` + `preserve_order`，在草稿未覆盖 `headers` 时保留原始 header 键序，但若通过 `parse_provider_draft` 传入 headers，会先进入解析后的 `BTreeMap` 而按字典序写回。桌面端若后续依赖展示顺序再评估是否统一。
- `read_providers_json` 对非字符串 `apiKey` 的 `reveal_provider_secret` 用 JSON 文本近似；已有 provider 值不是对象时按空对象合并（TS 对字符串等极端值的 spread 行为未逐字复刻）；这类异常输入不属于正常配置契约，已有测试锁定正常路径与损坏 JSON 路径。
- 测试中断言枚举值时未依赖 `Display`（schema 枚举未实现 `Display`），统一用 serde 序列化值或枚举变体比较；clippy 本轮修掉一处 `map_err(|e| ...)` 冗余闭包。

**下一步**：阶段 1 剩余的 `config/model_discovery`（原 `packages/core/src/config/model-discovery.ts`，先调研并核对 `resolve-providers.ts` 与相关测试，按固定五问写入日志后再实现）。

---

## 2026-12-19 · 阶段 1：`config/model_discovery`（`packages/core/src/config/model-discovery.ts` → `core/src/config/model_discovery.rs`）

**调研来源**

- 原实现 `packages/core/src/config/model-discovery.ts`（255 行）：`discoverProviderModels`、`DiscoveredModel`、`DiscoverProviderModelsInput`、`DiscoverModelsRequest`、`DiscoverProviderModelsOptions`、`modelsEndpoint`、`extractDiscoveredModels`、`normalizeModel`、`positiveInt`、`extractInputs`、`extractEfforts`、`errorDetail`、`truncate`；依赖 `llm/google-endpoint.ts` 的 `googleBaseUrl` / `googleModelId` 与 `config/secrets.ts` 的 `resolveSecret`。
- 调用点与验收用例：`core.ts` 的 `discoverModels`（先 `revealProviderSecret` 取已保存供应商密钥，再调 `discoverProviderModels`）、`packages/desktop/src/main/ipc.ts`（`DiscoverModelsSchema` 只校验 api/baseUrl/apiKey/providerName，不传 timeoutMs）、`packages/core/tests/model-discovery.test.ts`（9 个用例）。
- 用 Node 直接跑 TS（`node --experimental-strip-types`）做 oracle 实测的关键语义：
  - **顺序**：`discoverProviderModels` 先算 `endpoint = modelsEndpoint(api === "google-generative-ai" ? googleBaseUrl(baseUrl) : baseUrl)`，再检查 `apiKey.trim()` 为空报 `请先填写 API Key`；所以非法 Base URL 优先于缺密钥报错。`apiKey` 先 `trim()` 再交给 `resolveSecret`（`${ENV}` 解析后的 env 值不 trim；`!command` 仍按原实现取首行 trim）。
  - **URL**：`googleBaseUrl` 先 trim、去掉所有尾部 `/`；若以 `/v1beta/models` 结尾则去掉 `/models`，若以 `/models` 结尾则改 `.../v1beta`，若以 `/v1beta` 结尾原样，否则追加 `/v1beta`。`modelsEndpoint` 解析 URL（失败 `请填写有效的 Base URL`），只允许 http/https（否则 `Base URL 必须是 HTTP 或 HTTPS 地址`），清空 search/hash，`pathname` 去掉尾部所有 `/` 后拼 `/models`。实测 `https://api.example.com/v1/` → `https://api.example.com/v1/models`，`https://generativelanguage.googleapis.com` → `.../v1beta/models`，`.../v1beta/models/` → `.../v1beta/models`。
  - **认证头**：`accept: application/json`；`anthropic-messages` 用 `x-api-key` + `anthropic-version: 2023-06-01`；`google-generative-ai` 用 `x-goog-api-key`；其余（`chat-completions` / `responses`）用 `authorization: Bearer {apiKey}`。
  - **超时/取消**：默认 `15_000ms` 覆盖从发请求到读完响应体的全过程；超时且外部 signal 未中止时报 `获取模型超时，请检查网络或 Base URL`；外部 signal 中止不替换原错误；取消发生在 `!command` 解析阶段时由 `resolveSecret` 统一成 `Secret command failed`。
  - **响应形状**：`payload` 是数组取数组；否则对象取 `data` 数组；再否则取 `models` 数组；否则空（因此 `models` 是对象而不是数组时返回空并报 `供应商未返回可用模型`）。逐项归一化后按最终 `id` 去重并保留首次出现的顺序；全部无效/空列表报 `供应商未返回可用模型`。
  - **模型归一化**：候选是字符串时只 trim（空跳过，**不做 Google 前缀规范化**）；候选是对象时 `idValue = id ?? model ?? name`（仅在 `null`/缺省时回退；非字符串跳过，trim 后空跳过），Google 模式下应用 `googleModelId`（trim 后若不以 `models/` 开头则补 `models/`，等价于保留已有单前缀）。`nameValue = displayName ?? display_name ?? (candidate.name === rawId ? undefined : candidate.name)`，仅字符串 trim 后非空才输出 `name`。`contextWindow = positiveInt(inputTokenLimit ?? context_window ?? context_length)`；`maxTokens = positiveInt(outputTokenLimit ?? max_output_tokens)`（忽略 `max_input_tokens`）。`positiveInt` 只接受 JS 整数且 `> 0`（`0`、负数、小数、字符串、null 都不输出，`1e6`/`1000000.0` 等价整数通过）。`modalities.input`（必须是对象且 `input` 为数组）按小写值匹配 `text`/`image`/`video`/`pdf` 本身或以 `type/` 开头，去重后按 `text, image, video, pdf` 固定顺序输出；无匹配则省略。`reasoning` 仅在严格 `=== true` 时输出 `true`，否则省略。`reasoningEfforts` 合并 `reasoning_levels` 数组与 `supported_reasoning_levels` 中对象的 `effort`，只接受 `minimal/low/medium/high/xhigh/max`（忽略 `off` 与其他值），去重后按该固定顺序输出；空则省略。
  - **错误**：`!response.ok`（非 2xx）读取响应文本 `trim()`；空串时报 `获取模型失败（HTTP {status}）`；非空优先取 JSON 对象的 `error` 字符串、`error.message` 字符串、顶层 `message` 字符串，否则原文；按 JS `string.length`（UTF-16 单元）截断：长度 ≤300 原样，否则前 299 单元 + `…`。文案 `获取模型失败（HTTP 401）：Invalid API key`。2xx 但 JSON 解析失败报 `模型列表响应不是有效 JSON`。
- 主流 agent harness 调研（Grok Build、pi agent、codex、claude code、zcode、deepseek harness）：
  - **Codex**：`codex-rs/models-manager/src/manager.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/models-manager/src/manager.rs）与 `src/lib.rs`、`src/catalog.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/models-manager/src/catalog.rs）：`ModelsManager` 统一管理内置 `models.json`、磁盘缓存（`models_cache.json`、默认 300s TTL、ETag、credentials identity）与远程 `/models` 端点的 `ModelsEndpointClient::list_models`，支持 `RefreshStrategy::{InMemory, Online, Offline, OnlineIfUncached}`、失败保留快照或在 401/403 时清空并回退内置目录；`codex-rs/Cargo.toml`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/Cargo.toml）使用 `reqwest` + `rustls`。
  - **Grok Build**：官方仓库文档 `crates/codegen/xai-grok-pager/docs/user-guide/11-custom-models.md`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-pager/docs/user-guide/11-custom-models.md）：自定义模型入口 `{base_url}/models`（可用 `GROK_MODELS_LIST_URL` 覆盖），请求头 `Authorization: Bearer`；`crates/codegen/xai-grok-models/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-models/src/lib.rs）提供内置 `default_models.json` 默认模型清单；根 `Cargo.toml`（https://raw.githubusercontent.com/xai-org/grok-build/main/Cargo.toml）使用 `reqwest`（rustls-tls、stream、json 等）与 `tokio`。未查到类似 Moros 的 UI 四协议发现/能力映射 API。
  - **Pi**：官方文档 `https://docs.pi.dev/latest/models`：核心以内置 bundled catalog + 可选在线目录刷新（`pi update --models`）为主，自定义 provider/model 写在 `models.json`（`apiKey` 支持 `$NAME`/`${NAME}`、字面量或 `!command`，与 Moros `resolveSecret` 思路一致）；模型发现由扩展生态实现，如 `pi-models-provider`（https://www.npmjs.com/package/pi-models-provider）查询 `/v1/models`、同源 Bearer 认证、timeoutMs 默认 10000、缓存与失败回退，`pi-ollama-cloud-provider`（https://pi.dev/packages/pi-ollama-cloud-provider）先查 `/v1/models` 再逐个 `/api/show` 补元数据。
  - **Claude Code**：官方 Anthropic Models API 文档 `https://platform.claude.com/docs/en/api/models`：`GET /v1/models` 返回 `{ data: [ModelInfo] }`，字段含 `id`、`display_name`、`capabilities`、`max_input_tokens`、`max_tokens` 等；Claude Code 设置文档 `https://code.claude.com/docs/en/settings` 用 `availableModels` 白名单/`modelOverrides` 控制可选模型，而不是在客户端对任意网关做通用发现。Moros 的 Anthropic 发现路径对齐该 API 的 `x-api-key` + `anthropic-version: 2023-06-01` 与 `{data}`/`display_name` 形状。
  - **ZCode**：官方配置文档 `https://zcode.z.ai/en/docs/configuration`（及仓库 `https://github.com/zai-org/ZCode`）：内建/预设模型目录 + 表单手填模型 ID + “Test model”连通性测试，自定义 provider 配置写入 `~/.zcode/v2/provider_config.json`；未查到官方文档定义的通用 `/models` 自动发现接口，Moros 把发现作为可选手动按钮更符合其 UI 便利性定位。
  - **DeepSeek Harness**：官方文档 `https://deepseek-harness.github.io/deepseek-harness/guide/providers`（仓库 `https://github.com/deepseek-ai/deepseek-harness`）：自定义模型 API 的“获取可用模型”按协议请求：OpenAI 两种协议 `GET {baseURL}/models` + Bearer；Anthropic `GET /v1/models` + `x-api-key`；Gemini `GET {baseURL}/models` + `x-goog-api-key`；读取 `data` 数组或 `models` 对象，空列表或失败提示手动填写，选择结果只更新草稿、保存前不写配置；官方 DeepSeek provider 自动加载发布列表（首次最多 5s、约 10 分钟后台刷新、失败回退内置模型）。与 Moros 的发现协议/认证头最接近。

**五问结论**

- 是否做复杂了？不复杂，但必须保留原实现的边界语义：先校验 URL 再校验空 key；默认 15s 超时覆盖连接/响应头/响应体/JSON 解析全过程；Google 只对对象候选做 `models/` 前缀规范化，字符串候选不处理；`models` 字段只接受数组；`contextWindow`/`maxTokens` 只收正整数；模态与推理档位按固定顺序去重输出、缺失字段不伪造；非 2xx 错误按 `error`/`error.message`/`message`/原文提取并按 JS UTF-16 300 单元截断。不引入缓存、ETag、内置目录回退、重试、并发探测（这些是 Codex/Pi 扩展的目录刷新策略，Moros 是 UI 单次按钮发现，保持原契约即可）。
- 有没有更好的实现方案？复用已有 `config::secrets::resolve_secret` 与 `url::Url`；HTTP 用计划中选型的 `reqwest`（rustls，默认特性关闭，开启 `rustls-tls`），不自己写 HTTP/TLS，也不在公共 API 暴露可注入 fetch trait（测试直接用本机临时 `TcpListener` 跑真实 HTTP 1.1 路径，覆盖请求 URL/头/状态/超时/取消，比 mock fetch 更贴近真实使用）。`DiscoveredModel` 用强类型 `Option<ModelInputType>` / `Option<ModelReasoningEffort>` + `skip_serializing_if` 保持字段省略语义；解析内部用 `serde_json::Value` 按 JS 的 nullish 规则取值，不引入 regex；错误处理用单个 `DiscoverModelsError` 枚举并保留 `SecretError` source。共享一个 `OnceLock<reqwest::Client>`（`Client` clone 开销为 Arc 计数）复用连接池/TLS 会话，避免每次按钮点击重新初始化客户端。
- 最小代码？只新增 `core/src/config/model_discovery.rs` 与 `core/tests/model_discovery.rs`，在 `config/mod.rs` 导出公开类型/函数；只用新增一个 workspace 依赖 `reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }`（`core/Cargo.toml` 引用；模型发现必须发 HTTPS 请求，且阶段 2 LLM HTTP/SSE 与图片抓取计划也会复用），测试不新增 `wiremock` 等依赖。公开 API：`discover_provider_models(&DiscoverProviderModelsInput, &DiscoverProviderModelsOptions<'_>) -> Result<Vec<DiscoveredModel>, DiscoverModelsError>`；类型 `DiscoveredModel`、`DiscoverProviderModelsInput`、`DiscoverProviderModelsOptions<'a>`、`DiscoverModelsRequest`、`DiscoverModelsError`；`google_base_url`/`google_model_id`/`models_endpoint`/`extract_discovered_models` 等仅模块内私有，`DiscoverModelsRequest` 仅先落类型供后续 `core.ts` 门面复用，不在本功能重复实现 `core.ts::discoverModels` 的密钥回查流程。
- 性能最好？单次发现只发一次 GET：URL 解析与归一化是 O(路径长度)；响应体只读一次，JSON 解析一次，候选归一化单趟遍历 + `HashSet` 去重、保留顺序，模态/推理档位用固定小数组判定；错误响应才读取 body 做详情提取；超时用 `tokio::time::timeout` 包住整个请求生命周期，取消用 `CancellationToken` `select!` 立即丢弃请求；共享 `reqwest::Client` 连接池与 TLS 会话；不编译正则、不建额外线程/任务。低频 UI 操作下无需再做连接池调参或缓存。
- 主流 agent harness 是否一致？**方向一致但实现策略不同，保留 Moros 既有契约，不做破坏性对齐**：
  - 与 DeepSeek Harness 最一致：按协议选择 OpenAI Bearer / Anthropic `x-api-key` / Gemini `x-goog-api-key` 的列表端点，读取 `data`/`models`，失败/空列表不影响手动填写，发现结果不直接写配置；差异是 Moros 额外支持裸数组与字符串候选、能力字段映射（模态/推理档位/上下文/最大输出）和 `models` 仅数组的既有严格形状，不照搬 DeepSeek 的 `models` 对象或 5s/10 分钟缓存策略。
  - Codex 有内置 bundled catalog + `models_cache.json`（300s TTL、ETag、凭据 identity）和 `RefreshStrategy`，用于会话启动时模型选择与离线可用；Grok Build 也有 `default_models.json` 与 `{base_url}/models` + Bearer + `GROK_MODELS_LIST_URL` 覆盖；Pi 核心是 bundled catalog，扩展做 `/v1/models` 发现与缓存；Claude Code 用 `availableModels`/`modelOverrides` + Anthropic Models API 形状；ZCode 以内置预设目录 + 手填模型/连通性测试为主。Moros 的产品交互是设置页显式点击“获取模型”，因此保持无缓存单次 GET 更简单、无陈旧数据，也不引入 bundled catalog 回退；协议与认证头、`{data}`/`display_name` 解析已与主流对齐。
  - Moros 专项契约保留：超时默认 15s 与超时文案、URL 合法性/协议错误文案、Google base/model 规范化、`accept: application/json` 与三种认证头、能力字段归一化规则与固定顺序、去重保留首次顺序、非 2xx 错误提取/截断文案、`DiscoverModelsRequest` camelCase 形状。

**产出**

- 依赖变更：
  - workspace 新增 `reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }`（`core/Cargo.toml` 引用）；`Cargo.lock` 新增 73 个条目（`reqwest 0.12.28`、`hyper 1.13.1`、`rustls 0.23.49`、`ring 0.17.14`、`webpki-roots`、`quinn`、`tower-http` 等传递依赖，`tokio` 的 `net`/`rt` 等特性由 reqwest 依赖图统一打开，workspace 的 `tokio` 声明未改动）。
  - 没有引入 `wiremock` 等测试依赖；共享同一个 `OnceLock<reqwest::Client>`，`Client::builder().no_proxy().redirect(Policy::limited(20))` 对齐浏览器/Node fetch 默认的 20 跳重定向与不走环境代理。
- `core/src/config/model_discovery.rs`（约 500 行）：
  - 公开类型：`DiscoveredModel`（camelCase；`id, name?, contextWindow?, maxTokens?, input?, reasoning?, reasoningEfforts?` 字段顺序与原对象一致，`Option` 字段 `skip_serializing_if` 省略；强类型复用 `ModelInputType` / `ModelReasoningEffort`）、`DiscoverProviderModelsInput`（`api, base_url, api_key, timeout_ms`）、`DiscoverModelsRequest`（camelCase serde：`api, baseUrl, apiKey?, providerName?, timeoutMs?`）、`DiscoverProviderModelsOptions<'a>`（`env: Option<&HashMap<String,String>>`、`cancel: Option<&CancellationToken>`，实现 `Default`）。
  - `DiscoverModelsError`：`InvalidBaseUrl` / `UnsupportedBaseUrlScheme` / `MissingApiKey` / `Secret(SecretError)` / `ClientInit(String)` / `Request(reqwest::Error)` / `Timeout` / `Aborted` / `HttpStatus { status, detail }` / `InvalidJson` / `NoModels`；`Display` 逐条对齐原 TS 文案（含全角括号与冒号、`…` 省略号），`Secret`/`Request` 保留 `Error::source`，实现 `From<SecretError>`。
  - `discover_provider_models(input, options)`：先算 `endpoint`（Google 先过 `google_base_url`，其余直接 `models_endpoint`）再 `trim` 检查空 API Key，然后复调 `secrets::resolve_secret`（传入 `env` 与 `cancel`）；按协议设置 `accept: application/json` + Anthropic `x-api-key`/`anthropic-version: 2023-06-01`、Google `x-goog-api-key`、OpenAI `authorization: Bearer`；请求 + 响应体读取放在同一个 `tokio::time::timeout` 内（默认 15_000ms），有取消令牌时用 `tokio::select! { biased; cancel.cancelled() => Aborted, timeout(...) => ... }`，超时且外部未取消归 `Timeout`，外部取消归 `Aborted`；2xx 响应体按 UTF-8 lossy 解码后 `serde_json::from_str`（读 body 失败或 JSON 非法统一 `InvalidJson`）；非 2xx 读取 body 失败按空 body 处理并归 `HttpStatus { status, detail }`。
  - 私有 URL 辅助：`google_base_url`（trim、去尾部 `/`、`strip_suffix("/models")` 后保留/补 `/v1beta`，否则去重补 `/v1beta`；`strip_suffix` 写法同时避免 clippy `manual_strip`）、`google_model_id`（trim 后无 `models/` 前缀才补）、`models_endpoint`（`Url::parse` → 仅 http/https → 清 query/fragment → path 去尾部 `/` 拼 `/models`，保留默认端口去除/主机小写/percent-encoding，测试锁定 `%2F` 不被二次编码）。
  - 私有解析辅助：`extract_discovered_models` 按「裸数组 → 对象 `data` 数组 → 对象 `models` 数组 → 空」取候选，按最终 `id` 用 `HashSet` 去重保序；`normalize_model` 完整复刻 TS nullish 回退与 `displayName ?? display_name ?? (name === rawId ? undefined : name)` 规则，字符串候选不套 Google 前缀；`positive_int` 接受正整数 JSON 整数或整数值有限 f64（`1e6`/`1000000.0`）且 ≤ `u64::MAX`，`0`/负/小数/非数值返回 `None`（不回退链）；`extract_inputs` 把 `modalities.input` 小写后按 `text/image/video/pdf` 本身或 `type/` 前缀匹配，去重按固定顺序输出；`extract_efforts` 仅从 `reasoning_levels` 的直接字符串与 `supported_reasoning_levels` 中对象的 `effort` 收集，忽略 `off`/未知值，按 `minimal/low/medium/high/xhigh/max` 固定顺序去重；`reasoning` 仅严格 `true` 时输出 `true`。
  - 私有错误辅助：`error_detail` 对原文 trim 后优先解析 JSON 对象的 `error` 字符串、`error.message` 字符串、顶层 `message` 字符串，否则用原文（不额外 trim 嵌套 message，对齐实测 `"  top  "` 保留空格）；`truncate_detail` 按 JS UTF-16 单元长度 300 截断（≤300 原样，否则前 299 单元 + `…`）。
- `core/src/config/mod.rs`：新增 `pub mod model_discovery;`，导出 `DiscoverModelsError`、`DiscoverModelsRequest`、`DiscoverProviderModelsInput`、`DiscoverProviderModelsOptions`、`DiscoveredModel`、`discover_provider_models`。
- `core/tests/model_discovery.rs`（14 个集成测试，使用 `std::net::TcpListener` 临时本机 HTTP/1.1 服务端走真实 reqwest 请求路径，不新增测试依赖）：
  - Bearer/env 密钥/URL 规范化与去重：`${TEST_KEY}` 解析、`apiKey` 两端空白 trim、base `/v1///?foo=1#frag` → `/v1/models`、`authorization: Bearer env-secret`、`accept: application/json`、重复 id 去除、能力字段 JSON 形状；
  - TS oracle 逐项对照：字符串候选 trim、空/数字候选跳过、`reasoning: true`、`inputTokenLimit:0` 阻止回退、`context_window:0.5` 阻止回退、`1e6`/`1000000.0` 整数、模态大小写与 `image/jpeg`/`pdf`/`application/pdf` 匹配规则、`reasoning_levels` 与 `supported_reasoning_levels` 合并规则及固定顺序、`displayName`/`display_name`/`name === rawId`/带空白 name 的回退规则；
  - Google：5 种 Base URL 写法（含 `/`、`/v1beta/models/`、`/models`、带 query/hash 的 `/v1/`、percent-encoded `/a%2Fb/`）的路径结果与 `x-goog-api-key`/无 `authorization` 头；字符串候选不加前缀、对象候选只加一次 `models/` 前缀；
  - Anthropic：`x-api-key` + `anthropic-version: 2023-06-01`、`data`/`display_name` 解析；Responses 走 Bearer；
  - 校验与错误优先级：非法 URL 优先于空 key、ftp 协议、空 key、缺失 env 变量、空 `!command`；4 种响应形状（裸数组、`models` 数组、`models` 对象拒绝、`data:[]` 空数组优先于非空 `models`）；无效 JSON/空 body/`{}`；5 种非 2xx 详情（`error.message`、顶层 `message` 保留空格、空 body、纯文本 trim、`error` 字符串）；301 字符中文详情截断为 299 字 + `…`（300 个 UTF-16 单元）；
  - 超时（40ms 对延迟 400ms 服务端，报 `获取模型超时，请检查网络或 Base URL` 且快速返回）、取消（30ms 触发 `CancellationToken`，报 `Model discovery aborted`）、连接拒绝归 `Request` 且保留 `source`；
  - `DiscoverModelsRequest` 省略可选字段与 `DiscoveredModel` 序列化字段顺序/省略规则。
- 校验：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 168 → **182**（新增 14）；首次编译因 `reqwest` 引入 `ring`/`rustls` 等耗时约 24s，之后增量正常。

**踩到的坑 / 已知差异**

- 临时值借用：最初把 `&google_base_url(&input.base_url)` 直接放进 `models_endpoint(...)` 实参导致 E0716（临时值在语句末释放），改为先绑定 `base_url: String` 再借用；无行为变化。
- `google_base_url` 的查询/锚点边界：`http://127.0.0.1:port/v1/?x=1#f` 因为字符串不以 `/` 结尾，会先追加 `/v1beta` 落在 `#f` 后面，URL 解析后锚点被清掉，实际路径为 `/v1/models` 而非 `/v1/v1beta/models`；Node oracle 实测如此，测试最初预期写错后按实测修正。
- URL percent-encoding：`url::Url::set_path` 对已有 `%2F` 不会二次编码（测试锁定 `/a%2Fb/v1beta/models`）；如果后续换用字符串拼接实现需保持此行为。
- `error_detail` 的嵌套 `message` 不 trim（TS 只对原文 trim），实测 `{"message":"  top  "}` 展示为 `获取模型失败（HTTP 400）：  top  `，测试已锁定；外层空 body/空白 body 才输出无冒号版本。
- TS `supported_reasoning_levels` 里的裸字符串（如 `"medium"`）被忽略，只有对象条目的 `effort` 生效；`reasoning_levels` 才接受直接字符串。已按 oracle 实现并用测试固定。
- 数值范围差异：`DiscoveredModel.context_window`/`max_tokens` 用 `u64`，TS Number 可表示任意正整数（含大于 `u64::MAX` 或超过 2^53 的安全整数精度损失）；Rust 接受正整数与整数值 f64 且限制在 `u64::MAX` 内，实际 token 数远小于该范围。极端超大值会被省略。
- UTF-16 截断边界：普通中文/ASCII 与 TS 完全一致；若第 299 个 UTF-16 单元正好落在 emoji 代理对中间，JS `slice(0,299)` 会留下孤立高代理项，而 Rust `String` 不允许孤立代理项，会在该 emoji 前停止（结果少 1 个 UTF-16 单元）；属于故意记录的可接受差异。
- 传输选项差异：TS `DiscoverProviderModelsOptions` 提供可注入 `fetch`（代理场景扩展用）；Rust 版只保留 `env` 与 `cancel`，内部使用共享 `reqwest::Client`（显式 `.no_proxy()` 以匹配 Node fetch 默认不读环境代理的行为），测试通过真实本机 HTTP 服务而不是 mock fetch。后续若桌面端需要自定义 `httpProxy`，再为本模块增加代理选项或统一走阶段 2 的共享 HTTP 客户端，不在本功能提前抽象。
- 未在 lib 层重复实现 `core.ts::discoverModels`（含 `providerName` 回查已保存密钥的流程）；`DiscoverModelsRequest` 类型已先落地，等后续 `core.ts`/services 迁移时再串联 `reveal_provider_secret` 与 `discover_provider_models`。

**下一步**：阶段 1 剩余配置模块中，先核对 `packages/core/src/config/` 与计划清单里尚未迁移的文件（如 `resolve-providers.ts` 等），继续按固定五问调研下一个功能后再写代码。

---

## 2026-12-19 · 阶段 1：`config/resolve_providers`（`packages/core/src/config/resolve-providers.ts` → `core/src/config/resolve_providers.rs`）

**调研来源**

- 原实现 `packages/core/src/config/resolve-providers.ts`（91 行）：`resolveActiveProvider`、`isLocalEndpoint`、`fallbackApiKey` 与类型 `ResolvedProvider`、`ProviderResolutionOptions`；依赖 `config/secrets.ts` 的 `resolveSecret`、`config/schema.ts` 的 `AppConfig`/`ProviderConfig`/`ProvidersFile`。
- 调用点：`core.ts` 的 `resolveProvider`（诊断/外部调用）、辅助模型 `#resolveAuxProvider`（compact/review 等，传入覆盖 provider/model 后的 config）、主请求路径（带 `signal` 取消）；`core.ts` 也直接用 `fallbackApiKey` 与 `isLocalEndpoint` 做凭据可用性检查。没有独立 `resolve-providers.test.ts`，行为以源码 + Node oracle 为准。
- Node oracle 实测的关键语义：
  - **快速返回**：`!config.provider || !config.model` 返回 `undefined`，包括 `provider`/`model` 为空字符串（JS falsy）；provider 存在但 model 不存在报 `Unknown provider configured: {provider}`；provider 存在但 model 找不到报 `Unknown model configured: {provider}/{model}`。
  - **API Key 选择**：`env = options.env ?? process.env`；`fallbackApiKey`：Anthropic → `ANTHROPIC_API_KEY`，Google → `GEMINI_API_KEY ?? GOOGLE_API_KEY`（nullish 合并：`GEMINI_API_KEY: ""` 会返回空串并阻止回退 `GOOGLE_API_KEY`），其余协议 → `OPENAI_API_KEY`。`configuredKey = provider.apiKey || fallbackKey || ""`（provider.apiKey 为 `""` 才回退；`"  "` 是 truthy，保留并解析为原样 `"  "`，不 trim）；`configuredKey` 非空才调用 `resolveSecret(configuredKey, { ...options, env })`，解析后的 env 值不 trim；为空则 `apiKey = ""`。
  - **无密钥判定**：`!apiKey && !isLocalEndpoint(provider.baseUrl) && !hasCredentialHeader(provider.headers)` 才报 `Provider {name} has no API key configured`；短路顺序意味着空密钥时先算 `isLocalEndpoint`，若 baseUrl 非法（如 `"not a url"`）即使已有 credential header 也先抛 `Invalid URL`。本地端点（`localhost`、`*.localhost`、`127.0.0.1`、`::1`/`[::1]`）或无密钥但已有 credential header 时允许继续。
  - **本地端点判定**：`new URL(baseUrl).hostname.toLowerCase()` 后精确匹配 `localhost` / 后缀 `.localhost` / `127.0.0.1` / `::1` / `[::1]`；实测 `http://LOCALHOST:11434/v1`、`http://api.localhost/v1`、`http://127.0.0.1`、`http://[::1]`、`http://[0:0:0:0:0:0:0:1]` 为 true；`http://localhost.`、`http://foo.localhost.`、`http://127.0.0.2`、`file://localhost/tmp` 为 false；非法 URL 抛 `TypeError: Invalid URL`（message `Invalid URL`）。
  - **credential header 判定**：`Object.entries(headers ?? {}).some(([name, value]) => /authorization|api.?key|token/i.test(name) && value.length > 0)`。实测匹配：`Authorization`、`x-authorization`、`apiKey`、`X-Api-Key`、`api_key`、`api-key`、`apiXkey`、`api key`、`apikey`、`token`、`my-token`；不匹配：`apiXXkey`（`api.?key` 中 `.?` 最多一个字符）、`api\nkey`（`.` 不匹配换行）、`secret`、`password`、`cookie`（**不含** `mask_headers` 里的 secret/password/cookie）；值为 `""` 不算，值为 `" "` 算；原始值 `${H}` 非空会先通过无密钥检查，随后解析 header 时才报 `Secret environment variable H is not set`。
  - **header 解析**：按 `provider.headers` 逐项 `await resolveSecret(value, options)`，返回普通对象（无 headers 时为 `{}`）；值为 `${ENV}`、`!command` 或字面量，解析结果原样保留（不 trim）；任一项解析失败直接抛错。
  - **返回值**：`{ name, api, baseUrl, apiKey, headers, timeoutMs, modelId, maxTokens, contextWindow: model.contextWindow ?? 0, reasoning, input }`，字段顺序与 `ResolvedProvider` 接口一致；`provider.models.find(candidate => candidate.id === config.model)` 取第一个匹配模型。
- 主流 agent harness 调研：
  - **Codex**：`codex-rs/config/src/config_toml.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/config/src/config_toml.rs）中 `model_provider` + `model_providers: HashMap<String, ModelProviderInfo>`，内置 provider 不可覆盖；`ModelProviderInfo` 支持 `env_key`/凭据命令等认证来源（此前第十六条已核对，未涉及 Moros 的本地端点免密钥与 credential header 判定）。
  - **Grok Build**：`xai-grok-secrets/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-secrets/src/lib.rs）只导出脱敏工具（`redact_secrets`/`redact_url` 等），未查到与 Moros 相同的「按协议环境变量回退 + credential header 跳过 + 本地端点免密钥」通用解析 API；认证更集中在登录与 provider 配置层。
  - **Pi**：官方文档 `https://docs.pi.dev/latest/models` 明确认证优先级为 runtime `--api-key` → 存储的 `auth.json` → `models.json` 的 `apiKey` → provider 环境变量/ambient cloud credentials；`apiKey` 与 header 支持 `$NAME`/`${NAME}`、字面量、`!command`（与 Moros `resolveSecret` 方向一致），但本地 Ollama 需填 dummy key（文档示例 `"apiKey": "ollama"`），没有 Moros 这种本地端点空密钥豁免。
  - **Claude Code**：官方设置文档 `https://code.claude.com/docs/en/settings` 使用多层 settings（managed/CLI/project local/project/user）与环境变量覆盖（如 `ANTHROPIC_MODEL`），认证走 `ANTHROPIC_API_KEY` / 登录凭据 / `apiKeyHelper` 等；不是按四种协议分别回退环境变量，也没有 credential header 免密钥逻辑。
  - **ZCode**：官方配置文档 `https://zcode.z.ai/en/docs/configuration` 以预设 provider 模板 + 表单 API Key + 预置模型清单/Test model 为主，未查到按协议环境变量回退或本地端点免密钥规则。
  - **DeepSeek Harness**：官方文档 `https://deepseek-harness.github.io/deepseek-harness/guide/providers` 中凭据留空时使用已保存凭据或列出的 provider 环境变量，支持 `apiKeyEnv` / 凭据引用；方向与 Moros 的「provider 显式密钥优先、环境变量兜底」一致，但 DeepSeek 将凭据集中存储为引用并区分内置 provider 与自定义 provider，不像 Moros 由 `resolveActiveProvider` 统一处理本地免密钥与 credential header 短路。

**五问结论**

- 是否做复杂了？不复杂，一个激活供应商解析函数 + 两个纯辅助函数（`isLocalEndpoint`、`fallbackApiKey`）+ 一个 credential header 判定；但必须保留全部短路与 truthy 语义：provider/model 空字符串返回 `None`；provider 再 model 的报错顺序；`provider.apiKey` 仅空串回退；Google `GEMINI_API_KEY=""` 不回退 `GOOGLE_API_KEY`；空密钥时才检查本地端点且先于 credential header，URL 非法抛 `Invalid URL`；credential header 正则只含 `authorization|api.?key|token`，`api.?key` 的 `.?` 为 0 或 1 个非换行字符；空值不算、空白值算；原始占位符非空先过检查、解析失败后报密钥解析错误；header 解析结果不 trim、apiKey 文本不 trim。不引入缓存、并发解析、自动创建配置、代理或健康检查逻辑。
- 有没有更好的实现方案？复用现有 `config::secrets::resolve_secret`、`config::schema::{AppConfig, ProvidersFile, ProviderApi, ModelInputType}` 与 `url::Url`；不新增依赖。`ResolvedProvider` 用强类型字段 + `#[serde(rename_all = "camelCase")]` 保持原 JSON 形状；`headers` 复用 `BTreeMap<String,String>`（沿袭 schema 的 header 字典序已知差异）；`ProviderResolutionOptions<'a>` 只保留 `env: Option<&HashMap<String,String>>` 与 `cancel: Option<&CancellationToken>`（TS 的 `runCommand` 注入在 Rust 中走 `secrets` 模块真实命令执行，不再暴露闭包，避免把测试钩子扩散到生产 API）；`ProviderResolveError` 用枚举覆盖 `UnknownProvider`/`UnknownModel`/`InvalidBaseUrl`/`NoApiKey`/`Secret` 并实现 `Display`/`Error::source`。`fallback_api_key(api, &HashMap)` 为公开纯函数，内部用 `env_value` 统一处理「注入 env 表 / 进程环境」两种来源，None 时读 `std::env::var`。
- 最小代码？只新增 `core/src/config/resolve_providers.rs` 与 `core/tests/resolve_providers.rs`，在 `config/mod.rs` 导出公开类型/函数；0 新依赖、0 新配置键、不改 schema/loader/settings。公开 API：`resolve_active_provider(config, providers, options) -> Result<Option<ResolvedProvider>, ProviderResolveError>`、`is_local_endpoint(base_url) -> Result<bool, ProviderResolveError>`（非法 URL 返回 `InvalidBaseUrl`，对齐 TS 抛错）、`fallback_api_key(api, env) -> Option<String>`；类型 `ResolvedProvider`、`ProviderResolutionOptions<'a>`、`ProviderResolveError`。credential header 扫描手写（与 settings 的 header 脱敏类似的字符窗口匹配，不引入 `regex`）。
- 性能最好？一次解析只做 O(1) map 查找 provider/model（模型是线性 `find`，与原 `Array.find` 一致）、一次 env 查找、一次 API Key 解析、一次 header 遍历；`is_local_endpoint` 只在无 API Key 时按需解析 URL，不在成功路径做多余解析；credential header 用 `to_lowercase` + 字符窗口扫描，无正则编译；不建线程、不并发解析 header（保持 `!command` 的顺序副作用语义）；解析错误零额外分配（错误文案按需 `Display` 格式化）。
- 主流 agent harness 是否一致？**大方向一致（显式配置优先、环境变量兜底、密钥表达式解析），细节保持 Moros 既有契约，不做破坏性对齐**：
  - 与 Pi 一致支持环境变量/字面量/`!command` 密钥表达式；与 DeepSeek Harness 一致支持「显式保存密钥优先，留空回退 provider 环境变量」；与 Codex 一致以配置中的 provider/model 为入口并支持环境变量凭据；Claude Code 以单厂商环境变量/settings 优先级为主；ZCode 主要是 UI 表单密钥；Grok Build 公开 crate 侧重脱敏而非统一解析。
  - Moros 专项契约保留：协议到默认环境变量的映射（`ANTHROPIC_API_KEY`/`GEMINI_API_KEY` 优先 `GOOGLE_API_KEY`/其余 `OPENAI_API_KEY`）、Google 的空字符串阻挡回退、`provider.apiKey` 空白字符串合法、本地端点空密钥放行、credential header 正则范围、header 值解析不 trim、报错文案与检查顺序。Pi 对本地 Ollama 要求 dummy key、Claude Code/ZCode 无多协议 env 回退，这些都不照搬，避免破坏现有 Moros 配置与桌面端行为。

**产出**

- 新增 `core/src/config/resolve_providers.rs`：公开 `ResolvedProvider`、`ProviderResolutionOptions`、`ProviderResolveError`、`resolve_active_provider`、`is_local_endpoint`、`fallback_api_key`；内部 `has_credential_header` / `is_credential_header_name` / `contains_api_key` 精确复刻 `/authorization|api.?key|token/i`（含 `.?` 0/1 个非换行字符、`apiXXkey`/`api\nkey` 不匹配），`fallback_api_key_lookup` + `env_value` 统一支持注入 env 表或进程环境。
- 修改 `core/src/config/mod.rs`：新增 `pub mod resolve_providers;` 并导出上述类型与函数。
- 新增 `core/tests/resolve_providers.rs`：15 个测试覆盖 provider/model 缺失与空字符串返回 `None`、未知 provider/model 报错顺序与文案、默认值/camelCase 序列化、`${ENV}`/`!command`/字面量密钥与 header 解析、本地端点分类与空密钥放行、远端无密钥报错与 credential header 精确匹配、非法 baseUrl 在 credential header 前报错、有密钥时不检查 baseUrl、Google `GEMINI_API_KEY=""` 阻挡 `GOOGLE_API_KEY` 回退、空白 API Key 保留、header 错误传播与取消令牌中止。
- 校验结果：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 182 → 197（新增 15 个）。
- 已知差异（均记录并接受）：
  - `ProviderResolutionOptions` 不提供 `runCommand` 闭包注入，`!command` 统一走 `secrets::run_secret_command`（真实子进程）。
  - `headers` 输出类型为 `BTreeMap<String, String>`，JSON 中按字典序而非 TS 的插入序；与 schema 既有 header 字典序一致。
  - 非法 URL 在 `resolveActiveProvider` 的空密钥分支和公开 `is_local_endpoint` 中返回 `ProviderResolveError::InvalidBaseUrl`（Display `Invalid URL`），与 TS 抛 `TypeError: Invalid URL` 的触发条件一致；有 API Key 时不触发 URL 校验，与原短路逻辑一致。
  - `url` crate 对 `file://localhost/tmp` 的 `host_str()` 解析与 Node WHATWG 一致为本地文件空主机（实测返回 false），无需额外特判。
- 踩坑/注意点：`contains_api_key` 需同时匹配 `apikey`（零间隔）和 `api?key`（一个非换行字符间隔），且不能照搬 `secrets::is_secret_key`（其含 secret/password/cookie 且不排除换行）；`is_local_endpoint` 需剥离 IPv6 主机名的方括号；空密钥检查必须先解析 URL 再检查 credential header；`Provider.api_key` 为 `"  "` 时是 truthy，必须原样保留。

**下一步**：阶段 1 `config` 剩余 `config/index.ts` 对应导出核对，以及 `config/model-catalog/{fill,metadata,snapshot}.ts` 的迁移；按固定五问先调研下一项后再写代码。

---

## 2026-12-19 · 阶段 1：`config/model_catalog`（`packages/core/src/config/model-catalog/{fill,metadata,snapshot}.ts` → `core/src/config/model_catalog/`）

**调研来源**

- 原实现：
  - `packages/core/src/config/model-catalog/fill.ts`（59 行）：`ReasoningEffortLevel`、`ModelMetadata`、`ModelCatalog`、`MetadataFillable`、`applyModelMetadata`；只回填仍等于默认值的表单字段，返回新对象不修改入参；数组按逐元素相等比较，元数据数组拷贝一份。
  - `packages/core/src/config/model-catalog/metadata.ts`（250 行）：`parseCatalog`、`refreshModelCatalog`、`lookupModelMetadata`。
  - `packages/core/src/config/model-catalog/snapshot.ts`（28,950 行 / 731,780 字节）：models.dev 生成的 `bundledModelCatalog`；`packages/core/scripts/update-model-catalog.ts` 从 `https://models.dev/api.json` 经 `parseCatalog` 后序列化生成；`metadata.ts` 通过动态 import 懒加载快照。
  - `packages/core/tests/model-catalog.test.ts`（272 行）：覆盖 parseCatalog、applyModelMetadata、refreshModelCatalog、lookupModelMetadata 注入 catalog/前缀回退/缓存新鲜合并/过期后台刷新/损坏缓存。
  - 调用点：`core.ts::lookupModelMetadata` 以 `join(homeDir, "model-catalog.json")` 作为 `cachePath`；桌面端 `ProvidersTab.tsx` 用 `applyModelMetadata` 回填模型表单，`lookupMetadata` 失败返回 null 静默。
- 原 TS 行为细则（实现与测试需对齐）：
  - `parseCatalog`：顶层非 record（null/数组/原始值）返回 `{}`；遍历顶层 provider 的值（保持 JSON 对象顺序），provider 非 record 或无 record 类型 `models` 跳过；模型 ID 为空串或 raw 非 record 跳过；每条都归一化，即使所有字段都不合法也会存入 `{}`（例如 `limit` 非正数、只有未知模态时结果是 `{}`）；同 ID 多供应商时逐字段合并，**先出现且非 undefined 的字段优先**。
  - 归一化：`name` 必须是 string 且 `trim()` 后非空才取 trim 值；`limit.context` / `limit.output` 为 `positiveInt`（number、`Number.isInteger`、>0）才写入 `contextWindow` / `maxTokens`；`modalities.input` 数组中的字符串转小写 trim 后按前缀映射：`text*`→text、`image*`→image、`video*`→video、`pdf` 或 `*/pdf`→pdf，其余忽略；非空时按固定优先级 `["text","image","video","pdf"]` 输出（Set 去重）；`reasoning_options` 仅处理数组项中 `type === "effort"` 且 `values` 为数组的项，只接受 `minimal/low/medium/high/xhigh/max`（精确小写字符串、不 trim），按固定优先级合并多个 effort 项；若没有有效 effort，则 `raw.reasoning === true` 时保守返回 `["medium"]`，否则不设置；布尔 `reasoning: false` 不产生档位。
  - `refreshModelCatalog`：默认源 `https://models.dev/api.json`，默认超时 10_000ms（AbortController）；非 2xx 返回 false；响应 JSON 解析后 `parseCatalog` 为空返回 false；`cachePath` 存在时以 `{ fetchedAt: (now ?? Date.now)(), catalog }` 调 `atomicWriteFile` 写紧凑 JSON；任何异常都吞掉返回 false；无 `cachePath` 时仍可拉取并返回 true；`finally` 清理定时器。
  - `lookupModelMetadata`：`catalog` 注入时绕过内置快照与缓存；否则懒加载 `bundledModelCatalog`（避免 Core 启动就解析 731KB）；先按原始 ID 精确匹配，未命中且 ID 含 `/` 时取最后一段裸模型名再查；精确命中优先于裸名回退；`cachePath` 不存在时不读写缓存、不触发刷新；缓存存在时 `now() - fetchedAt < ttl`（默认 24h）为新鲜，返回 `mergeMetadata(baseEntry, cachedEntry)`（base 先出现字段优先、cache 补缺）；缓存缺失/过期才触发后台刷新（不阻塞本次，失败静默），本次返回快照条目或 null；缓存内容损坏/形状不对静默当作无缓存；同一 `cachePath` 的并发刷新合并为一次（in-flight Map，完成 finally 删除）。
  - 缓存是内部磁盘文件（`~/.moros/model-catalog.json`）；TS `isCacheFile` 只校验顶层 `fetchedAt` 为 number 且 `catalog` 是 record，不逐项校验 catalog 条目。
- 主流 agent harness 调研：
  - **Codex**：`codex-rs/models-manager/src/manager.rs` 与 `catalog.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/models-manager/src/manager.rs、https://raw.githubusercontent.com/openai/codex/main/codex-rs/models-manager/src/catalog.rs）中，`BUNDLED_MODELS` 用 `LazyLock` 加载内置快照（解析失败回退空），磁盘缓存 `models_cache.json` 默认 TTL 300s，定义 `RefreshStrategy::{InMemory, Online, Offline, OnlineIfUncached}`、合并 provider 响应与 bundled fallback、记录模型来源。与 Moros「内置快照 + 磁盘缓存 + 过期刷新 + 失败回退」方向高度一致；Codex 还带鉴权/ETag/模型来源标记，Moros 只做 models.dev 表单元数据补全，不需要照搬整套 manager。
  - **Pi**：官方文档 `https://docs.pi.dev/latest/models` 说明 Pi starts with bundled catalog、可 overlay pi.dev 新目录、缓存离线可用、`pi update --models` 强制刷新；与 Moros 内置快照 + 在线刷新 + 离线回退同方向，但 Pi 把目录用于 provider/模型可用性，Moros 用于表单默认字段回填。
  - **DeepSeek Harness**：官方文档 `https://deepseek-harness.github.io/deepseek-harness/guide/providers` 说明内置提供商模型目录自动刷新（约每 10 分钟）并可回退内置目录；同样符合快照 + 刷新 + 回退，但 TTL/刷新周期与触发方式不同，Moros 的 24h TTL、后台非阻塞刷新是既有契约。
  - **Grok Build**：`xai-grok-models/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-models/src/lib.rs）用 `include_str!("../default_models.json")` + `LazyLock` 编译期内嵌并懒解析默认模型 ID 列表，没有 models.dev 式元数据回填/磁盘缓存层；与 Moros `include_str!` + 懒解析快照写法一致，但功能面更窄。
  - **Claude Code**：官方 `https://code.claude.com/docs/en/model-config` 主要通过别名、已知模型 ID 模式的内置能力检测、`_SUPPORTED_CAPABILITIES` 等环境变量声明模型能力；未提供 models.dev 式元数据查询/回填。
  - **ZCode**：官方配置文档 `https://zcode.z.ai/en/docs/configuration` 用预设模板 + 预置模型清单（显示上下文窗口标签）与 Test model，模型元数据随模板内置，没有第三方 models.dev 回填。
- 结论：主流 harness 普遍采用「内置快照 + 缓存/刷新 + 回退」，Moros 的模型目录方向一致；Moros 特有行为（models.dev 字段归一化、逐字段合并、前缀裸名回退、24h TTL、后台刷新静默失败、表单只填默认值）保持不动。`config/index.ts` 仅 re-export 9 个 config 模块（不含 model-catalog），Rust `config/mod.rs` 已对齐，本次只新增 `pub mod model_catalog;`，不把 model-catalog 类型提升到 `config` 根导出。

**五问结论**

- 是否做复杂了？不复杂，但语义细节多：解析归一化 + 逐字段合并、表单默认值比较、缓存 TTL/合并、后台单飞去重、快照懒加载。必须保留全部边界：非 record 返回空表、条目即使全非法也存 `{}`、字段先到先得、`pdf` 只认 `pdf`/`*/pdf`、effort 精确小写且按固定优先级、布尔 reasoning 才补 `medium`、前缀回退仅取最后一段、新鲜缓存 base 优先、过期/缺失才后台刷新且本次返回快照、缓存损坏静默、TTL 默认 24h、刷新全异常返回 false。快照数据不手写，由现有 `snapshot.ts` 生成 JSON。
- 有没有更好的实现方案？复用现有 `ModelInputType` / `ModelReasoningEffort`（等价 `ReasoningEffortLevel`）、`support::atomic_write_file`、`reqwest::Client`（`OnceLock` 共享、`.no_proxy()` 便于测试与直连）、`serde_json`（`preserve_order` 保留 payload 顺序）；不新增依赖。`ModelCatalog = BTreeMap<String, ModelMetadata>` 提供确定性输出与 O(log n) 查找；`ModelMetadata` 字段 `Option<u64>` + camelCase 序列化并省略 `None`，与 TS JSON 契约一致；`MetadataFillable` 用具体结构体（`name/context_window/max_tokens/input/reasoning_efforts`），比 TS 泛型保留额外字段略简化，调用方在结构体外部保留额外字段即可（日志记录已知差异）。`RefreshCatalogOptions` 使用 owned `Arc<dyn Fn() -> u64 + Send + Sync>` 时钟、`PathBuf`、`String`，便于 `tokio::spawn` 后台刷新；`LookupCatalogOptions<'a>` 借用注入的 `catalog: Option<&'a ModelCatalog>`，与现有 options 风格一致；不提供 TS 的 `fetch` 闭包注入，HTTP 测试用本机 `TcpListener` 服务（沿用 `model_discovery` 测试风格）。快照 `snapshot.json` 由 TS `bundledModelCatalog` 经 Node 序列化生成（不是手写），打入库内用 `include_str!` + `OnceLock` 懒解析。
- 最小代码？新增 `core/src/config/model_catalog/{mod.rs,fill.rs,metadata.rs,snapshot.json}` 与 `core/tests/model_catalog.rs`，`core/src/config/mod.rs` 增加 `pub mod model_catalog;`；0 新依赖、0 新配置键、不改 schema/loader/settings；不复刻 `update-model-catalog.ts` 下载脚本或额外 CLI（后续需要更新快照时再由 TS 生成转换）。
- 性能最好？快照 731KB 编译期内嵌但只在未注入 `catalog` 查询时经 `OnceLock` 解析一次（避免 Core 启动解析）；`include_str!` 零拷贝嵌入；解析阶段仅对刷新得到的新 payload 做一次遍历；查找精确 + 裸名回退最多两次 `BTreeMap` 查找；新鲜缓存合并只 clone 必要元数据；后台刷新用 `tokio::spawn` 非阻塞，同一 cachePath 用全局 `Mutex<HashSet<PathBuf>>` 合并并发刷新；HTTP 超时只包住请求+JSON 读取；缓存写入复用 `atomic_write_file` 原子替换；解析/比较全为栈上标志数组，无正则、无额外线程。
- 主流 agent harness 是否一致？**方向一致**：内置快照 + 缓存 + 刷新 + 回退与 Codex（`BUNDLED_MODELS`、`models_cache.json`、`RefreshStrategy`）、Pi（bundled catalog + pi.dev overlay + 离线缓存 + `/models` 刷新）、DeepSeek Harness（内置目录自动刷新 + 回退内置）一致；Grok Build 只内嵌默认模型 ID，Claude Code 用内置模式/环境变量声明能力，ZCode 用预设模型列表，均无 models.dev 式表单元数据回填。**不对齐/保留 Moros 契约**：数据源固定 models.dev（非 provider 自身 `/models`），TTL 24h 而非 Codex 300s / DeepSeek 10min，刷新为非阻塞后台且失败静默，缓存字段合并、前缀裸名回退、`applyModelMetadata` 只填默认值均为 Moros 产品行为，继续保留。
- 已知计划差异：Rust 用 Tokio `Handle::try_current()` 触发后台刷新，无 Tokio runtime 时直接跳过（不 panic）；并发去重使用 cachePath 集合；缓存损坏/条目类型不合法时整体按无缓存处理并回退快照（比 TS 对部分畸形条目可能抛 TypeError 更稳健）；时间戳/TTL 用 u64 毫秒；`ModelCatalog` 按字典序保存/写缓存（语义不变，缓存文件内部格式）；`MetadataFillable` 为具体五字段结构体。

**产出**

- 新增 `core/src/config/model_catalog/snapshot.json`：由现有 `packages/core/src/config/model-catalog/snapshot.ts` 的 `bundledModelCatalog` 经 Node 导入后 `JSON.stringify` 生成（**非手写**），共 **4,365 个模型 / 655,896 字节**紧凑 JSON；`metadata.rs` 用 `include_str!("snapshot.json")` 编译期嵌入 + `OnceLock` 首次查询懒解析。
- 新增 `core/src/config/model_catalog/fill.rs`：`ReasoningEffortLevel`（复用 `ModelReasoningEffort` 类型别名）、`ModelMetadata`（camelCase、`Option` 字段省略 `None`）、`ModelCatalog = BTreeMap<String, ModelMetadata>`、`MetadataFillable`、`apply_model_metadata`。
- 新增 `core/src/config/model_catalog/metadata.rs`：`parse_catalog`、`refresh_model_catalog`、`lookup_model_metadata`、`bundled_model_catalog`、`RefreshCatalogOptions`、`LookupCatalogOptions`；完整实现字段归一化/逐字段合并、MIME 模态映射与固定优先级、effort 档位提取与 `medium` 保守回退、24h 缓存 TTL、base 优先的缓存合并、精确 ID + 最后一段裸名回退、后台单飞刷新与静默失败、原子写缓存、10s HTTP 超时；同时从 `metadata` 再导出 fill 的类型和函数（对齐 TS `metadata.ts` 的 re-export）。
- 新增 `core/src/config/model_catalog/mod.rs`：导出 `fill` / `metadata` 子模块及全部公开 API。
- 修改 `core/src/config/mod.rs`：增加 `pub mod model_catalog;`（不提升到 `config` 根导出，保持 TS `config/index.ts` 边界）。
- 新增 `core/tests/model_catalog.rs`：**16 个测试**覆盖解析归一化（limit/模态/effort 优先级）/ reasoning 布尔回退/非法值忽略/浮点整数 limit/同 ID 多供应商字段优先级/非对象载荷、表单回填只填默认值/保留用户修改/保留缺失字段、刷新成功写缓存（`fetchedAt` + 归一化 catalog）/无 cachePath 仍成功/HTTP 500/空目录/非法 JSON/非法 URL 返回 false/超时返回 false、注入 catalog 精确与前缀回退、内置快照懒加载与默认查询、新鲜缓存 base 优先合并、过期缓存回退并后台刷新、同 cachePath 并发去重只发一次请求、损坏/非法缓存静默回退。
- 校验结果：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **197 → 213**（新增 16 个）。
- 实现踩坑：
  - `reqwest` 在 workspace 关闭了默认特性（仅 `rustls-tls`），没有 `.json()` 方法；改为 `response.bytes().await` + `serde_json::from_slice`（与 `model_discovery` 一致）。
  - `Content-Length`/HTTP 解析测试用非阻塞 `TcpListener` + 停止标志实现可随时收尾的 `MockServer`，避免并发去重测试因等待第二个请求而阻塞。
  - `Handle::try_current()` 的 `Result` 用 `let Ok(handle) = ... else { return; }` 保持无 runtime 时静默跳过。
  - `http_client()` 用 `.as_ref().ok()` 避免 clippy `manual_ok_err`。

**下一步**：阶段 1 `config` 迁移完成（loader/schema/writer/settings/secrets/bootstrap/keys/model_ref/model_discovery/resolve_providers/model_catalog 均已落地，`config/index.ts` 边界已对齐）；下一阶段按 `docs/rust-refactor-plan.md` 推进到 `llm/*`（先调研 `llm/types` 或计划中首个 LLM 模块，仍按固定五问先写日志再实现）。

---

## 2026-12-19 · 阶段 2：`llm/retry`（`packages/core/src/llm/retry.ts` → `core/src/llm/retry.rs`）

**调研来源**

- 原实现：
  - `packages/core/src/llm/retry.ts`（94 行）：`ProviderError`（message/status/headers/retryable/errorType）、`isRetryable`、`withRetry`、私有 `getDelay`、私有 `abortableSleep`。
  - `packages/core/src/llm/types.ts`：`RetryOptions { maxRetries, maxDelayMs, signal?, onRetry? }`；`LlmClientOptions` 里的 `now/random/sleep` 可注入时钟、随机数与等待函数。
  - 调用点：`client.ts` 用 `withRetry` 包住一次完整的 `transport.withResponse`（含协议流解析）；`http.ts`、`json.ts`、SSE 与四个协议适配器都抛 `ProviderError`；`loop/agent-loop.ts` 读取 `status` / `errorType`。
  - 原行为细则：
    - `isRetryable`：`retryable` 显式为布尔时优先；否则 `status === undefined` 或 `status ∈ {408,409,429}` 或 `status >= 500` 为 true；非 `ProviderError` 的 `TypeError` 为 true（fetch 网络错误）。
    - 重试循环：每轮开始前检查 signal，已中止抛 `AbortError("Request aborted")`；执行 `operation`；成功后直接返回（即使此刻 signal 已中止）；失败后再查 signal，已中止抛 `AbortError`；`attempt >= maxRetries` 或不可重试则抛原错误；否则计算延迟、调用 `onRetry(error, attempt + 1, delay)`、可中止地等待，再进入下一轮。初始调用不算重试，`maxRetries: 0` 只失败不重试。
    - 延迟优先级：`retry-after-ms`（非空且 `Number(...)` 有限，夹到 `[0, maxDelayMs]`）→ `retry-after`（非空；有限数字按秒 ×1000，否则 `Date.parse(header) - now`；有限则夹到 `[0, maxDelayMs]`）→ 指数退避 `base = min(500 * 2 ** attempt, maxDelayMs)`，`max(0, Math.round(base * (0.75 + random() * 0.5)))`（`attempt` 从 0 开始，即首次失败用 500ms 基准；抖动范围 0.75–1.25，且上限只夹 base，不夹最终抖动值）。
    - 等待期间或等待前 signal 已中止都抛 `AbortError`。
- 主流 agent harness 调研：
  - **Codex**：`codex-rs/codex-client/src/retry.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/codex-client/src/retry.rs）用 `RetryPolicy { max_attempts, base_delay, retry_on }`，按 `TransportError` 分类（429、5xx、Timeout/Connection/Network 可重试，Build/Policy/RetryLimit/ResponseTooLarge 不可重试），`RetryAfter` 优先于本地指数退避，无 advice 时 `backoff(base, attempt)` 2 的幂次 × 0.9–1.1 抖动；`http-client/src/retry_after.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/http-client/src/retry_after.rs）先采样系统时间与 `Instant`，`Retry-After` 支持纯数字秒或 HTTP-date，捕获截止时刻避免传递错误时重置等待；`http-client/src/error.rs` 保留状态/headers/retry_after。
  - **Grok Build**：`crates/codegen/xai-grok-sampler/src/retry.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-sampler/src/retry.rs）按 `SamplingError` 分类：auth/加密内容发到会话不重试，413/图片错误改为剥图重试，429 有独立阈值并可读 `retry_after` 秒，其他可重试错误首次 200ms 重建客户端、随后 2s 起跳封顶 30s、±20% 抖动；`xai-grok-http/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-http/src/lib.rs）另有通用 `send_with_retry_escaping_pool`（最多尝试次数、非重试错误快速失败、重试前 backoff）。
  - **Pi**：官方设置文档（https://docs.pi.dev/latest/settings）的 `retry.enabled/maxRetries=3/baseDelayMs=2000/maxAgentDelayMs=60000`、`retry.provider.maxRetries=0/maxRetryDelayMs=60000`；源码 `badlogic/pi-mono` 的 `packages/ai/src/utils/retry.ts`（https://raw.githubusercontent.com/badlogic/pi-mono/main/packages/ai/src/utils/retry.ts）按错误文本分类，非重试配额/账单错误快速失败，可重试错误按 `baseDelayMs * 2^(attempt-1)` 封顶并支持取消等待，`Retry-After` 延迟参与上限。
  - **Claude Code**：官方错误参考（https://code.claude.com/docs/en/errors）说明对 5xx/超时/429/529 等瞬时错误最多 10 次指数退避重试（529 默认 base 500ms、max 32000ms，可配置），并区分流已开始后不重放请求；部分文档与社区分析给出 base 500ms、上限 32s、抖动/Retry-After 思路，具体实现随版本变化。
  - **ZCode**：官方配置文档（https://zcode.z.ai/en/docs/configuration）重点是 provider/协议预设；可参考的 ZCode CLI 配置文档（https://raw.githubusercontent.com/tornado404/zcode-cli/HEAD/docs/CONFIGURATION.md）显示默认 5 次重试，429/5xx/超时/断流/网络错误可重试，认证与非法请求不重试，退避由官方 runtime 执行。
  - **DeepSeek Harness**：`packages/llm/llm-retry/README.zh.md`（https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/packages/llm/llm-retry/README.zh.md）默认 normal mode 对 `EMPTY_RESPONSE` / `INVALID_TOOL_ARGUMENTS` / `RATE_LIMIT` / `SERVER` / `TIMEOUT` / `TRANSPORT` 最多重试 5 次，退避 500ms–10s、10% 抖动；有效且未超界的 `Retry-After` 覆盖本地退避，等待可取消且重试在持久步骤边界执行；`llm-pi-ai` / `llm-deepseek` README 说明按 provider 路由配置 `retryPolicy`，直接 `ctx.llm.stream()` 保持单次尝试。
- 结论：主流 harness 的重试核心一致：**按错误类型/状态分类（只重试瞬时错误）+ 有界指数退避 + 抖动 + 优先遵守 `Retry-After` + 可取消等待**。差异在于重试边界与默认值（Codex 按 HTTP/采样层分别重试、Grok 有 429 阈值与剥图重试、Pi 默认 agent 级重试、DeepSeek 在持久步骤边界先写日志再等待）。Moros 的重试在 `LlmClient` 单次请求层，公开 API 固定为 `ProviderError` / `isRetryable` / `withRetry`，状态集合、`retry-after-ms` 优先、`retry-after` 秒/日期、0.75–1.25 抖动、`maxDelayMs` 只夹 base、`onRetry(error, attempt+1, delay)` 与可注入 `now/random/sleep` 是现有契约，**保持不对齐默认次数/其他项目的特殊重试策略**。

**五问结论**

- 是否做复杂了？没有。TS 只有三块：错误结构、可重试判断、带退避/取消的重试循环；但边界多且都要保留：显式 `retryable` 优先、状态码缺省视为可重试、成功结果即使已取消也直接返回、失败后先查取消再判断重试、回调收到 1-based 次数、`retry-after-ms` > `retry-after` > 指数退避、HTTP-date 与 `now` 做差、两种 header 都夹最终值而指数退避只夹 base、取消覆盖运行前/操作后/等待中/回调中。
- 有没有更好的实现方案？Rust 直接复用 `reqwest::header::HeaderMap`（已在依赖内，大小写不敏感、可 Clone）存 headers；取消用 `tokio_util::sync::CancellationToken`（与 `config/resolve_providers` 一致）；等待用 `tokio::time::sleep` + `tokio::select!` 竞争 `cancelled()`，不新增任务/线程。随机抖动不引 `rand`：用 `RandomState` + 原子计数 + 纳秒时间做散列转 `[0,1)`，仅在需要本地退避时调用。HTTP-date 不引 `httpdate`：手写紧凑解析 IMF-fixdate / RFC 850 / asctime 并做公历到 epoch 毫秒换算。`ProviderError` 用公开字段 + builder 方法构造；`with_retry` 统一以 `Result<T, ProviderError>` 为错误类型，传输层网络错误后续统一包装成无 status 的 `ProviderError`（语义等价 TS 的 `TypeError` 可重试）。
- 最小代码？新增 `core/src/llm/{mod.rs,retry.rs}`、`core/tests/llm_retry.rs`，`core/src/lib.rs` 加一行 `pub mod llm;`；`RetryOptions` 暂放 `retry.rs`，后续 `llm/types.rs` 落地时再 re-export/迁移以保持 `llm::RetryOptions` 路径。0 新依赖、0 配置键；不复刻其他项目的持久重试事件、剥图重试、多传输 failover。
- 性能最好？热路径无正则：header 查找为 `HeaderMap` 哈希/线性小表查找，延迟计算纯算术；默认路径无额外分配（错误消息与回调除外）；仅显式 HTTP-date 才解析日期；无异步通道/无 spawn，取消直接 `select!`；`on_retry` / `now` / `random` / `sleep` 用可选 `Arc`，不配置时零开销（`sleep` 默认走 Tokio timer）。
- 主流 agent harness 是否一致？**核心逻辑一致、默认策略按 Moros 契约保留**：都只重试瞬时错误、有界指数退避 + 抖动、尊重 `Retry-After`、等待可取消；Codex/Grok 的 `Retry-After` 与退避分类、Pi/Claude 的指数退避与上限、DeepSeek 的 500ms–10s + 10% 抖动均方向一致。不对齐部分：Moros 状态集合含 408/409/429/5xx 且无 status 默认可重试；抖动为 0.75–1.25（对称 ±25%，与 DeepSeek 10%/Codex 10% 不同）；`maxDelayMs` 仅夹 base 不夹抖动后结果；默认重试次数由调用方 `LlmClient` 决定（3 次 / max 60s 在后续 client），本模块只执行传入选项；不引入剥图重试、429 独立阈值、多 provider fallback、持久重试事件等其它 harness 产品逻辑。
- 已知计划差异：`ProviderError.headers` 用 `Option<HeaderMap>`（TS `Headers | undefined`），同名多 header 只取首个（TS 会把值用逗号合并，Retry-After 场景无影响）；`status` 用 `Option<u16>`、`error_type` 用 `Option<String>`；Rust 没有 `Error.name` 属性，中止错误用 `ProviderError("Request aborted", retryable=false)` 表示（保持消息与非重试语义）；`with_retry` 只接收返回 `Result<T, ProviderError>` 的操作（其他错误应由调用方先归一化为 `ProviderError`）；延迟统一为 `u64` 毫秒（`retry-after-ms` 小数会截断；计算退避本身为整数）；HTTP-date 支持 IMF-fixdate / RFC 850 / asctime，不覆盖 `Date.parse` 接受的任意非 HTTP 日期字符串，其中 asctime 按 HTTP 规范固定按 GMT 解析（JS `Date.parse` 对无时区字符串按本地时区）；`RetryOptions` 使用 `CancellationToken` 而非 `AbortSignal`，回调/注入用 `Arc<dyn Fn ...>`；`max_retries` 为 `u32`、`max_delay_ms` 为 `u64`（TS 为 number，负数由调用方在传入前校验）；`RetryOptions` 位置暂为 `llm::retry::RetryOptions`（并在 `llm` 根 re-export）。

**产出**

- 新增 `core/src/llm/retry.rs`：`ProviderError`（message/status/headers/retryable/error_type + builder）、`is_retryable`、`RetryCallback`/`RetryNow`/`RetryRandom`/`RetrySleep`、`RetryOptions`（默认 3 次 / 60s 上限，与原 `LlmClient` 默认值一致）、`RetryRuntime`（可注入 now/random/sleep）、`with_retry`；内部实现 `retry_delay_ms`、`clamp_delay`、`sleep_with_cancel`、`default_random`（`RandomState` + 原子计数 + 纳秒时间散列转 `[0,1)`）与紧凑 HTTP-date 解析（IMF-fixdate / RFC 850 / asctime + 公历到 epoch 毫秒换算，无新增依赖）。
- 新增 `core/src/llm/mod.rs`：声明 `retry` 子模块并在 `llm` 根导出 `ProviderError`、`RetryOptions`、`RetryRuntime`、`with_retry` 等公开 API。
- 修改 `core/src/lib.rs`：增加 `pub mod llm;`。
- 新增 `core/tests/llm_retry.rs`：**16 个测试**覆盖错误构造与 Display、状态码分类与显式 `retryable` 覆盖、首次成功不等待、带退避/回调重试至成功（attempt 1-based）、耗尽返回最后一次错误、`max_retries=0` / 不可重试立即失败、显式 `retryable=true` 覆盖 400、`retry-after-ms` 优先/夹取/负数/非法值回退、`retry-after` 秒/小数/夹取/非法值回退/空 header 跳过、HTTP-date 三种格式与过去时间夹到 0、指数退避抖动边界/上限先夹 base 再抖动、预取消不调用操作、失败后取消先于回调与等待、回调取消阻止等待、注入 sleep 被取消打断、默认 Tokio sleep 被取消提前唤醒、操作中取消成功结果仍直接返回。
- 校验结果：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **213 → 229**（新增 16 个）。
- 实现踩坑：
  - `HeaderMap::get` 对不存在的 header 返回 `None`，`HeaderValue::to_str` 可能失败，均按缺失处理；空字符串 header 要像 TS 一样跳过（`"0"` 和 `" "` 仍按 0 参与计算）。
  - `tokio::select!` 分支要求 future 可被 pin，`sleep_with_cancel` 内先用 `async move` 包住注入/默认 sleep，再与 `token.cancelled()` 竞争；等待前必须再查一次取消，否则回调里取消会在自定义即时 sleep 下漏判。
  - 指数退避先算 `base = min(500 * 2^attempt, maxDelayMs)` 再乘抖动，上限只夹 base；测试明确覆盖 `max_delay_ms=600, random=1.0` 时 attempt 1 得 750（大于 600），与 TS 一致。
  - HTTP-date 手写 `days_from_civil`（Hinnant 算法）避免引入 `httpdate`；RFC 850 两位年份按 `>50 → 19xx` 处理，与 V8 `Date.parse` 对 70/94/99 的结果一致。

**下一步**：进入 `llm` 下一模块，优先 `llm/types`（请求/响应/选项/流事件等纯类型与 `RetryOptions` 归属整理）或 `llm/json`（先完成 `json.ts` 这类小模块，依赖本条的 `ProviderError`）。

---

## 2026-12-19 · 阶段 2：`llm/json`（`packages/core/src/llm/json.ts` → `core/src/llm/json.rs`）

**调研来源**

- 原实现：`packages/core/src/llm/json.ts`（35 行）只有四个函数：
  - `parseJsonObject(raw, message)`：`JSON.parse` 失败或顶层不是普通对象都抛 `ProviderError(message, undefined, undefined, false)`，**严格解析，不修复、不剥离 markdown**。
  - `asObject(value, message = "Expected object")`：拒绝 falsy、非 object、数组、null；成功原样返回对象引用。
  - `objectAt(value, key)`：value 非普通对象或子值非普通对象返回 `undefined`，不抛错。
  - `stringAt(value, key)`：子值是 string 才返回（保留空串），否则 `undefined`。
  - 调用点：四个协议适配器（anthropic-messages / chat-completions / responses / google-generative-ai）解析每个 SSE data；`adapter/shared.ts` 用 `parseJsonObject(value.json || "{}", "Malformed arguments for tool ...")` 解析工具参数；没有独立 `json.test.ts`。
- 原行为细则：
  - `JSON.parse` 的语法错误被吞掉，只保留调用方传入的 message，`retryable: false`、无 status/headers/errorType。
  - 顶层合法但为数组、字符串、数字、布尔、`null` 时与语法错误同样处理，message 不变。
  - 纯函数无状态；`objectAt`/`stringAt` 对数组、null、原始值、缺失 key 全部返回 `undefined`；对象只认普通对象（Rust `Value::Object`）。
- 主流 agent harness 调研：
  - **Codex**：Rust SSE 层 `codex-rs/codex-client/src/sse.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/codex-client/src/sse.rs）只负责转发原始 UTF-8 `data:` 帧；协议解析用 `serde_json` 的 `Value`/强类型结构，解析失败作为流/协议错误返回，没有单独的 `asObject` 运行时收窄函数（Rust 类型系统在编译期已完成大部分收窄）。
  - **Grok Build**：`crates/codegen/xai-grok-sampler/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-sampler/src/lib.rs）把流/响应类型放在 `types`/`stream` 模块，JSON 解析同样用 `serde_json` 反序列化到类型或 `Value`，错误按采样错误分类，不对外暴露 small helper。
  - **Pi**：`packages/ai/src/utils/sse.ts`（https://raw.githubusercontent.com/badlogic/pi-mono/main/packages/ai/src/utils/sse.ts）只解码 SSE 帧并输出 `{ event, data, raw }`；各 provider 自己 `JSON.parse`，失败抛错（JSON 解析失败不重试）。没有 Markdown 提取/自动修复。
  - **Claude Code**：官方错误参考（https://code.claude.com/docs/en/errors）把损坏事件（data 不是有效 JSON / 内容缺失 / 与事件类型不匹配）归为 “The response stream was malformed”，属于协议错误而非自动修复。
  - **DeepSeek Harness**：`llm-retry` 文档（https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/packages/llm/llm-retry/README.zh.md）把 `INVALID_TOOL_ARGUMENTS` 作为独立错误类别；工具参数 JSON 在严格边界解析，失败不是静默修复。
  - **ZCode**：官方文档/配置未定义独立 JSON 收窄工具；其 Node 运行时与 Pi 系生态使用原生 `JSON.parse` 和 try/catch 分类协议错误，不内置 Markdown JSON 修复。
- 结论：主流 harness 对网络/模型 JSON 的共同做法是**严格解析 + 解析失败归为协议/响应错误，不自动修复**；Rust 项目直接用 `serde_json::Value`/结构体完成对象收窄。Moros 的 `json.ts` 价值在于四个适配器统一错误文案、`retryable=false` 分类，以及 `asObject`/`objectAt`/`stringAt` 的安全读取约定，保持这些行为即可，不引入 JSON 修复/提取逻辑。

**五问结论**

- 是否做复杂了？没有。只有解析对象、校验对象、读子对象、读字符串四个纯函数；不引入 JSON Pointer、schema 校验、自动修复、类型推导等额外能力。
- 有没有更好的实现方案？直接复用工作区已有 `serde_json::Value` / `Map<String, Value>`（`preserve_order` 已开启），不新增依赖；`parse_json_object` 解析后直接 `match` 取出 `Value::Object(map)`，把 map move 出来避免 clone；`as_object` 借用 `Value::as_object()` 零拷贝；`object_at` / `string_at` 接受 `&JsonObject`（即 `&Map<String, Value>`），用 `Value::as_object()` / `Value::as_str()` 判断，零分配；失败统一 `ProviderError::new(message).with_retryable(false)`，完全复用上一条 `llm/retry` 的错误类型。
- 最小代码？新增 `core/src/llm/json.rs`、`core/tests/llm_json.rs`，在 `core/src/llm/mod.rs` 增加 `pub mod json;` 并 re-export 四个函数与 `JsonObject` 别名；不动 `retry.rs`；0 新依赖。
- 性能最好？每个 payload 只做一次 `serde_json::from_str`；顶层对象直接 move，无二次序列化/反序列化；`as_object` 是 enum 分支判断；`object_at` / `string_at` 是一次 `Map` 查找 + 一次 enum 分支，无闭包分配、无正则、无字符串拷贝；错误路径只在失败时构造一次 `ProviderError`。
- 主流 agent harness 是否一致？**一致**：都走语言原生严格 JSON 解析，解析失败归协议错误、不自动修复；Rust 侧用 `serde_json::Value` 收窄与 Codex/Grok 的写法一致，TS 侧 Pi/DeepSeek 的直接 `JSON.parse` + 错误分类与 Moros 原实现一致。**不对齐部分**：不引入其他项目/第三方库的 Markdown JSON 提取、容错修复、宽松解析；`objectAt`/`stringAt` 在 Rust 中接收已知对象引用（`&JsonObject`），缺失对象由调用方用 `Option::and_then` 串联，而不是 TS 接收 `unknown` 再内部判空。
- 已知计划差异：`asObject` 的默认 message `"Expected object"` 在 Rust 中改为显式 `message` 参数（TS 内部也总是传 message，默认值无调用点）；Rust 返回 `serde_json::Map<String, Value>`（保留 JSON 键顺序）；数字按 `serde_json::Number`（i64/u64/f64）保留，整数精度可能高于 JS double；`object_at` / `string_at` 对 `&JsonObject` 操作，不直接接受任意 `Value`，需要时先 `as_object` 或 `Value::as_object()`。

**产出**

- 新增 `core/src/llm/json.rs`：`JsonObject = serde_json::Map<String, Value>`、`parse_json_object`、`as_object`、`object_at`、`string_at`；解析失败或顶层非对象统一构造 `ProviderError::new(message).with_retryable(false)`（status/headers/error_type 均为空）；`parse_json_object` 直接 `match Value::Object(map)` move 出 map，无二次 clone。
- 修改 `core/src/llm/mod.rs`：增加 `pub mod json;` 并在 `llm` 根 re-export `JsonObject` 与四个函数。
- 新增 `core/tests/llm_json.rs`：**6 个测试**覆盖对象解析与字段读取（空串保留、嵌套对象、数组/null/缺失返回 None、非字符串忽略）、嵌套 `object_at` 链与各类非对象拒绝、非法 JSON 返回指定 message 且 `retryable=false` / 无 status/headers/errorType / `is_retryable=false`、合法但顶层非对象（数组/null/布尔/数字/字符串）同样报错、`as_object` 对对象借用成功与非对象拒绝、重复 key 后者生效与反斜杠/中文保留。
- 校验结果：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **229 → 235**（新增 6 个）。
- 实现踩坑：
  - 不能用 `as_object(&value, message)?.clone()` 返回顶层 map，会多进行一次 Map 克隆；直接 `match value { Value::Object(map) => Ok(map), ... }` 零拷贝 move。
  - `serde_json::Map` 开启 `preserve_order` 后是 IndexMap，`get` 按 key 查找；重复 key 解析由 serde_json 处理为后值覆盖原值（键位置保持首次出现），与 JS 对象赋值结果一致。
  - 集成测试里 `unwrap_err()` 要求 `Ok` 类型实现 `Debug`；`serde_json::Map` 已实现，无需额外包装。

**下一步**：进入 `llm/types`（规范消息、模型请求/响应、推理强度、`RetryOptions` 归属整理等纯类型），之后再做 `llm/sse`、`llm/http` 与协议适配器。

---

## 2026-12-19 · 阶段 2：`llm/types`（`packages/core/src/llm/types.ts` → `core/src/llm/types.rs`）

**调研来源**

- 原实现：`packages/core/src/llm/types.ts`（70 行）纯类型，无运行时代码：
  - `ReasoningEffort`：`"off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"`。
  - `ImageMediaType`：`image/png | image/jpeg | image/webp | image/gif`。
  - `CanonicalPart`：按 `type` 区分的 `text { text }` 或 `image { mediaType, data }`。
  - `CanonicalMessage`：按 `role` 区分的 `system { content }`、`user { content: string | CanonicalPart[] }`、`assistant { content, toolCalls? }`、`tool { toolCallId, content, isError? }`。
  - `CanonicalToolCall`：`{ id, name, arguments: Record<string, unknown>, itemId? }`；`itemId` 是 Responses 协议 `fc_xxx` 原始 item id，必须与调用 id 区分并原样保留。
  - `ModelRequest`：provider/model/api/baseUrl/proxyMode?/httpProxy?/apiKey/headers?/timeoutMs?/streamIdleTimeoutSec?/maxTokens/reasoningEffort?/messages/tools?；`api` 为四协议枚举；`tools` 内联 `{ name, description, parameters: Record<string, unknown> }`。
  - `ModelUsage`：`inputTokens`、`outputTokens`、`cacheReadTokens?`、`cacheWriteTokens?`。
  - `ModelResponse`：`text`、`reasoning?`、`toolCalls`、`usage?`、`stopReason`（`end_turn | tool_use | max_tokens | error`）。
  - `LlmClientOptions`：`fetch?`、`env?`、`now?`、`random?`、`sleep?`；`RetryOptions` 定义也在此文件，但 Rust 第二十条已放在 `retry.rs`。
  - 使用面：四个协议适配器（请求体构造/响应解析）、`client.ts`、`compaction/compactor.ts`、`config/model-catalog/fill.ts`、`config/model-discovery.ts`、`loop/{agent-loop,message-replay,image-budget}.ts`、`review.ts`、`session/image-file.ts`、`harness/types.ts`、`core.ts`；没有独立 `types.test.ts`，形状由 `llm-stream.test.ts` 等间接覆盖。
- 主流 agent harness 调研：
  - **Grok Build**：`crates/codegen/xai-grok-sampling-types/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-sampling-types/src/lib.rs）开宗明义是 “Pure data types for the xAI sampling / chat-completion API layer”，**无 I/O**；按 `conversation` / `messages` / `error` / `provider_error` / `types` 分模块并统一 re-export，供上层 `xai-grok-shell`、`xai-chat-state` 等共享。
  - **Pi**：`packages/ai/types.ts`（https://raw.githubusercontent.com/badlogic/pi-mono/main/packages/ai/src/types.ts）定义 `KnownApi` 字符串联合、`TextContent/ThinkingContent/ImageContent/ToolCall`、按 `role` 区分的 `SystemMessage/UserMessage/AssistantMessage/ToolResultMessage`、`Usage`（cacheRead/cacheWrite/reasoning 等细分）、`StopReason` 字符串联合、递归 `JsonValue/JsonObject`；`UserMessage.content: string | (TextContent | ImageContent)[]` 与 Moros 的 `CanonicalMessage`/`CanonicalPart` 结构同构。Pi 的图片字段叫 `mimeType`，Moros 叫 `mediaType`，属于既有 wire 契约差异，不照搬。
  - **Codex**：Rust 侧按 `codex-rs` crate 分层，协议请求/响应/usage/错误均有强类型结构体 + `serde`，网络与重试在 client/http 层（前序调研已看 `codex-client/src/retry.rs`、`http-client/src/{retry_after,error}.rs`）；类型层不依赖 I/O，与 Grok Build 的 pure types crate 思路一致。
  - **DeepSeek Harness**：TS monorepo 把 `llm-*` 拆为 provider 适配器 + 重试/错误归类（`packages/llm/llm-retry/README.zh.md`，前序已读），上游/下游通过统一的 LLM 错误类别与工具参数边界交换数据，具体 provider 的请求响应形状由各自 adapter 持有。
  - **Claude Code**：SDK/流协议按内容块 `type`（text / tool_use / tool_result 等）与事件类型区分（官方错误文档 https://code.claude.com/docs/en/errors 要求事件类型与内容匹配）；内部消息是 provider 原生块结构，不对外暴露跨协议 canonical 请求类型。
  - **ZCode**：官方配置文档（https://zcode.z.ai/en/docs/configuration）只定义 provider/模型预设；运行时消息沿用 Node 侧 provider 原生 JSON 形状，无独立 canonical types 模块。
- 结论：主流 harness 都把**与协议无关的规范消息/响应类型**独立成纯数据类型层，并用判别联合（role/type tag）表达多态消息与内容块；provider 线格式差异留给 adapter。Moros 的 `llm/types.ts` 同样是纯类型层，需完整保留所有 union/tag/可选字段与 `itemId`、`isError`、`reasoning` 等协议细节；Rust 侧可直接复用已有 Rust 枚举，避免再造同一组字符串枚举。

**五问结论**

- 是否做复杂了？没有。只定义数据结构与 serde 形状，不加入消息校验（下一步 `llm/messages`）、URL/请求构造（adapter）、网络/重试（已有 `retry`/后续 `http`）或运行时选项逻辑。
- 有没有更好的实现方案？直接复用仓库里已存在且 serde 值完全一致的 Rust 枚举，零转换、零重复定义：
  - `ReasoningEffort`、`ProviderApi`、`ProxyMode` 来自 `config::schema`（`off/minimal/low/medium/high/xhigh/max`、四种 kebab-case api、`system/direct/manual` 完全一致；后续 `ModelRequest.api` 直接用 `ProviderApi`，避免新增 `ApiProtocol` 再转来转去）。
  - `ImageMediaType` 来自 `events::ImageMediaType`（四种 MIME 完全一致，且事件层图片附件已经用它）。
  - `CanonicalToolCall.arguments` / `ModelTool.parameters` 直接复用 `llm::json::JsonObject = serde_json::Map<String, Value>`（保留 key 顺序）。
  - `types.rs` 重导出 `RetryOptions`（定义仍在 `retry.rs`，Rust 侧带 `CancellationToken`/`Arc` 回调，不适合照搬 TS 接口）；不移动定义、不破坏第二十条 API。
  - 判别联合用 serde 内部标签：`CanonicalPart` 用 `#[serde(tag = "type", rename_all = "lowercase")]` + `mediaType` 字段重命名；`CanonicalMessage` 用 `#[serde(tag = "role", rename_all = "lowercase")]` + `toolCalls` / `toolCallId` / `isError` 字段重命名；`user.content` 用 `#[serde(untagged)] enum UserContent { Text(String), Parts(Vec<CanonicalPart>) }`。可选字段统一 `Option<T>` + `#[serde(default, skip_serializing_if = "Option::is_none")]`，与 TS 省略 `undefined` 的输出一致。`headers` 用 `BTreeMap<String, String>` 与 `ResolvedProvider.headers` 一致且输出确定。
- 最小代码？新增 `core/src/llm/types.rs`、`core/tests/llm_types.rs`，在 `core/src/llm/mod.rs` 增加 `pub mod types;` 并 re-export 全部公开类型；不改 `retry.rs`、`json.rs` 与既有 config/events 模块；0 新依赖。
- 性能最好？纯类型零运行时开销；Option 默认省略序列化减少 payload；`#[serde(tag=...)]` 直接按字段判别，无额外包装层；`JsonObject` 保持 IndexMap 顺序；没有运行时校验/克隆/装箱；`LlmClientOptions` 用 `Arc` 回调与 `HashMap` 环境变量，克隆只增引用计数/小结构。`BTreeMap` headers 小表查找可忽略且序列化确定。
- 主流 agent harness 是否一致？**一致**：Grok Build 纯数据类型 crate、Pi `types.ts` 判别联合消息/内容块、Codex Rust serde 强类型协议、Claude/DeepSeek/ZCode provider-adapter 分离都是同一路线——canonical 类型与线协议解耦，adapter 负责映射。**不对齐部分**：Pi 的 `mimeType` 命名、更细的 thinking/toolResult 角色、诊断/时间戳字段不引入；Codex/Grok 的完整请求/响应/流事件强类型不在本模块扩张；Moros 保留自己的 `mediaType`、四角色消息、`itemId`、`isError`、`reasoning`、`proxyMode/httpProxy` 与 stopReason 字符串契约。
- 已知计划差异：
  - 复用 `config::schema::{ReasoningEffort, ProviderApi, ProxyMode}` 与 `events::ImageMediaType`：Rust 中 `llm::types::ReasoningEffort` 与 `config::schema::ReasoningEffort` 是同一类型（TS 两处是各自声明的结构等价 union），JSON 序列化值完全一致。
  - 为 TS 内联类型补充 Rust 具名类型：`UserContent`（`string | CanonicalPart[]`）、`ModelTool`（tools 数组元素）、`StopReason`（stopReason union）；`ModelRequest.api` 用 `ProviderApi`。
  - `Option<T>` 反序列化时把显式 `null` 当 `None`（TS 接口为 `?:`，自身代码永不写 null）；`headers` 用 `BTreeMap` 键排序，不保留插入顺序（HTTP header 语义无序）。
  - `ModelRequest` 的 `timeout_ms` / `stream_idle_timeout_sec` / `max_tokens`、`ModelUsage` 各 token 数均为 `u64`；`messages` 为 `Vec<CanonicalMessage>`，`tools` 为 `Option<Vec<ModelTool>>`。
  - `LlmClientOptions` 不包含 `fetch`（Rust 侧后续用 `reqwest`/可注入传输与本地 mock server，不模拟 JS `typeof fetch`）；`env` 用 `Option<HashMap<String, String>>` 取代 `NodeJS.ProcessEnv`；`now/random/sleep` 复用 `RetryNow/RetryRandom/RetrySleep`；`RetryOptions` 从 `retry.rs` re-export 而非定义在本文件。
  - `CanonicalMessage` 序列化形状：assistant 的 `toolCalls` 为 `None` 时省略，user 文本直接是字符串、部件数组为 `[{type,...}]`，tool 的 `isError` 为 `None` 时省略；全部与原 TS 对象字面量一致。

**产出**

- 新增 `core/src/llm/types.rs`：
  - 重导出：`ReasoningEffort` / `ProviderApi` / `ProxyMode`（来自 `config::schema`）、`ImageMediaType`（来自 `events`）、`RetryOptions`（来自 `retry.rs`）。
  - 具名类型：`CanonicalPart`（tag=`type`，`text` / `image{mediaType,data}`）、`UserContent`（untagged：`Text(String)` / `Parts(Vec<CanonicalPart>)`）、`CanonicalMessage`（tag=`role`：`System` / `User` / `Assistant{toolCalls?}` / `Tool{toolCallId,isError?}`）、`CanonicalToolCall{id,name,arguments,itemId?}`、`ModelTool{name,description,parameters}`、`ModelRequest`（camelCase，全部可选字段 None 省略）、`ModelUsage`（camelCase，缓存字段 None 省略）、`StopReason`（snake_case：`end_turn/tool_use/max_tokens/error`）、`ModelResponse`（camelCase，reasoning/usage None 省略）、`LlmClientOptions`（`env/now/random/sleep`，`Default` + `Clone`）。
  - `arguments` / `parameters` 使用 `JsonObject`；`headers` 使用 `BTreeMap<String,String>`；`messages` 为 `Vec<CanonicalMessage>`；`timeout_ms` / `stream_idle_timeout_sec` / `max_tokens` / usage token 数为 `u64`。
- 修改 `core/src/llm/mod.rs`：增加 `pub mod types;` 并在 `llm` 根 re-export 全部公开类型（`RetryOptions` 已由 `retry` 导出，不重复）。
- 新增 `core/tests/llm_types.rs`：**7 个测试**覆盖枚举字符串契约与复用类型同一性（`ImageMediaType == events::ImageMediaType`）、全部消息变体序列化 tag/字段与往返（system/user 文本/user 部件/assistant 有/无 toolCalls/tool 有/无 isError、assistant toolCalls 省略、isError=false 保留）、工具参数 key 顺序保留与 itemId 缺省省略、`ModelRequest` 完整往返 + 最小请求 7 个必填字段且 7 个可选字段省略、`ModelResponse`/`ModelUsage` 往返与缓存可选字段省略 + 四种 stopReason、非法 canonical 形状（非法 MIME、未知 role、assistant 缺 content、tool 缺 toolCallId、text 部件缺 text、user content 为对象）被拒绝、`LlmClientOptions` 默认/构造与 `types::RetryOptions` 重导出可用。
- 校验结果：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **235 → 242**（新增 7 个）。
- 实现踩坑：
  - 最小 `ModelRequest` 必填字段是 7 个（provider/model/api/baseUrl/apiKey/maxTokens/messages），测试最初误写 8，跑测后发现并修正。
  - `#[serde(tag = "role", rename_all = "lowercase")]` 只重命名 enum variant，不会重命名 struct variant 字段；`toolCalls` / `toolCallId` / `isError` / `mediaType` 必须显式 `#[serde(rename = "...")]`。
  - `UserContent` 用 `#[serde(untagged)]` 才能序列化成 TS 的 `string | CanonicalPart[]`；若加 tag 会多出字段破坏契约。
  - `CanonicalToolCall.arguments` 用 `JsonObject`（`serde_json::Map` 保留顺序）而非 `serde_json::Value`，在类型上就拒绝非对象参数，符合 TS `Record<string, unknown>` 契约。

**下一步**：进入 `llm/messages`（`images` 的 MIME/Base64 校验）或 `llm/sse`（SSE 解析），继续依赖本条的 canonical 类型与第二十条的 `ProviderError`。

---

## 2026-12-19 · 阶段 2：`llm/messages`（`packages/core/src/llm/messages.ts` → `core/src/llm/messages.rs`）

**调研来源**

- 原实现：`packages/core/src/llm/messages.ts`（20 行）：
  - `IMAGE_MEDIA_TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"]`。
  - `validateImagePart(part)`：只处理 `type === "image"`；非允许 MIME 抛 `Unsupported image media type: ${part.mediaType}`；`part.data` 必须匹配正则 `^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$`，否则抛 `Image data must be valid Base64`；文本部件直接返回。
  - `validateMessages(messages)`：只遍历 `role === "user"` 且 `content` 为数组的消息，对每个 part 调 `validateImagePart`；字符串 content、system/assistant/tool 消息完全跳过。
  - 调用点：`client.ts` 在选 adapter 和 `withRetry` 之前先 `validateMessages(request.messages)`；抛的是普通 `Error`（不是 `ProviderError`），不进入重试。没有独立 `messages.test.ts`，由上层请求路径间接约束。
  - Base64 接受语义是**纯语法**：空串合法；长度必须为 4 的倍数；仅标准 alphabet `A-Za-z0-9+/`；末尾只能无 padding、`==`（2 字符）或 `=`（3 字符）；不允许空白、换行、URL-safe `-`/`_`、data URL 前缀；不校验实际图片字节/魔数/未使用位。
- 主流 agent harness 调研：
  - **Pi**：`packages/ai/types.ts`（https://raw.githubusercontent.com/badlogic/pi-mono/main/packages/ai/src/types.ts）的 `ImageContent` 为 `{ type: "image"; data: string; mimeType: string }`，`UserMessage.content` 支持 `string | (TextContent | ImageContent)[]`；请求前由 provider/工具层处理图片数据，类型层只约定 base64 + MIME，不把校验逻辑混进消息类型。
  - **DeepSeek Harness / DeepSeek API**：官方视觉文档（https://api-docs.deepseek.com/zh-cn/guides/vision/）支持 JPEG/PNG/GIF/WebP，并说明由**实际文件内容**判断格式而非文件名或声明的 MIME；SDK 示例图片块为 `{type:"image", data: base64, mimeType:"image/png"}`；附件层在消息接收前校验/归一化图片并拒绝不支持格式。其校验比 Moros 更强（内容嗅探 + 尺寸/像素预算），因为 Moros 的预算另由 `image-limits.ts` / `session/image-file.ts` / `loop/image-budget.ts` 负责，本模块只保留请求前语法校验。
  - **Grok API**：官方图像理解文档说明图片输入使用 base64 编码字符串或 URL，服务端声明支持 jpg/jpeg/png（不同模型版本支持集合可能不同）；客户端只负责把本地图片编码/组装进消息，格式合法性由请求边界或服务端把关。
  - **Codex**：CLI/Web/IDE 支持本地图片附件与粘贴图片（`codex -i` 等），在客户端组装为图片输入发送；Rust 侧会话/协议层持有图片附件与 MIME，请求构造时编码为协议要求的 data URL/base64，非法附件不会进入模型请求。
  - **Claude Code**：内容块按 `type` 区分文本/图片/工具块，官方错误文档（https://code.claude.com/docs/en/errors）要求事件/块类型与内容匹配；图片格式由 API 支持集合（PNG/JPEG/GIF/WebP）限制，客户端在发送前完成附件检查。
  - **ZCode**：官方配置文档（https://zcode.z.ai/en/docs/configuration）不含消息校验定义；运行时沿用 Node 侧 provider/附件检查，非法图片格式或损坏 base64 在进入请求前或上游 400 被拒。
- 结论：主流 harness 都在**进入模型请求前**做图片格式白名单与编码语法检查，失败直接拒绝（不重试、不自动修复）；部分产品（DeepSeek）进一步做实际字节/尺寸归一化，属于更上层附件管线。Moros 的既有契约是「只校验用户消息图片部件 + 四种 MIME + 严格标准 Base64 语法」，不嗅探图片内容，必须保持，否则 dummy base64 的测试与协议适配器行为会变。

**五问结论**

- 是否做复杂了？没有。两个函数：单个部件校验、消息列表遍历；不引入图片解码、魔数检测、尺寸/像素限制、自动修复/转码、URL/Data URL 解析。
- 有没有更好的实现方案？不用正则、不引 `base64`/`regex` 依赖：正则语义可用一次字节扫描精确实现（长度 `% 4 == 0`，前缀组全部 alphabet，最后 4 字节按无 padding / `==` / `=` 三种合法形态判断），零分配且保留“不校验未使用位/实际内容”的原语义。`ImageMediaType` 是强类型枚举，四种 MIME 白名单已在类型构造/serde 反序列化边界保证，`validate_image_part` 只需对 `CanonicalPart::Image` 的 `data` 做 Base64 校验。错误用轻量 `MessageValidationError`（`Display` 输出原 TS 文案 `Image data must be valid Base64`），不污染 `ProviderError`（TS 此处抛普通 `Error`，且校验在重试之外）。
- 最小代码？新增 `core/src/llm/messages.rs`、`core/tests/llm_messages.rs`，在 `core/src/llm/mod.rs` 增加 `pub mod messages;` 并 re-export `validate_image_part`、`validate_messages`、`MessageValidationError`；不改 `types.rs`；0 新依赖。
- 性能最好？线性 O(n) 单遍扫描，无分配、无解码、无正则；遇到第一个非法字符立即返回；非 user 消息和纯文本 user 消息直接跳过；纯文本部件零成本通过；错误路径不构造多余字符串（`Display` 为静态文案，枚举无数据）。
- 主流 agent harness 是否一致？**方向一致**：都在请求前做 MIME 白名单 + Base64 语法/格式校验，失败快速拒绝、不重试、不修复；Pi/DeepSeek SDK 的图片块同样包含 base64 data 与 MIME。**不对齐部分**：不引入 DeepSeek 式实际字节嗅探/归一化/像素预算（Moros 另有图片体积/数量预算模块，本模块不提前做）；不把 MIME 校验保留成运行时可触发分支（Rust `ImageMediaType` 在类型/反序列化边界已拒绝未知 MIME）；不支持 URL 图片/Data URL 前缀/URL-safe Base64/空白容错，因为原契约明确拒绝。
- 已知计划差异：
  - `ImageMediaType` 枚举使非法 MIME 无法进入 `CanonicalPart`：原 TS 的 `Unsupported image media type: ${mediaType}` 分支在 Rust 中变为 `CanonicalPart` 构造/JSON 反序列化时的类型错误，校验函数只可能返回 `InvalidBase64`；不保留不可达的错误变体。
  - `MessageValidationError::InvalidBase64` 实现 `Debug`/`Clone`/`PartialEq`/`Eq`/`Display`/`Error`，文案保持 `Image data must be valid Base64`；TS 抛普通 `Error`，Rust 用明确错误类型，未来 `LlmClient` 再决定是否包装成 `ProviderError`（保持非重试语义）。
  - 函数签名接收 `&CanonicalPart` / `&[CanonicalMessage]`（借用，不复制消息）；只校验 `CanonicalMessage::User { content: UserContent::Parts(parts) }` 下的图片部件。
  - Base64 校验与正则逐字符等价：空串合法、长度 4 的倍数、标准 alphabet、padding 仅末尾且形式正确；仍接受未使用位非零（如 `AB==`），不校验解码后字节/图片魔数。

**实现产出与验证结果**

- 新增 `core/src/llm/messages.rs`：`MessageValidationError::InvalidBase64`（`Display`/`Error`，文案保持 `Image data must be valid Base64`）、`validate_image_part(&CanonicalPart)`、`validate_messages(&[CanonicalMessage])`、私有 `is_valid_base64`（无依赖字节扫描，等价原正则）；`core/src/llm/mod.rs` 声明模块并导出三个公开项。
- 新增 `core/tests/llm_messages.rs`（4 个测试）：严格 Base64 合法/非法用例（含空串、四种 MIME、padding 形态、空白/URL-safe/非法字符、未使用位非零仍接受）；只校验图片部件与错误文案；跳过 system/assistant/tool/user 纯文本；按顺序遍历用户消息数组中的图片部件。
- 校验命令：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全部通过；workspace 测试总数 **246**（242 → 246，新增 4）。
- 踩坑/注意：不用 `base64` crate 解码校验，避免引入依赖、内存分配以及未使用位/内容语义偏差；`ImageMediaType` 枚举已在反序列化边界拒绝 `image/bmp` 等非法 MIME（`llm_types` 已有测试），故不再保留不可达的 `UnsupportedImageMediaType` 错误分支。

**下一步**：进入 `llm/sse`（SSE 流解析，继续依赖 `ProviderError` 与流取消语义）。

---

## 2026-12-19 · 阶段 2：`llm/sse`（`packages/core/src/llm/sse.ts` → `core/src/llm/sse.rs`）

**调研来源**

- 原实现：`packages/core/src/llm/sse.ts`（160 行）与 `packages/core/tests/sse.test.ts`（9 个测试）：
  - `parseSse(stream, { idleTimeoutMs?, signal? })` 是异步生成器，逐块读取 `Uint8Array`，用 `TextDecoder` 流式解码 UTF-8，首字符为 U+FEFF 时剥掉 BOM；按 `\r\n` / `\r` / `\n` 切行；行拆分跨 chunk 时拼接；chunk 末尾的 `\r` 在流未结束前延迟判定（等待下一块开头是否 `\n`）；空行派发事件；注释行（`:` 开头）忽略；`data` 多行用 `\n` 拼接；`event` 空串不写入结果；`id` 不因派发重置，但含 `\0` 的 `id` 被忽略；有 `data` 行（即使内容为空）才产出消息；只有 `event` 无 `data` 的块派发时清空 `event` 不产出；EOF 时把残留行按 `startsWith("data:")` / `startsWith("event:")` 处理后再派发尾事件（残留行不处理 `id`/注释/其他字段）。
  - `readNextChunk` 在每次等待下一块前检查 `signal.aborted`，立即抛 `Request aborted`；竞速读取、idle 超时、abort 信号。idle 超时（`idleTimeoutMs > 0`）抛 `ProviderError("Model stream idle timeout", undefined, undefined, true)`（可重试）并取消 reader；abort 取消 reader 并抛普通 `Error("Request aborted")`（`name = "AbortError"`）。超时/取消覆盖的是“等待下一块”的时间，消费者处理期间不计时。
  - 性能细节：原 TS 用 buffer + cursor + scanned 和全局正则避免超长单行跨块时 O(n²) 重扫；每块结束只搬运未消费尾部。
  - 调用点：四个协议适配器（anthropic-messages / chat-completions / responses / google-generative-ai）都以 `for await (const event of parseSse(stream, { idleTimeoutMs, signal }))` 消费；MCP HTTP transport 也复用 `parseSse(stream, { signal })`，跳过空 data 与 `[DONE]` 后按 JSON 解析。
- 主流 agent harness 调研：
  - **Codex**：`codex-rs/codex-client/src/sse.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/codex-client/src/sse.rs）用 `eventsource_stream` 转发原始 UTF-8 `data:` 帧，每次 `stream.next()` 外包 `tokio::time::timeout(idle_timeout, ...)`，超时发 `StreamError::Timeout`，EOF 未完成发 `stream closed before completion`，只做 SSE 传输层解码，协议 JSON 解析留给上层。
  - **Pi**：`packages/ai/src/utils/sse.ts`（https://raw.githubusercontent.com/badlogic/pi-mono/main/packages/ai/src/utils/sse.ts）手写 `SseDecoder`：持久化 `TextDecoder`、`pendingLine`、`skipLeadingLf`（chunk 末尾 CR 延迟到下一块判 LF）、`event`/`data` 状态；`push(bytes)` 只扫描新文本并返回本块完成的事件，`end()` flush 残留行与最后事件；每块只扫描一次，保证超长事件跨多块时线性耗时；`data` 多行 `\n` 拼接，支持 LF/CRLF/CR。
  - **DeepSeek Harness**：`dsh-timeout` / `dsh-llm-deepseek` 文档（npm `@x1a0f3n9/dsh-timeout`、`@harness-desktop/dsh-llm-deepseek`）使用 `idleWatchdog` 只对未完成的 provider read 计时，消费者思考时间不计时；`streamIdleTimeoutMs` 覆盖每次未完成读取（含首个 fetch），超时停止传输并抛 `TIMEOUT`，调用方 abort 抛 `ABORTED`；SSE 注释算传输活动（rearm watchdog）但不产出任何事件/日志。
  - **Claude Code**：官方错误/网络文档（https://code.claude.com/docs/en/errors）说明有 streaming idle watchdog、首字节期限、响应头到达后的 byte-level watchdog；流停顿时报错并重试，超时与连接中断语义分离；无公开核心源码。
  - **Grok Build**：公开的 `xai-grok-http` crate（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-http/src/lib.rs）负责共享 `reqwest::Client`、连接/请求超时、传输错误分类与重试；采样器侧流解析沿用标准 SSE 帧 + 上层协议类型，没有额外自定义事件语法。
  - **ZCode**：官方配置文档只暴露模型/供应商配置，没有公开核心源码；其流式接入依赖 OpenAI/Anthropic 兼容 SSE 协议与运行时超时/取消控制，没有与标准 SSE 不同的语义。
- 结论：主流实现共同点是**增量 UTF-8 解码 + 按行状态机 + CRLF/跨块处理 + EOF flush + 每次等待读取的 idle 超时/取消**；Codex 依赖 `eventsource-stream`，Pi 手写增量解码器达到线性耗时；DeepSeek/Claude Code 强调 idle 计时只覆盖等待读取且超时与取消可区分；没有项目在 SSE 层做 JSON 解析、自动修复或非标准容错。

**五问结论**

- 是否做复杂了？没有。只做原 `sse.ts` 的范围：字节流增量 UTF-8 解码、SSE 行/事件状态机、EOF 尾事件、按读取计时的 idle 超时与取消；不解析 JSON、不处理 `[DONE]`、不做协议状态机（留给适配器/调用方）。
- 有没有更好的实现方案？
  - Rust 不引入 `eventsource-stream`/`futures`/`async-stream`/`encoding_rs`：保持 0 新依赖。用 `SseStream<S: SseChunkSource>` 提供 `async fn next_message(&mut self) -> Result<Option<SseMessage>, ProviderError>`，保持拉取式流式消费、背压和提前退出；`SseChunkSource` 一个 `read_chunk(&mut self) -> impl Future<Output = Result<Option<Vec<u8>>, ProviderError>> + Send` 方法，既可接 `reqwest::Response`（为其实现该 trait，`Response::chunk()` 转 `Vec<u8>`），也可在测试中注入任意分块/延迟/挂起源。
  - 行拆分用增量 `pending_line: String` + `pending_cr: bool` 状态机，不做 buffer + 正则重扫；每字节只扫描一次，超长单行跨块线性；CR 在 chunk 末尾保留标志、下一块看是否以 LF 开头，精确复刻原延迟行为。
  - UTF-8 用小型流式解码器：仅在尾部有未完成多字节序列时暂存（最多 3 字节），合法块走 `Cow::Borrowed` 零拷贝；非法/截断用 `from_utf8_lossy` 生成 U+FFFD；仅首段非空输出剥一个开头 U+FEFF；`finish` 冲洗未完成字节。保留原 `TextDecoder` 的替换/流式语义。
  - 超时/取消用 `tokio::select!`（biased：先取消、再 idle、再 read），只在需要等待读取时启动定时器；取消预检查在创建 read future 之前；超时/取消后读取 future 被 drop、流标记结束，调用方 drop stream 时释放源（reqwest body 随 Response drop 关闭）。无 timer、无取消时走直接 `read_chunk().await` 快路径。
  - 错误保持契约文案：idle 超时 `ProviderError("Model stream idle timeout").with_retryable(true)`；取消 `ProviderError("Request aborted").with_retryable(false)`（原 TS 是普通 `Error` 且 name=AbortError；Rust 与 `retry.rs` 的中止错误保持同文案、不可重试，避免重试层误判）；源读取错误原样透传。
- 最小代码？新增 `core/src/llm/sse.rs`、`core/tests/llm_sse.rs`，在 `core/src/llm/mod.rs` 声明并导出 `SseChunkSource`、`SseMessage`、`SseOptions`、`SseStream`；不改 Cargo 依赖/特性。
- 性能最好？每字节单次扫描；合法 UTF-8 块零拷贝；行尾只在换行处 `push_str` 分段追加，复用 line/event/data 缓冲；不按行/按块重扫旧内容；无正则、无额外 channel/任务；无超时/取消时零定时器开销；事件 `data` 只在派发时 join 一次。
- 主流 agent harness 是否一致？**核心逻辑一致**：增量解码、按行切分、CRLF/CR/LF、EOF flush、按未完成读取计 idle 超时、取消优先区分；与 Pi 的增量解码器、Codex 的 timeout-per-next、DeepSeek/Claude Code 的 idle watchdog 语义对齐。**不对齐/保持 Moros 既有细节**：不引入 Codex 的 EOF 未完成错误（原 `parseSse` 正常 flush 尾事件，完成标记检查在适配器）；不引入 DeepSeek 注释 rearm 特殊扩展（原实现注释直接忽略但仍算收到 chunk，因此自然重置 read 计时）；保留 Moros 的 `id` 跨事件持久、含 NUL 忽略、EOF 残留只认 `data:`/`event:`、仅剥一个前导空格、`id:` 空值作为 `Some("")` 等细节；不支持非标准容错。
- 已知计划差异：
  - API 从 async generator 改为显式 `SseStream::new(source, options)` + `next_message().await`；一次性消费完可用循环收集，语义同为流式产出/`Ok(None)` 结束。
  - `SseOptions`：`idle_timeout_ms: u64`（0 表示不设超时，默认）、`cancel: Option<CancellationToken>`（对应 AbortSignal；调用方 clone token 触发取消）。
  - `SseChunkSource` 返回 `Vec<u8>` 而非 `Bytes`，避免新增直接依赖 `bytes`；`impl SseChunkSource for reqwest::Response` 内部做 `to_vec()` 一次复制；后续 `http.rs` 如需保留 `Bytes` 可再调整而不改 SSE 状态机。
  - `SseStream` 在超时/取消/源错误后进入结束态，后续 `next_message()` 返回 `Ok(None)`（对应 async generator throw 后终止）；源读取错误不额外改文案，错误重试分类由源/后续 HTTP 层决定。
  - 首块 BOM 处理以解码后首段非空文本开头 U+FEFF 为准；若流开头只有部分 BOM 字节会等到凑齐/最终 flush 再判定，与 `TextDecoder` 行为一致。
  - 未单独实现 reader.cancel 回调；超时/取消直接 drop 正在等待的 read future，并把 SseStream 标记结束（后续 drop/离开作用域释放 Response body）。

**实现产出与验证结果**

- 新增 `core/src/llm/sse.rs`：
  - `SseMessage { data, event, id }`、`SseOptions { idle_timeout_ms, cancel }`、`SseChunkSource`、`SseStream<S>`。
  - `SseStream::new(source, options)` + `async fn next_message() -> Result<Option<SseMessage>, ProviderError>`；支持 `reqwest::Response` 直接作为源（`Response::chunk()` 转 `Vec<u8>`，错误转 `ProviderError`）。
  - 增量 UTF-8 流式解码器：尾字节暂存（最多 3 字节）、合法块 `Cow::Borrowed` 零拷贝、非法/截断替换 U+FFFD、首段剥 BOM、`finish()` 冲洗未完成字节。
  - 行协议状态机：`pending_line` + `pending_cr` 延迟 CRLF 判定、多行 `data` 用 `\n` 拼接、注释忽略、`event` 空值省略并在派发后清空、`id` 跨事件保留且忽略含 `\0` 值、EOF 残留只认 `data:`/`event:` 并 flush 尾事件。
  - 超时/取消：`tokio::select!`（取消优先于 idle 超时优先于 read）只在等待读取时计时；idle 超时返回 `Model stream idle timeout`（retryable=true），取消返回 `Request aborted`（retryable=false）；源错误原样透传；错误后流进入结束态，后续 `next_message()` 返回 `Ok(None)`。
- 修改 `core/src/llm/mod.rs`：声明 `sse` 模块并导出 `SseChunkSource`、`SseMessage`、`SseOptions`、`SseStream`。
- 新增 `core/tests/llm_sse.rs`（18 个测试）：覆盖原 `sse.test.ts` 全部 9 个场景（多事件/块、CRLF/CR、跨块行、chunk 末尾 CR 等待 LF、多行 data + event/id、BOM+注释、仅 event 不产出、EOF 尾事件、单块 200 事件）；额外覆盖 id 持久/空 id/NUL 忽略、event 重置、只剥一个空格、空 data、字段无冒号、结尾残留 `id`/无冒号 `data` 忽略、UTF-8 多字节/BOM 跨块/非法字节/EOF 截断、空块、idle 超时文案与可重试标记、逐次读取重置超时且不计消费者耗时、预取消不调用源、读取中取消、源错误透传并终止流。
- 校验命令：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全部通过；workspace 测试总数 **264**（246 → 264，新增 18）。
- 踩坑/注意：
  - 公开 trait 用 `impl Future + Send` 声明避免 `async_fn_in_trait` 警告；实现处直接写 `async fn`，否则会触发 clippy `manual_async_fn`。
  - `ProviderError` 未实现 `PartialEq`，测试结束态用 `unwrap().is_none()` 而非 `assert_eq!(..., Ok(None))`。
  - 原 TS `buffer` 末尾 CR 延迟行为用 `pending_cr` 精确保留；chunk 末尾 CR 后没有新块时在 EOF 作为换行处理。
  - 自写 UTF-8 解码器避免引入 `encoding_rs`；`from_utf8_lossy` 处理非法/截断字节并保留 U+FFFD 替换语义。

**下一步**：进入 `llm/http`（HTTP transport、超时/取消、错误响应解析、与 SSE/协议适配器的衔接）。

---

## 2026-12-19 · 阶段 2：`llm/http`（`packages/core/src/llm/http.ts` → `core/src/llm/http.rs`）

**调研来源**

- 原实现：`packages/core/src/llm/http.ts`（126 行）与 `packages/core/tests/provider-error.test.ts`（3 个测试）：
  - 导出 `CLIENT_USER_AGENT = "moros/${VERSION}"`；`HttpTransportOptions { fetch?, env? }`，默认 `fetch` 为全局 fetch，默认 `env` 为 `process.env`。
  - `HttpTransport.withResponse(request, adapter, signal, consume)`：
    - 创建独立 `AbortController` + `setTimeout(..., request.timeoutMs ?? 120_000)`；把调用方 `signal` 与 timeout controller 用 `AbortSignal.any` 合成 `combinedSignal`，整体时限覆盖“请求头等待 + 响应流完整消费”。
    - 通过 adapter 取 `endpoint(baseUrl, request)`、`JSON.stringify(body(request))`、`headers(request)`；headers 中无 `user-agent`（大小写不敏感）时补 `moros/${VERSION}`。
    - 代理：`proxyMode === "direct"` 强制直连；否则显式 `httpProxy` 优先，其次原生 fetch 时读 `env.HTTPS_PROXY`；有代理时动态加载 `undici.ProxyAgent` 并用 undici fetch，finally 关闭 ProxyAgent；自定义 fetch 与代理组合直接抛 `Custom fetch implementations cannot be combined with httpProxy`。
    - POST 发送；`!response.ok`（非 2xx）时读 `response.text()`，经 `providerFailure(raw)` 解析后抛 `ProviderError(message, status, headers, undefined, errorType)`；`response.ok` 但 `!response.body` 抛 `ProviderError("Provider response has no body", undefined, undefined, true)`。
    - 成功时调用 `consume(response.body, combinedSignal)`；超时 controller 触发且调用方 signal 未触发时，catch 中统一改抛 `ProviderError("Provider request timed out", undefined, undefined, true)`（可重试）；其他错误（调用方取消、consume 自身错误、网络错误）原样抛出。
    - `providerFailure(raw)`：JSON 解析失败/非对象/无有效 message 时返回 `Provider request failed (${raw.length} bytes)`（`raw.length` 是 JS UTF-16 码元数，不是字节数）；优先取 `error` 对象作为 source，否则用顶层对象；`errorType = string(type) ?? string(code)`（仅非空字符串）；`message = string(message) ?? errorType`；message 截断前 1000 个 UTF-16 码元，errorType 截断前 200 个；`error` 为空对象时不回退到顶层字段。
  - 调用方：`client.ts` 把整个 `transport.withResponse(..., adapter.parse)` 放在 `withRetry` 里；超时/流空闲超时属于可重试错误，调用方取消需要立即中断并不重试。
  - 测试：402 保留 status/errorType/message；429 `error.type` 缺失回退 `error.code`；502 非 JSON 只保留字节数（`gateway failure` 15 字节）不产生 errorType。
- 主流 agent harness 调研：
  - **Codex**：`codex-rs/http-client`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/http-client/src/lib.rs）拆出独立 HTTP 层：`HttpClientBuilder`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/http-client/src/client_builder.rs）显式区分 `ProxyRouting::TransportDefault` 与 `ProxyRouting::Direct`（`builder.no_proxy()`），按 route/proxy 策略池化复用 client，只把 connect timeout 当连接建立上限；`transport.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/http-client/src/transport.rs）对非 2xx 先保存 status/headers/retry_after 再读诊断 body 并返回结构化 `TransportError::Http`，流式接口返回 `StreamResponse { status, headers, bytes }`，连接/超时/网络错误分开归类。
  - **Grok Build**：`xai-grok-http/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-http/src/lib.rs）明确注释 `reqwest::Client` 构建昂贵（约 95ms，加载 OS TLS roots），用 `OnceLock` 缓存共享 client，带 connect timeout、连接池/HTTP2 keepalive、代理/证书构建辅助，并把错误链分类为 Unreachable/Certificate/Interrupted/Permanent，方便上层重试。
  - **DeepSeek Harness**：`dsh-timeout` / `dsh-llm-deepseek` 文档（npm `@x1a0f3n9/dsh-timeout`、`@harness-desktop/dsh-llm-deepseek`）说明 `streamIdleTimeoutMs` 约束每次未完成 provider 读取（含初始 fetch），超时停止传输抛 `TIMEOUT`，调用方取消抛 `ABORTED`；HTTP/流共用同一个取消信号。
  - **Claude Code**：官方错误/网络文档（https://code.claude.com/docs/en/errors）区分整体请求超时、首字节期限、流空闲 watchdog 与连接中断，并按错误类型决定自动重试；说明完整请求时限和流空闲超时是两层独立保护，不宜混为一个。
  - **Pi**：provider 层用标准 `fetch` + `AbortSignal` 控制取消与超时，响应流交 `SseDecoder`，不额外造非标准 HTTP 协议；无独立 Rust HTTP transport 需要对比。
  - **ZCode**：官方配置文档只给供应商/模型配置，无公开核心源码；按 OpenAI/Anthropic 兼容 HTTP + SSE 工作，没有与标准 fetch/reqwest 不同的自定义传输语义。
- 结论：主流实现都把 HTTP 传输层职责收窄为「构造成请求 + 显式代理/超时/取消策略 + 非 2xx 结构化错误 + 把成功响应/字节流交给上层」；Grok/Codex 都强调缓存复用 `reqwest::Client`（TLS 初始化昂贵）和显式 proxy 路由；DeepSeek/Codex 都把超时/取消与业务错误区分，上层重试只针对可重试类别。

**五问结论**

- 是否做复杂了？没有。只移植 `http.ts` 的职责：POST 发送、UA 补默认、代理选择、与调用方取消合并的整体超时、非 2xx 错误体解析、无响应体状态保护、成功响应交给 consume 回调；不在 HTTP 层做协议 JSON 解析、重试循环、流解析或响应格式化。
- 有没有更好的实现方案？
  - `reqwest::Client` 缓存：按最终代理 URL（`Option<String>`，None 即直连）全局 `Mutex<HashMap<Option<String>, Client>>` 缓存复用，`Client::clone` 共享连接池；首次构建后不再每次支付 TLS roots 初始化成本（对齐 Grok Build/Codex 的共享 client 思路，也避免原 TS 每次有代理时新建 ProxyAgent 的开销）。
  - 显式代理策略：与 Codex `ProxyRouting` 一致，直连/无代理时调用 `ClientBuilder::no_proxy()` 关闭 reqwest 自动系统代理（防止 `HTTP_PROXY`/`ALL_PROXY` 等环境变量悄悄生效，偏离原 TS 只认 `HTTPS_PROXY` 的规则）；只有显式 `httpProxy` 或注入 env 的 `HTTPS_PROXY` 命中时才调用 `ClientBuilder::proxy(Proxy::all(url)?)`（reqwest 的 `.proxy()` 同时关闭自动系统代理）；重定向限制 20 跳对齐 fetch 默认上限。
  - 超时与取消：只用一个 `tokio::select!`（biased：调用方取消优先于 timeout 优先于 work）：work = 发送 + 非 2xx 解析 / consume(response, combined_token)；timeout 用固定 `tokio::time::sleep` 覆盖 headers + body 消费全程（默认 120_000ms，对应 TS 顶层 setTimeout）；调用方取消通过 `CancellationToken::child_token()` 生成 combined token 传给 consume，超时/取消分支同时取消 combined 并 drop work，分别返回 `Request aborted`（retryable=false）或 `Provider request timed out`（retryable=true）。reqwest client 不设自身 timeout/read_timeout，避免与整体 timeout 叠加产生双重语义。
  - 错误响应：读取 bytes 后 `String::from_utf8_lossy` + 去开头 U+FEFF（对齐 Fetch `response.text()` UTF-8 解码/BOM 行为），解析 `serde_json::Value` 对象；fallback 字节数按 `raw.encode_utf16().count()` 保持 JS `raw.length` 语义；message/errorType 按 UTF-16 码元截断（1000/200），不按 UTF-8 字节截断。
  - 无响应体：reqwest 的 `Response` 总是有 body 流，不能像 Fetch 直接判断 `response.body === null`；按 Fetch null-body 状态集合中属于 2xx 的 204/205 模拟 `Provider response has no body`（retryable=true）；304/1xx 本来在 `!ok` 分支先按 HTTP 错误处理，顺序与原实现一致。
  - 解耦协议适配器：本阶段 `protocol.rs`/adapter 尚未迁移，`with_response` 接收 `HttpRequestSpec { url, headers, body }`（由未来 adapter/client 构造），回调签名为 `FnOnce(reqwest::Response, CancellationToken) -> Future<Output = Result<T, ProviderError>>`，成功响应原样交给后续 SSE/适配器，不提前实现 `ProtocolAdapter`；后续 client 迁移时只多一层组装 spec。
- 最小代码？新增 `core/src/llm/http.rs`、`core/tests/llm_http.rs`，在 `core/src/llm/mod.rs` 声明并导出 `CLIENT_USER_AGENT`、`HttpRequestSpec`、`HttpTransport`、`HttpTransportOptions`；不改 `Cargo.toml`/依赖。
- 性能最好？Client 按代理配置缓存复用连接池；无超时快速分支仍有一次固定 `sleep` 与 select（整体时限必须覆盖全流程，无法省）；响应错误体只在非 2xx 读取并截断解析；成功路径不复制响应体，直接把 reqwest::Response 交给 SSE/consume；HeaderMap/body 移动不克隆；请求体已是序列化好的 String 直接交给 reqwest。
- 主流 agent harness 是否一致？**方向一致**：显式代理路由（Codex builder 区分 Direct/TransportDefault，代码结构与 Grok/Codex 同思路）、共享/缓存 reqwest client、超时与取消区分（DeepSeek TIMEOUT/ABORTED、Claude Code 请求超时 vs 流 watchdog）、非 2xx 保留 status/headers + 解析错误体（Codex transport 保留 status/headers/body/retry_after）。**不对齐/Moros 既有契约**：不引入 Codex 的 route-aware client pool/重定向追踪/字节上限/策略引擎（Moros 目前配置只有 direct/system/manual 三态和显式 httpProxy/HTTPS_PROXY）；错误响应体解析沿用 Moros 原有 `error.type`/`code`/`message` + UTF-16 截断 1000/200 的文案规则，不改用 Codex 的 `TransportError::Http` 枚举；不解析 `retry-after` 到 HTTP 层（`ProviderError.headers` 已保存 headers，后续 retry 层从 headers 读取）；不把空闲流超时合并进总超时（`llm/sse` 的 `idle_timeout_ms` 独立，对应 Claude Code 两层 watchdog 分离）。
- 已知计划差异：
  - 不迁移 TS 的自定义 `fetch` 注入选项（`HttpTransportOptions.fetch`）及 `Custom fetch implementations cannot be combined with httpProxy` 分支：Rust 端没有 JS fetch/fetch 函数替换点，测试用本地 `std::net::TcpListener` 起真实 HTTP 服务验证请求/响应/超时/代理，保持生产行为；`HttpTransportOptions` 只保留 `env: Option<HashMap<String, String>>`（`None` 读进程环境，`Some` 完全替代进程环境）。
  - 请求 spec 与协议适配器解耦：`with_response(request, spec, cancel, consume)` 而非 `with_response(request, adapter, signal, consume)`；`request` 只用来读取 `timeout_ms`/`proxy_mode`/`http_proxy`；`spec.url/headers/body` 由未来 adapter/client 组装；`consume` 直接接收 `reqwest::Response` 与 combined `CancellationToken`（而非 `ReadableStream`/`AbortSignal`）。
  - 取消错误从 TS 普通 `Error("Request aborted")` 统一成 `ProviderError("Request aborted").with_retryable(false)`；超时错误文案 `Provider request timed out` 与 `retryable=true` 保持一致，`status`/`headers`/`errorType` 均为 None。
  - reqwest 网络/发送/客户端构建错误映射为 `ProviderError::new(error.to_string())`（status/headers/retryable 未设，按 `is_retryable` 规则默认视为可重试）；文案来自 reqwest 而非 Node fetch 的 `fetch failed` 等，具体底层错误文本属于平台差异。
  - 响应错误体若以 UTF-8 BOM 开头先剥一次（Fetch text 行为）；`truncate_utf16` 在截断位置恰好切开代理对时用 `String::from_utf16_lossy` 生成 U+FFFD（Rust String 不能保存孤立代理项，JS slice 会留下孤立代理项的最坏边界差异）。
  - 204/205 及非 2xx 判定基于 HTTP status：204/205 返回 `Provider response has no body`（retryable=true, status=None）；其他非 2xx 返回带 status/headers 的 `ProviderError`（retryable=None，由 status 推导是否可重试）。
  - 代理 Client 全局缓存（而非 TS 每请求 ProxyAgent + finally close）；无代理时 `no_proxy()` 屏蔽进程环境自动代理，只有显式 `httpProxy` 或 env `HTTPS_PROXY` 才走代理；重定向上限设 20 跳对齐 fetch 默认。

**产出**

- 新增 `core/src/llm/http.rs`：
  - `CLIENT_USER_AGENT = "moros/{VERSION}"`。
  - `HttpTransportOptions { env: Option<HashMap<String, String>> }`、`HttpRequestSpec { url, headers, body }`、`HttpTransport::new(options)` + `Default`。
  - `HttpTransport::with_response<T, F, Fut>(request, spec, cancel, consume)`：补默认 UA（大小写不敏感检测，显式 UA 保留）；`ProxyMode::Direct` 忽略显式 `httpProxy` 与 env；否则显式 `httpProxy` 优先于 `env.HTTPS_PROXY`（`env=None` 读进程环境）；全局 `OnceLock<Mutex<HashMap<Option<String>, Client>>>` 按代理 URL 缓存 `reqwest::Client`，无代理用 `no_proxy()`、有代理用 `Proxy::all(url)`、重定向上限 20；`tokio::select! biased` 统一整体超时（默认 120s，`Provider request timed out`，retryable=true）与调用方取消（`Request aborted`，retryable=false），并将 child `CancellationToken` 传给 consume；非 2xx 读 body（UTF-8 lossy + 去首 BOM）→ `provider_failure` 解析，保留 status/headers/errorType/message；204/205 返回 `Provider response has no body`（retryable=true）；成功响应原样交给 consume；consume 错误透传。
  - 私有 `provider_failure`：嵌套 `error` 对象优先、空嵌套不回退顶层；`type` 优先于 `code`（非空字符串）；`message` 缺失回退 errorType；message 按 UTF-16 码元截断 1000、errorType 截断 200；fallback 长度按 UTF-16 码元数并输出 `Provider request failed (N bytes)`。
  - 5 个模块内单元测试：嵌套/顶层/空 erro、UTF-16 计数与截断（含 emoji 代理对切开变 U+FFFD）、UA 版本文案。
- 新增 `core/tests/llm_http.rs`（10 个测试）：POST/JSON/默认 UA 与自定义头/响应交给 consume；显式 UA 保留；402/429/502 三种 provider error 映射（原 TS `provider-error.test.ts` 三场景）；204/205 无 body；consume 错误透传；等待响应头整体超时；消费响应体整体超时；预取消与请求中取消；Direct 忽略显式/env 代理；显式代理、env `HTTPS_PROXY`、显式优先于 env 的路由验证（本地 `TcpListener` 模拟源站/代理）。
- 修改 `core/src/llm/mod.rs`：声明 `http` 模块并导出 `CLIENT_USER_AGENT`、`HttpRequestSpec`、`HttpTransport`、`HttpTransportOptions`；不新增依赖。
- 校验：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿，测试总数 **279**（原 264 + 5 单元 + 10 集成）。

**踩坑**

- `tokio::pin!` + `select!`：`work` 异步块若直接使用 `combined` 会和 select 分支的 `combined.cancel()` 产生捕获/借用冲突；解法是提前 `let signal = combined.clone()` 给 work，`work` 用 `async move` 捕获 `url/headers/body/consume/signal`，select 分支只操作外层 `combined`。
- `ProviderError` 无 `PartialEq`，测试继续用字段逐项断言；`reqwest::Response::bytes` 错误与 `Client::build`/`Proxy::all` 错误统一经 `map_request_error` 转 `ProviderError`。
- 本地模拟测试注意 `Content-Length: 0` 与 204/205 无正文差异；测试用 `TcpListener` 手动解析请求并按 Content-Length 截断 body，不引入额外依赖或网络。
- 全局 Client 缓存按 `Option<String>` 代理 URL 做 key，避免多次 TLS 初始化；测试中多个本地代理端口各占一个缓存项，不影响隔离性。
- 保持原 TS UTF-16 长度/截断语义时不能直接用 Rust `chars().count()`/`chars().take()`（emoji 会差 2 倍）；用 `encode_utf16` + `from_utf16_lossy`。
- `reqwest` 自动系统代理必须用 `no_proxy()` 显式关闭，否则进程里的 `HTTP_PROXY`/`ALL_PROXY` 可能生效；`.proxy(...)` 本身会关闭自动匹配，无需再调 `no_proxy()`。

**下一步**：进入 `llm/client`（`complete`/`stream` 编排、重试与 SSE/HTTP 衔接），之后迁移协议适配器（`shared`、`chat-completions`、`anthropic-messages`、`responses`、`google-generative-ai`）。

---

## 2026-12-19 · 阶段 2：`llm/protocol` + `adapter/shared` + `adapter/chat-completions`

> 排序说明：`llm/client` 默认注册表依赖四个协议适配器；先把适配器按依赖顺序落地（`ProtocolAdapter` 接口 + `shared` 公共函数 + Chat Completions），四个适配器完成后再做 `llm/client` 装配，避免出现一个暂时没有可用适配器的半成品客户端。

**调研来源**

- 原实现：
  - `packages/core/src/llm/protocol.ts`（16 行）：`ProtocolAdapter { id, endpoint, headers, body, parse(stream, request, onText, signal, onReasoning) }`。
  - `packages/core/src/llm/adapter/shared.ts`：`streamHeaders`（复制 request.headers 后强制 `content-type: application/json`、`accept: text/event-stream`）、`numberAt`（有限数值否则 0）、`mergeUsage`（后到非零值覆盖 input/output，缓存字段沿用已有）、`parseToolCall`（空 json 用 `{}`，否则 `parseJsonObject`，错误文案 `Malformed arguments for tool ${name}`）。
  - `packages/core/src/llm/adapter/chat-completions.ts`（161 行）：endpoint 尾斜杠归一/`/v1`/`/chat/completions` 拼接；headers 加 Bearer（仅 apiKey 非空）；body 同时发 `max_completion_tokens` 与 `max_tokens`、`stream: true`、`stream_options.include_usage: true`、tools 转 `{type:"function",function:{name,description,parameters}}`、`reasoning_effort` 把 `minimal→low`、`max→xhigh`、`off` 省略；messages 转换 system/tool/assistant（无文本时 content:null，tool_calls 里 arguments JSON 字符串）/user（字符串或 text/image_url data URL）；parse 用 `parseSse`，`[DONE]` 或 `finish_reason` 视为完整结束，否则抛可重试 `Chat Completions stream ended before a completion marker`；处理 `reasoning_content`/`reasoning`/`reasoning_text`、正文、tool_calls 增量、usage 合并、stopReason 映射。
  - `packages/core/tests/llm-stream.test.ts` 中 Chat Completions 断言：body 同时有 `max_tokens`、`max_completion_tokens`、`stream_options.include_usage`；`xhigh`/`max` 映射为 `reasoning_effort: "xhigh"`。
- 主流 harness 调研：
  - **Pi agent**（仓库已迁移到 https://github.com/earendil-works/pi，`packages/ai/src/api/openai-completions.ts`，https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/src/api/openai-completions.ts）：
    - 用 OpenAI SDK 流式循环，但流处理逻辑可独立借鉴：`reasoning_content` / `reasoning` 等字段按「第一个非空字段」取值，避免某些网关同时返回多个推理字段时重复（注释点名 chutes.ai），且推理在正文前处理（LiteLLM 会把两者放同一 delta）。
    - tool call 块按 index 建 Map（同时有 id 兜底映射），**id/name 只在为空时设置**，后续 delta 只追加 `function.arguments`；参数用增量 JSON 解析器。`choice.usage` 兜底（Moonshot 把 usage 放 choice 内）也兼容。
    - usage 解析：cacheRead 依次识别 `prompt_tokens_details.cached_tokens`、`prompt_cache_hit_tokens`、顶层 `cached_tokens`；cacheWrite 识别 `prompt_tokens_details.cache_write_tokens`（注释说明 OpenAI/OpenRouter/DeepSeek/Kimi 差异）。注意 Pi 会把 cache 从 input 中扣掉归一化；Moros 的 `ModelUsage.inputTokens` 契约是原始 `prompt_tokens` + 单独 cache 字段，不能照搬扣减，只吸收字段兼容性。
    - `mapStopReason`：`stop`/`end`→stop；`length`→length；`tool_calls`/`function_call`→toolUse；`content_filter`、`network_error`、未知值→error 并带 `Provider finish_reason: <reason>`；如果期望 finish_reason 但流结束没有，抛错（`Stream ended without finish_reason`）。空流/缺失完成标记不静默当成功。
  - **Grok Build**（`xai-grok-sampler/src/stream/chat_completions.rs`，https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-sampler/src/stream/chat_completions.rs 与 `src/stream/mod.rs`）：纯函数流变换，不碰 I/O；tool_call 累加用 `BTreeMap<u32, (id, name, args)>`，**按 index 排序**而非到达顺序；id/name 遇到非空直接赋值不拼接，arguments 追加；如果存在 tool_calls 会把 finish_reason 强制覆盖为 ToolCalls（含 length，并打警告）；文本/推理分别累积并同步推增量事件；usage 后到覆盖（累计值）；同时有传输层 idle timeout 和「只有空 delta keepalive 无真实进度」的第二层 progress watchdog。Grok 对“流正常 EOF 但无 finish_reason”会当完成，这点不如 Pi 严格，Moros 保留严格完成标记保护截断。
  - **Codex**（`codex-rs/codex-api/src/sse/responses.rs`，https://raw.githubusercontent.com/openai/codex/main/codex-rs/codex-api/src/sse/responses.rs）：Responses 协议用类型化事件枚举（`response.output_text.delta`、`response.reasoning_*`、`response.output_item.done`、`response.completed`/`failed`/`incomplete`），工具调用增量按 item_id/call_id 定位，终态缺失或 error 事件不静默成功；诊断字段缺失不影响主流程。没有 Chat Completions 适配器，但“终态事件 + 错误事件 + 未知字段宽容”的严格性可作跨协议参照。
  - **Claude Code**：只讲 Anthropic Messages 协议（官方文档 https://code.claude.com/docs/en/errors 说明流截断/超时/watchdog 与重试），不实现 Chat Completions；流必须有 `message_stop` 等显式终态，截断按可重试错误处理，与 Pi/Grok 的终态检查方向一致。
  - **DeepSeek Harness**：DeepSeek API 兼容 OpenAI Chat Completions（官方文档 https://api-docs.deepseek.com/zh-cn/guides/vision/ 等），推理字段为 `reasoning_content`，缓存字段为 `prompt_cache_hit_tokens`/`prompt_cache_miss_tokens`；dsh-timeout 文档（https://www.npmjs.com/package/@x1a0f3n9/dsh-timeout）约束每次未完成读取且区分 TIMEOUT/ABORTED。Moros 原有 `reasoning_content` 与缓存 hit/miss 已覆盖 DeepSeek，本次继续保留并补充 OpenRouter/Kimi 字段。
  - **ZCode**：配置文档（https://zcode.z.ai/en/docs/configuration）只配置 OpenAI/Anthropic 兼容供应商，无公开核心源码；默认按 OpenAI Chat Completions 兼容流处理，没有额外自定义流语义。

**五问结论**

- 是否做复杂了？没有。这个功能只做 Chat Completions 协议转换：端点/请求头/请求体生成，以及 SSE 事件 -> 规范 `ModelResponse` + 增量回调；重试、HTTP、SSE 字节解码、工具执行全部留在现有分层。`protocol.rs` 只是 5 个方法和回调容器，`shared.rs` 只放 5 个会被四个适配器复用的纯函数。
- 有没有更好的实现方案？
  - `ProtocolAdapter` trait 用原生 RPITIT：`fn parse<'a, S>(&'a self, source: S, request: &'a ModelRequest, callbacks: StreamCallbacks<'a>, cancel: Option<&'a CancellationToken>) -> impl Future<Output = Result<ModelResponse, ProviderError>> + Send + 'a where S: SseChunkSource + Send + 'a`。不做 `#[async_trait]`、不装箱 Future；`source` 泛型直接复用 `llm/sse` 的 `SseStream`（对 `reqwest::Response` 已实现 `SseChunkSource`）。
  - `StreamCallbacks<'a>` 借用调用方的 `Option<&'a mut (dyn FnMut(&str) + Send)>`，`text()/reasoning()` 只在非空增量时调用，不分配字符串/不克隆回调；默认 `Default::default()` 不传回调。
  - `headers()` 返回 `Result<HeaderMap, ProviderError>`：Rust 端必须显式校验请求头名称/值；非法头返回非可重试 `ProviderError("Invalid request header ...")`，不 panic、不静默丢弃（TS `new Headers` 会抛 TypeError，这里统一成 ProviderError 方便重试层判断）。
  - 工具调用累积用 `BTreeMap<u32, ToolAccumulator>`：按 `index` 排序输出，乱序到达也稳定（对齐 Grok），且比 TS `Map` 插入顺序更符合协议语义。
  - 回调容器和解析状态全在栈上/局部 String，只有最终响应和必要增量字符串分配；无事件级 `Value` 克隆，JSON 对象只读借用。
- 最小代码？新增 `core/src/llm/protocol.rs`、`core/src/llm/adapter/{mod,shared,chat_completions}.rs`、`core/tests/llm_chat_completions.rs`；`core/src/llm/mod.rs` 声明并导出；不新增依赖（复用 serde_json/reqwest/tokio-util）。
- 性能最好？SSE 解析复用 `llm/sse` 增量 UTF-8/行状态机；事件 JSON 每次只 parse 一次并借用 `JsonObject`；文本/推理用 `String::push_str` 线性累积；tool_calls 用 BTreeMap（通常 0–3 个工具，开销可忽略）保证有序；回调仅在有非空内容时调用；无 async trait 装箱；不需要复制完整 `ModelRequest`。
- 主流 agent harness 是否一致？**核心一致**：增量文本/推理回调分离、工具调用按 index/id 聚合、arguments 分片拼接、usage 合并、显式完成标记校验、JSON/工具参数错误不可重试。**独立判断后按 Pi/Grok 对齐，并有意修正原 Moros TS 的不足**：
  1. **推理字段选择按 Pi**：从 `reasoning_content`、`reasoning`、`reasoning_text` 取「第一个非空字符串」，而不是 JS `??`（原实现遇到 `reasoning_content: ""` 会停住丢掉后面的 `reasoning`；同时 Pi 的 first-non-empty 可避免多字段同值时重复）。只有非空增量才拼入 reasoning 并回调。
  2. **tool call id/name 按 Pi/Grok**：只在第一次出现/为空时设置（非空才覆盖），不再像原 TS `tool.id += ...`、`tool.name += ...` 那样重复拼接——很多兼容网关会在每个 delta 重复 id/name，追加会得到 `call_1call_1`、`bashbash`；arguments 才允许分片追加。同时跳过非对象 tool_call 项，避免造出空工具。
  3. **finish_reason 按 Pi**：`stop`/`end`→`end_turn`；`length`→`max_tokens`；`tool_calls`/`function_call`→`tool_use`；`content_filter`→不可重试 `ProviderError("Provider finish_reason: content_filter")`；`network_error`→可重试 `ProviderError("Provider finish_reason: network_error")`；其他未知值→不可重试 `ProviderError("Provider finish_reason: <value>")`。不再把 `content_filter`/未知值误当正常 `end_turn`。解析结束后若存在工具调用且 stopReason 仍为 `end_turn`，修正为 `tool_use`（对齐 Grok；保留 `length`→`max_tokens` 的截断信号，避免把被截断当成完整工具调用）。
  4. **usage 按 Pi 补充兼容字段**：cacheRead 依次看 `prompt_tokens_details.cached_tokens` → `prompt_cache_hit_tokens` → 顶层 `cached_tokens`；cacheWrite 依次看 `prompt_tokens_details.cache_write_tokens` → `prompt_cache_miss_tokens`；保留原 Moros 合并规则（后到非零 input/output 覆盖，cache 可选字段沿用旧值）和 `inputTokens = prompt_tokens` 的原始口径，不照搬 Pi 的 input 扣减（会破坏 Moros 现有用量/费用语义）。
  5. **流结束严格性保留并采用 Pi 方向**：必须收到 `[DONE]` 或 `finish_reason`，否则可重试 `Chat Completions stream ended before a completion marker`；不像 Grok 对无 finish_reason 的干净 EOF 静默成功（无法区分上游截断与正常关闭，Claude Code/Pi 都是严格终态）。`[DONE]` 后立即停止消费（与原 TS 一致）。
  6. **保留原 Moros 兼容设计（不放宽也不改成 Pi 的兼容表）**：同时发送 `max_tokens` 与 `max_completion_tokens`（Moros 没有按模型维护 `maxTokensField` 的 compat 表，双字段兼容新旧网关且已有测试钉死）；`reasoning_effort` 保留 `minimal→low`、`max→xhigh`、`off` 省略；`stream_options.include_usage: true`；headers 支持保留请求自带头并强制 content-type/accept；endpoint 自动补 `/v1` 与 `/chat/completions`（Pi 依赖 SDK baseURL 规则，不适合 Moros 用户的裸 baseUrl）。
  7. **不搬 Pi 的额外兼容能力**：per-model `compat` 探测、developer role、prompt_cache_key/retention、OpenRouter native finish reason、`partial-json` 实时 UI 快照、grammar tools、reasoning_details 回放等属于后续更上层的特性，Moros 当前 `ModelRequest`/`ModelResponse` 契约没有对应字段，本次不引入。
- 已知差异/边界：
  - 空流或只有空 delta 的流：无 `[DONE]`/finish_reason 时返回可重试完成标记错误；`[DONE]` 直接结束返回空文本 `end_turn`（与原 TS 一致）。
  - `usage` 数值经 `number_at` 取有限数，再非负转 `u64`（TS 是 number；Token 计数不会出现小数/负数，极端超范围做饱和处理）。
  - `reasoning` 字段从 JSON 读取顺序与 TS 一致；`reasoning` 全空时最终 `ModelResponse.reasoning = None`（序列化省略，同原 TS `reasoningText.length > 0` 才带字段）。
  - 工具参数累积为空串时按 `{}` 解析；非法 JSON 返回 `parse_json_object` 的不可重试 `Malformed arguments for tool <name>`（同原 TS 文案）。
  - 事件 `data` 不是 JSON 对象返回不可重试 `Chat Completions stream contained invalid JSON`（同原 TS）。
  - `ProtocolAdapter::parse` 的取消令牌与空闲超时透传给 `SseStream`（`streamIdleTimeoutSec > 0` 转毫秒，`cancel` 克隆进 `SseOptions`），取消返回 `Request aborted` 不可重试；不额外处理 HTTP 整体超时（由 `llm/http` 负责）。
  - `tool_calls` 中非对象项跳过（原 TS `asRecord` 会当空对象并可能造空工具，这里修正为忽略畸形项）；对象缺失 `index`/非有限按 0（同 `numberAt` 语义）。
  - 请求头非法（名称或值无法转 `HeaderMap`）返回不可重试 ProviderError；`authorization`/`x-api-key` 值含非法字符同样处理。

**产出**

- 新增 `core/src/llm/protocol.rs`：
  - `StreamCallbacks<'a>`：`on_text` / `on_reasoning` 两个可选 `&mut (dyn FnMut(&str) + Send)`，带 `text()` / `reasoning()` 调用辅助，`Default` 可直接不传回调。
  - `ProtocolAdapter: Send + Sync`：`id`、`endpoint`、`headers -> Result<HeaderMap, ProviderError>`、`body -> JsonObject`、`parse<'a, S: SseChunkSource + Send + 'a>(&'a self, source, request, callbacks, cancel) -> impl Future<Output = Result<ModelResponse, ProviderError>> + Send + 'a`；用 RPITIT 避免 `async_trait` 装箱。
- 新增 `core/src/llm/adapter/shared.rs`：
  - `stream_headers`（复制自定义头、非法名称/值转不可重试 `Invalid request header ...`、强制 content-type/accept）、`insert_header`；
  - `number_at`（有限数值否则 0）、`count_at`（非负计数转 u64、负数 0、超大饱和）；
  - `merge_usage`（后到非零 input/output 覆盖，缓存字段 Some 覆盖）；
  - `parse_tool_call`（空串按 `{}`，错误文案 `Malformed arguments for tool <name>`）；
  - `image_media_type_mime`、`serialize_json_object`。
- 新增 `core/src/llm/adapter/chat_completions.rs`：
  - `ChatCompletionsAdapter` 单例与 `CHAT_COMPLETIONS_ADAPTER` 常量。
  - endpoint 末尾斜杠归一、`/chat/completions` 去重、`/v1` 补全、裸地址补 `/v1/chat/completions`。
  - headers 在 `stream_headers` 上仅 apiKey 非空时加 `Authorization: Bearer ...`（非法值非可重试错误）。
  - body 按原契约：model、`max_completion_tokens` + `max_tokens` 双写、messages 转换（system/user 文本与 parts（text、image_url data URL）/assistant（空文本 content:null、tool_calls arguments 字符串）/tool）、`stream: true`、`stream_options.include_usage: true`、tools（非空才发）、reasoning_effort（minimal→low、low→low、medium、high、xhigh、max→xhigh、off 省略）。
  - parse：用 `SseStream`（idle timeout 由 `streamIdleTimeoutSec * 1000`、cancel 透传）；处理 `[DONE]` 与 finish_reason 完成标记；按 Pi 取第一个非空推理字段 `reasoning_content`/`reasoning`/`reasoning_text` 并回调；正文非空增量回调；tool_calls 用 `BTreeMap<u32, ToolAccumulator>` 按 index 有序聚合，id/name 仅在为空时设置、arguments 追加（不再重复拼接 id/name）；usage 合并 + 缓存字段兼容（`prompt_tokens_details.cached_tokens` / `prompt_cache_hit_tokens` / 顶层 `cached_tokens`，`prompt_tokens_details.cache_write_tokens` / `prompt_cache_miss_tokens`）；finish_reason 按 Pi 映射，`content_filter`/未知值不可重试错误、`network_error` 可重试错误；有工具调用且结束原因仍为 `end_turn` 时提升为 `tool_use`，但保留 `length`→`max_tokens`；缺少 `[DONE]` 且无 finish_reason 抛可重试 `Chat Completions stream ended before a completion marker`；畸形参数/非 JSON 事件沿用不可重试错误。
- 修改 `core/src/llm/adapter/mod.rs`、`core/src/llm/mod.rs`：声明 `adapter`、`protocol` 模块并导出 `ChatCompletionsAdapter`、`CHAT_COMPLETIONS_ADAPTER`、`ProtocolAdapter`、`StreamCallbacks`。
- 新增 `core/tests/llm_chat_completions.rs`（12 个测试）：请求体与多类消息/工具转换、空 assistant content/空 tools 省略、reasoning_effort 全枚举映射与 endpoint 变体、headers 默认值/鉴权/自定义覆盖/非法头、正文+推理+usage+回调、usage 合并与 DeepSeek/Kimi/OpenRouter 缓存字段、tool_calls 按 index 排序与去重 id/name、空参数与畸形工具参数/非 JSON 事件拒绝、finish_reason 映射与完成标记严格校验、过滤/未知/网络错误 finish_reason、工具调用结束原因提升与 length 保留、预取消取消令牌、与 `HttpTransport` + `reqwest::Response` 真实 HTTP/SSE 端到端集成。
- 校验：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿，测试总数 **291**（原 279 + 12 集成）。

**踩坑**

- `ProtocolAdapter::parse` 使用泛型 `S: SseChunkSource + Send + 'a` + RPITIT，实现处写 `async fn`；clippy 允许这种搭配，避免 `async_fn_in_trait` 与 `manual_async_fn` 双 lint。回调借用 `&mut dyn FnMut + Send`，闭包捕获局部 Vec 时需确保 `Send`（测试里用普通 `&mut Vec<String>` 即可）。
- `StreamCallbacks` 手动实现 `Default` 被 clippy 判 `derivable_impls`，改为 `#[derive(Default)]`；`(cond).then(|| ...)` 被要求 `then_some`。
- `HttpTransport::with_response` 的消费闭包内若 `async move` 直接引用外层 `&request`，会把 `request` 整体 move 导致借用冲突；先把 `let request_ref = &request;` 再在 `async move` 中捕获 `request_ref`（Copy 引用），同样地需显式捕获 `&mut texts` 而非 move。
- 测试中 `finish_reason` 严格性/工具提升逻辑：不能把 `length` 无条件覆盖成 `tool_use`，否则会丢失截断信号；最终规则是仅 `EndTurn` 提升为 `ToolUse`，`MaxTokens` 保持。
- 复用 `HttpTransport` 的全局 client 缓存时，本地测试服务器端需按 Content-Length 读完请求再回 SSE，避免响应过早导致客户端 send 未完成；测试里手写了一个最小 HTTP 请求读取循环。
- 保持 `ModelUsage.input_tokens = prompt_tokens` 而不按 Pi 的扣减口径，避免破坏原 Moros 成本/用量语义；只吸收 Pi 对缓存字段的多供应商别名识别。

**下一步**：继续 Anthropic Messages 协议适配器（`llm/adapter/anthropic-messages`），按同样的独立对齐方式调研 Pi/Grok/Codex/Claude Code/DeepSeek/ZCode 后实现，之后 `responses`、`google-generative-ai`，最后装配 `llm/client`。

---

## 2026-12-19 · 阶段 2：`llm/adapter/anthropic-messages`（`packages/core/src/llm/adapter/anthropic-messages.ts` → `core/src/llm/adapter/anthropic_messages.rs`）

**调研来源**

- 原实现 `packages/core/src/llm/adapter/anthropic-messages.ts`（179 行）：
  - endpoint：尾斜杠归一，`/v1` 结尾补 `/messages`，否则补 `/v1/messages`；headers：`streamHeaders` + 强制 `x-api-key: request.apiKey`、`anthropic-version: 2023-06-01`。
  - body：所有 system 消息内容用 `\n\n` 合并为顶层 `system`（非空才发，注释说明压缩摘要可能是后插入的第二条 system）；其余消息按 role 转换（tool→user 单 tool_result block；assistant→text block（非空 content）+ 每个 tool_use block input=arguments；user 字符串包成 `[{type:"text",text}]`，parts 转 text/image base64 block）；tools→`{name,description,input_schema}`；reasoningEffort 非 off 时 `thinking: {type:"enabled",budget_tokens: reasoningBudget(effort,maxTokens)}`，预算比例 `minimal 0.05 / low 0.1 / medium 0.2 / high 0.35 / xhigh 0.45 / max 0.5`，`Math.floor` 后夹在 `[1024, maxTokens-1]`。
  - parse：按 SSE `event.event` 名分发；`message_start` 解析 `message.usage`（`inputTokens = input_tokens + cache_read_input_tokens + cache_creation_input_tokens`，`outputTokens = output_tokens`，cache 字段 >0 才带）；`content_block_start` 遇到 `tool_use` 按 `index` 存 `{id,name,json:""}`；`content_block_delta` 处理 `thinking_delta`（非空才拼/回调）、`text_delta`（直接拼/回调）、`input_json_delta`（按 index 追加到对应工具）；`message_delta` 更新 `stop_reason`（`tool_use`→tool_use、`max_tokens`→max_tokens、其余→end_turn）并 `mergeUsage`；`message_stop` 标记 completed；`error` 事件抛 `ProviderError(error.message ?? "Anthropic stream error", undefined, undefined, undefined, error.type)`；流结束未 completed 抛可重试 `Anthropic stream ended before message_stop`；工具参数最后经 `parseToolCall`。
  - `packages/core/tests/llm-stream.test.ts` 相关断言：`xhigh` 预算 `>=1024`；`minimal` + `maxTokens=1500` 夹到 1024；流缺 `message_stop` 可重试；带 `message_stop` 正常返回文本 `done`。
- 主流 harness 调研：
  - **Pi**（`packages/ai/src/api/anthropic-messages.ts`，https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/src/api/anthropic-messages.ts）：
    - 事件以 data 解析后的 `event.type` 分发（不是只依赖 SSE `event:` 名）；`message_start` 记录 id/model/usage；`content_block_start` 对 text/thinking/tool_use 建内容块，thinking 带 `thinkingSignature`，redacted_thinking 存 opaque data；`content_block_delta` 处理 text_delta/thinking_delta/input_json_delta/signature_delta，signature 累积到 thinking 块；`content_block_stop` 关闭块，toolCall arguments 用增量 JSON 流收尾。
    - tool_result 把**连续多个** toolResult 合并成同一条 user 消息的多个 `tool_result` blocks（注释点名 z.ai Anthropic endpoint 需要）；assistant 的空内容块组合会被丢弃（不发送空 assistant 消息）；纯文本 user 可直接发 string（无图时）。
    - `message_start` 与 `message_delta` 的 usage 字段逐个更新（delta 仅带 output_tokens 时保留 start 的 input）；`message_delta` 仅在 `stop_reason` 存在时更新；stop reason 映射：`end_turn`/`pause_turn`/`stop_sequence`→stop，`max_tokens`→length，`tool_use`→toolUse，`refusal`→error（用 `stop_details.explanation` 或默认 `The model refused to complete the request`），`sensitive`→error，未知值抛 `Unhandled stop reason: ...`；流结束缺 `message_stop`（Pi 在 iterate 层按 sawMessageStart && !sawMessageEnd）抛 `Anthropic stream ended before message_stop`。
    - 请求侧 Pi 支持自适应 thinking（`thinking.type: "adaptive"` + `output_config.effort`）与旧模型预算式 thinking；自适应模型用 effort，旧模型用 budget；另有 cache_control、OAuth Claude Code 身份、message threads、strict tools 等高级兼容。
  - **Grok Build**（`xai-grok-sampler/src/stream/messages.rs`，https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-sampler/src/stream/messages.rs）：按 block index 维护 `BTreeMap<u32, BlockState>`（Text/ToolUse/Thinking），`ContentBlockStop` 时收尾；text block 多个时用 `\n` 连接；thinking 累积文本与 signature（第一个 signature delta 覆盖 start 种子、后续追加，避免网关同时发 start 和 delta 时签名翻倍）；工具调用在 block stop 按 block 顺序产出；`MessageDelta` 只在字段存在时更新 input/cache（保留 start 值），output_tokens 更新；stop reason 映射 `end_turn`→Stop、`max_tokens`/`model_context_window_exceeded`→Length、`stop_sequence`/`pause_turn`/未知→Stop、`tool_use`→ToolCalls、`refusal`→ContentFilter；最终若存在工具调用且不是 Length，则 stop reason 归为 ToolCalls（tool calls 优先于 refusal/pause 等）；error 事件立即失败；对 Ping 无动作但参与 idle 进度判断。Grok 对干净 EOF 无 message_stop 仍会完成（不严格），Moros/Pi 严格做法更好。
  - **Codex**：Codex 只实现 OpenAI Responses，不实现 Anthropic Messages；但其 SSE 终态/错误事件严格校验（上一轮已看）与 Anthropic 的 message_stop/error 事件语义一致。
  - **Claude Code**：官方错误参考（https://code.claude.com/docs/en/errors）列出 `Streaming response ended before any complete data was received`、`The response above may be incomplete`、`tool use or thinking block mismatch`、`thinking budget exceeds output limit` 等，说明 Anthropic 流必须完整到终态，thinking block 与 tool_use 在续传时必须配对，截断按错误处理。
  - **DeepSeek Harness**：DeepSeek 原生仅 OpenAI 兼容 Chat Completions，无 Anthropic Messages 适配器；其代理/网关若暴露 Anthropic 兼容端点，标准 Messages SSE 语义与上述一致，无额外自定义分支。
  - **ZCode**：官方配置文档（https://zcode.z.ai/en/docs/configuration）支持 OpenAI/Anthropic 兼容配置；无公开核心源码；Pi 注释显示 z.ai Anthropic endpoint 需要连续 tool_result 合并，可作为兼容性参考。

**五问结论**

- 是否做复杂了？没有。只实现 Messages 协议的 endpoint/headers/body/SSE parse；请求转换、工具/图片块、thinking 预算和流事件解析都在本适配器内；重试、HTTP、SSE 解码复用现有分层。
- 有没有更好的实现方案？
  - 复用 `shared::{stream_headers,insert_header,count_at,number_at,parse_tool_call,image_media_type_mime}`；新增 `AnthropicMessagesAdapter` 单例与 `ANTHROPIC_MESSAGES_ADAPTER` 常量，实现 `ProtocolAdapter`（`headers -> Result<HeaderMap, ProviderError>` 校验非法头，api_key 空也写空 `x-api-key` 与原逻辑一致）。
  - 工具调用用 `BTreeMap<u32, ToolAccumulator>` 按 content block index 排序输出（对齐 Grok；原 TS Map 是到达顺序）。
  - 流事件类型取 `data.type` 优先、SSE `event.event` 兜底：兼容只发 data JSON 的代理和标准双写事件；`ping` 等未知事件忽略；`message_stop` 后立即 break，不再等服务端关连接/尾随 ping（原 TS 继续读到 EOF，可能被保持连接的代理拖到 idle timeout）。
  - 逐字段 usage 状态机（raw input/output/cache_read/cache_write）取代原 TS 的 `parseUsage + mergeUsage`：`message_start` 读全量，`message_delta` 只覆盖实际出现的字段（对齐 Pi/Grok），避免代理在 delta 只回 `cache_read_input_tokens` 时把总 input 覆盖坏；最终 `inputTokens = raw_input + cache_read + cache_write`（保持 Moros/Grok 总 prompt 口径，不改成 Pi 的拆分 input）。只有出现过 usage 对象才返回 `Some(ModelUsage)`。
  - 请求体消息转换按 Pi 修正：连续 `CanonicalMessage::Tool` 合并为一条 `role:"user"` 消息内的多个 `tool_result` blocks（Anthropic 要求 tool_result 紧跟 assistant tool_use，多个工具结果应同条 user 消息；原 TS 一 tool 一条 user 消息在并行工具调用时会变成连续 user 消息，z.ai 等严格端点可能拒绝）；空 assistant（无文本且无工具调用）直接跳过，避免发 `content: []`；其余保持原结构（user 字符串仍包 text block 兼容已有契约）。
  - 预算计算用无浮点、无溢出的整数百分比（5/10/20/35/45/50 / 100，u128 中间量）再夹紧到 `[1024, max_tokens-1]`；当 `max_tokens <= 1024` 时 Anthropic 无法同时满足 `budget>=1024` 且 `budget<max_tokens`，因此不发送 thinking（避免必然 400，记录差异；原 TS 会发 `budget_tokens:1024 >= max_tokens` 的非法请求）。
  - 结束原因按 Pi + Grok 合并独立判断：
    - `end_turn` / `pause_turn` / `stop_sequence` → `EndTurn`（pause_turn 不做自动续发，和 Pi/Grok 一致地结束本回合）；
    - `max_tokens` / `model_context_window_exceeded` → `MaxTokens`；
    - `tool_use` → `ToolUse`；
    - `refusal` → 不可重试 `ProviderError`，消息取 `delta.stop_details.explanation` 非空值，否则 `The model refused to complete the request`（Pi 方向；原 TS 会误当 end_turn）；
    - `sensitive` → 不可重试 `ProviderError("Provider stopped with: sensitive")`；
    - 其他未知值 → 不可重试 `ProviderError("Unhandled stop reason: <value>")`（Pi 严格方向；不再静默当 end_turn）；
    - `message_delta` 缺失/空 `stop_reason` 不再重置已有 stop reason（原 TS 每条 delta 无 stop_reason 就重置成 end_turn，是 bug）；
    - 最终若存在工具调用且 stopReason 仍为 `EndTurn`，提升为 `ToolUse`（对齐 Grok），但保留 `MaxTokens`（截断信号优先）。
  - 流 `error` 事件：保留 `error.type` 作为 `error_type`、`error.message`（缺失默认 `Anthropic stream error`），按类型设置 `retryable`：`rate_limit_error` / `api_error` / `overloaded_error` / `timeout_error` / `network_error` → true；`invalid_request_error` / `authentication_error` / `billing_error` / `permission_error` / `not_found_error` / `request_too_large` → false；未知类型保持 `None`（无 status 按 `is_retryable` 默认 true）。不再所有流内 error 一律默认可重试。
  - 内容块初值：`content_block_start` 的 text/thinking 若自带非空初始文本也累积并触发回调（原 TS 只处理 tool_use start，代理把首段放 start 时会丢字；Pi/Grok 都在 start 初始化块内容）。
- 最小代码？新增 `core/src/llm/adapter/anthropic_messages.rs`、`core/tests/llm_anthropic_messages.rs`，更新 `adapter/mod.rs` 与 `llm/mod.rs` 导出；复用已有 shared/sse/json/retry/types，不新增依赖。
- 性能最好？事件单次 JSON parse + 借用字段；文本/推理/工具参数直接 `String::push_str` 累积；回调仅非空片段触发；工具用 BTreeMap（通常 0–几个工具）排序；`message_stop` 即停；无 async_trait 装箱、不复制 ModelRequest；headers 低分配（api_key 需 format 一次）。
- 主流 agent harness 是否一致？**核心逻辑一致**：SSE 事件驱动、content block 增量解析、thinking/ text 分别流式回调、tool_use 参数分片追加、usage 逐字段更新、message_stop 严格终态、error 事件结构化、stop_reason 严格映射。**独立判断后采用 Pi/Grok 的更正确做法**：连续 tool_result 合并、空 assistant 丢弃、data.type 优先解析、message_stop 即停、逐字段 usage、stop_reason 不再把 refusal/敏感/未知当正常结束、结果按 block index 排序、错误类型区分可重试、content_block_start 初值不丢。
- 已知差异/未迁移项：
  - **Thinking signature / redacted_thinking 回传未实现**：Pi/Grok 会保存 thinking block 的 `signature_delta` 并在后续 assistant 消息历史里回传 `{type:"thinking", thinking, signature}`（含 redacted_thinking），Anthropic 扩展 thinking + 工具调用循环要求签名原样回传。Moros 当前 `CanonicalMessage::Assistant` 只有 `content: String` + `tool_calls`，`ModelResponse` 只有扁平 `reasoning: Option<String>`，会话事件模型也没有 signature/redacted 块持久化字段，无法在本适配器内无损保存并回传签名（强行加字段会改 canonical/事件磁盘契约且需要全链路改动）。本次解析时忽略 `signature_delta`/`redacted_thinking`（不报错、不影响正文/工具/usage），在日志记录为后续会话消息结构升级项；不影响无 thinking 或单次不续传场景。
  - **自适应 thinking 未迁移**：Pi 对 Claude 4.6+/Opus 4.7 等支持 `thinking: {type:"adaptive"}` + `output_config: {effort}`；Moros 配置没有模型 compat/adaptive 标记，统一沿用原预算式 `{type:"enabled", budget_tokens}`，reasoningEffort 比例映射保持原契约（xhigh→0.45、max→0.5 等）。
  - **anthropic-beta 自动头未加**：Pi 在 thinking 开启时自动加 `interleaved-thinking-2025-05-14` 等 beta 头；Moros 没有模型 compat 表，保留用户通过 `request.headers` 自行配置 anthropic-beta（自动加可能被兼容网关拒绝）。
  - **Messages 历史 thinking 块不发送**：因 canonical message 无 thinking block 字段，与原 TS 一致只发送 assistant text + tool_use（后续会话结构升级后补）。
  - **Pi 的高级特性不迁移**：cache_control 自动缓存断点、OAuth Claude Code 工具名映射/身份头、message threads、strict tools、fallback models、OpenRouter cost、输出内容块数组事件（Moros 契约是扁平 text/reasoning + tool_calls）、`sanitizeSurrogates`（Rust String 本身保证 UTF-8 无孤立代理项）。
  - 事件 `data` 非 JSON 对象 → 不可重试 `Anthropic stream contained invalid JSON`（原 TS 文案）；缺失 `message_stop` → 可重试 `Anthropic stream ended before message_stop`；不回退到检查 message_start（原 TS 只要求 message_stop；若仅发 message_stop 的空流会返回空 end_turn，这点与 Pi 的 pending stopReason 检查略有差异，后续如需更严可再补 message_start 检查）。
  - `text_delta`/`thinking_delta` 空串不触发回调（与 Chat Completions 适配器一致；最终文本/推理不受影响；原 TS 对空 text_delta 仍会调 onText("")）。
  - endpoint 额外支持直接传 `/messages` 结尾的地址（如 `https://api.anthropic.com/v1/messages` 不会重复拼接；原 TS 只在 `/v1` 判断，直接传完整 endpoint 会拼坏；与 Responses 适配器的 `/responses` 去重一致）。
  - 请求头非法（x-api-key 含换行、自定义头非法）返回不可重试 `Invalid request header ...`，不 panic。
  - `max_tokens <= 1024` 且要求 reasoning 时省略 thinking（见上，避免 Anthropic 必报 400）。

**实现产出（2026-12-19 第二十七条完成）**
- 新增 `core/src/llm/adapter/anthropic_messages.rs`：`AnthropicMessagesAdapter` / `ANTHROPIC_MESSAGES_ADAPTER`，实现 `ProtocolAdapter` 的 `id/endpoint/headers/body/parse`；内部 `messages_to_values`（system 拼接、连续 tool_result 合并、空 assistant 跳过、user 文本/parts 转 block、tool_use input 用 arguments）、`reasoning_budget`（整数百分比、夹紧 `[1024, max_tokens-1]`、`max_tokens<=1024` 省略 thinking）、`UsageState`（逐字段覆盖 + 最终 input=raw+cache_read+cache_write，cache >0 才 Some）、`map_stop_reason`/`error_retryable`（严格 stop 原因与错误重试分类）、`BTreeMap<u32, ToolAccumulator>`（按 block index 排序累积工具参数）、SSE 事件按 `data.type` 优先并回退 `message.event`。
- 更新 `core/src/llm/adapter/mod.rs` 与 `core/src/llm/mod.rs` 导出 Anthropic 适配器。
- 新增 `core/tests/llm_anthropic_messages.rs` 12 个测试：system 合并与空 system 省略、消息/工具/图片转换与连续 tool_result 合并、reasoningEffort 预算映射与夹紧/省略、endpoint 归一与 headers（含覆盖 anthropic-version、非法头、空 api_key）、text/thinking/usage/回调（含 start 初值和 signature_delta 忽略）、工具参数按 index 排序/空参数/畸形参数、usage delta 逐字段覆盖、stop_reason 全映射/refusal/sensitive/未知/缺 message_stop、工具调用提升 ToolUse 且保留 MaxTokens、error 事件重试分类、无 event 名按 data.type 分发、非法 JSON 与预取消。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **303**（原 291 + 本项 12）。
- 踩坑/注意点：`message_delta` 的 usage 只覆盖出现字段（避免原 TS `mergeUsage` 把缺失的 `input_tokens` 当 0 覆盖掉 `message_start` 的缓存拆分口径）；`content_block_start` 的 text/thinking 初值需要累积并回调，不能只处理 tool_use；`message_stop` 后立即 break；`claude` 端点直接传完整 `/v1/messages` 时不再重复拼接；`max_tokens<=1024` 时不发非法 thinking 预算。

**下一步**：进入阶段 2 `llm/adapter/responses`（OpenAI Responses API 适配器；先按固定要求在 GitHub/官方文档调研 Grok Build、pi agent、codex、Claude Code、ZCode、DeepSeek harness 并写入五问，再实现代码和测试），之后 `google-generative-ai`，最后装配 `llm/client`。

---

## 2026-12-19 · 阶段 2 第二十八条：`llm/adapter/responses`（进行中）

**调研来源**
- 原 TS：`packages/core/src/llm/adapter/responses.ts` 与 `packages/core/tests/llm-stream.test.ts`（Responses 完成标记、function_call item id 回传、历史 assistant 消息结构、xhigh/max reasoning 映射）。
- Pi agent：`https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/src/api/openai-responses.ts`、`https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/src/api/openai-responses-shared.ts`（Responses 消息转换、output item 生命周期、refusal 当文本块、incomplete 原因细化、tool result/图片转换、strict tools、reasoning signature/encrypted_content 回传）。
- Codex：`https://raw.githubusercontent.com/openai/codex/main/codex-rs/codex-api/src/sse/responses.rs`、`https://raw.githubusercontent.com/openai/codex/main/codex-rs/codex-api/src/sse/responses_error.rs`（按 JSON `type` 驱动、response.completed 立即结束流、`response.output_item.done` 完整 item、`incomplete_details.reason` 区分 content_filter 与长度截断、usage 含 `cache_write_tokens`、failed 错误嵌套在 `response.error` 并保留 code、未知 error 事件分类）。
- Grok Build：`https://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-sampler/src/stream/responses.rs`（BTreeMap 按 output_index 映射工具、completed/incomplete 终态、incomplete 未知原因按长度截断、content_filter 独立处理、缺失终态事件报错、error/failed 保留 wire code）。
- OpenAI 官方文档/参考：Responses streaming（区分 `response.completed` / `response.incomplete` / `response.failed` / `error`，流结束未收到终态事件要按中断处理；`response.output_text.done` 只是单段文本完成，不代表整次响应成功；`function_call` 输入 item 支持 `id/call_id/name/arguments/status`）。
- ZCode：`https://zcode.z.ai/en/docs/configuration`（自定义供应商 `config.api.type` 支持 `anthropic-messages` / `openai-chat-completions` / `openai-responses`，且 `baseUrl` 是完整地址，因此 endpoint 需对已带 `/responses` 的地址去重）。
- Claude Code：官方为 Anthropic Messages 协议，不实现 OpenAI Responses，仅参考其流式终态与错误边界原则，不迁移专有逻辑。
- DeepSeek：官方公开 API 以 Chat Completions / Anthropic 兼容为主，没有 Responses 协议流实现可参考，不迁移其专有字段。

**五问结论**
- 是否做复杂了？没有。只保留一个适配器的请求构造 + SSE 解析，复用 `shared`/`sse`/`json`/`retry`/`types`，不引入状态机框架、不复制 Pi 的会话持久化/缓存/工具搜索/加密推理等高层能力。
- 是否有更好的实现方案？有，独立判断后采用以下更正确做法（相对原 TS）：
  1. 事件类型优先取 `data.type`，缺失再回退 SSE `event` 名（与 Codex/Grok/Pi 的 payload 驱动一致，也兼容不写 event 行的网关；与 Anthropic 适配器一致）。
  2. 工具状态用 `BTreeMap<u32, ToolAccumulator>` 按 `output_index` 排序，修复原 TS 用字符串 key 且按插入顺序/缺失都落到 `"0"` 的隐患；同时处理 `response.function_call_arguments.done`（最终参数覆盖分片）与 `response.output_item.done`（完整 function_call item 补全 itemId/name/arguments）。
  3. 终态响应 `response.completed` / `response.incomplete` 后立即停止读取（Codex 行为），不再等连接 EOF。
  4. `response.failed` 优先读取 `response.error`（原 TS 只看顶层 `data.error` 会漏掉标准 OpenAI 错误），再回退顶层 `error`/`message`；`error` 事件同时支持标准顶层 `code/message` 和嵌套 `error` 对象。
  5. 错误重试分类：限流/过载/服务端/超时/网络类 code/type 明确可重试；参数非法/上下文过长/额度不足/策略拦截/鉴权/权限/模型不存在等不可重试；未知保持默认（无 status 按 `is_retryable` 视为可重试）。
  6. 区分 `response.incomplete` 原因：`content_filter` 返回不可重试 `Provider stopped with: content_filter`（不能当可继续的长度截断）；`max_output_tokens`、xAI 扩展 `max_prompt_tokens` / `max_time_limit`、缺失或未知原因按 `MaxTokens`（Grok 的可 salvage 策略，与原 TS 默认一致，避免未知原因把已生成内容丢掉）。
  7. 历史 `function_call` item 回传增加 `status: "completed"`（Pi 明确说明 GPT-6.2 起缺少 status 会触发历史不匹配并丢后续 reasoning；Codex 同样回传完整状态），并继续把 `itemId` 原样放入 `id` 供 `function_call_output.call_id` 配对。
  8. 文本回填修复原 TS 只取第一段 `output_text` 的问题（按 output 顺序拼接所有 message 的 output_text/refusal 文本，仅在流式未产生任何文本时回填）；推理在流式无文本时也尝试从终态 reasoning item 的 summary/content 回填。
  9. `response.refusal.delta` 归入文本流（Pi 做法），避免模型拒答时返回空正文；终态 message 的 refusal part 同样计入回填。
  10. usage 读取 `input_tokens_details.cached_tokens` 与 `cache_write_tokens`（Codex/Pi 均读取 cache_write），保持 `inputTokens = input_tokens` 的 OpenAI 原口径（cached 是 input 的子集，不扣减，与 Chat Completions 适配器一致）。
  11. 空文本/推理 delta 不触发回调；`reasoning_summary_part.done` 仅在已有推理内容时补 `\n\n`，避免开头空行；缺失终态事件仍为可重试 `Responses stream ended before response.completed`。
- 能否用最小代码实现？可以。新增 `core/src/llm/adapter/responses.rs`（约 300 行）与 `core/tests/llm_responses.rs`，仅更新 `adapter/mod.rs`、`llm/mod.rs` 导出；复用已有 `shared::{stream_headers, insert_header, number_at, count_at, parse_tool_call, serialize_json_object, image_media_type_mime}` 与 `SseStream`，不新增依赖。
- 性能是否最好？是当前约束下的最优简单实现：SSE 增量解析单次 JSON 反序列化，文本/推理/参数均 `String::push_str` 累积；工具用 `BTreeMap` 数量很小；事件按借用字段分发，不复制 `ModelRequest`；headers 仅在 api_key 非空时一次 `format!`；收到终态事件立即 break；回调只对非空片段调用。
- 主流 agent harness 是否一致？核心逻辑一致：SSE 事件驱动、system→instructions 合并、assistant 文本/function_call 顶层 item 分离、tool→function_call_output、图片用 data URL、output_text/reasoning/function_call 增量累积、终态事件严格判定、incomplete 区分长度截断与内容过滤、usage 读取 cached/write tokens、failed/error 结构化错误。差异与取舍：Pi 支持 `developer` 角色与中途 system 更新、reasoning encrypted_content/signature 回传、strict tools 自适应、custom/grammar 工具等；Moros canonical 契约没有这些字段，日志记录为未迁移项。Grok 让工具调用优先于 incomplete 截断，本实现按 Pi 及已完成的 Chat/Anthropic 适配器约定保留 `MaxTokens` 截断状态，避免执行可能被截断的参数。Claude Code/DeepSeek 无 Responses 协议实现，不适用。ZCode 的完整 baseUrl 约定由 endpoint `/responses` 去重覆盖。

**设计决策（待实现）**
- `ResponsesAdapter` / `RESPONSES_ADAPTER` 实现 `ProtocolAdapter`：
  - endpoint：去尾斜杠；以 `/responses` 结尾原样；以 `/v1` 结尾补 `/responses`；否则补 `/v1/responses`。
  - headers：`stream_headers`；`api_key` 非空时 `Authorization: Bearer ...`，经 `insert_header` 校验非法值返回不可重试 `Invalid request header ...`。
  - body：`model`、`max_output_tokens`、`input`（过滤 system；system 全部 `\n\n` 拼接为 `instructions`，空则省略）、`stream: true`；assistant 非空文本→`{role:"assistant",content:[{type:"output_text",text}]}`，工具调用→顶层 `{type:"function_call", id?, call_id, name, arguments, status:"completed"}`；tool→`{type:"function_call_output",call_id,output}`；user string→`{role:"user",content:[{type:"input_text",text}]}`，parts→`input_text`/`input_image`（data URL）；tools→`{type:"function",name,description,parameters,strict:false}`；reasoningEffort 非 off→`reasoning:{effort}`（minimal→low、max→xhigh，其余原样）。
  - parse：`SseStream`（idle timeout 同请求）；事件 `data.type` 优先回退 `event`；支持 `response.output_text.delta`、`response.refusal.delta`、`response.reasoning_summary_text.delta`、`response.reasoning_text.delta`、`response.reasoning_summary_part.done`、`response.output_item.added`、`response.output_item.done`、`response.function_call_arguments.delta`、`response.function_call_arguments.done`、`response.completed`、`response.incomplete`、`response.failed`、`error`；忽略未知/生命周期事件；终态后 break；缺失终态返回可重试错误；`content_filter` incomplete 返回不可重试错误；工具按 index 升序调用 `parse_tool_call`（空参数 `{}`，畸形参数不可重试 `Malformed arguments for tool <name>`）；completed 有工具→ToolUse，否则 EndTurn；incomplete→MaxTokens（不因工具有所提升）；解析 usage 返回 `Some(ModelUsage)`（存在 usage 对象时），cached/write >0 才带对应缓存字段。
- 未迁移项：developer 角色与中途 system 更新；reasoning encrypted_content/signature 与历史 reasoning item 回传（canonical contract 无字段）；custom/grammar 工具、tool_search、prompt cache key/retention、service_tier、store:false/prompt_cache 字段；非标准工具事件（web_search/code_interpreter/mcp）仍忽略；response.created/response.in_progress 仅忽略不影响结果。

**实现产出（2026-12-19 第二十八条完成）**
- 新增 `core/src/llm/adapter/responses.rs`：`ResponsesAdapter` / `RESPONSES_ADAPTER`，实现 `ProtocolAdapter` 的 `id/endpoint/headers/body/parse`；内部 `input_items`（system→`instructions` 合并、assistant 文本/function_call 顶层拆分、tool→function_call_output、user string/parts→input_text/input_image、图片 data URL、回传 function_call 带 `status:"completed"` 与可选 `id: itemId`）、`tool_to_value`（`strict:false`）、`map_reasoning_effort`（minimal/low→low、medium/high 原样、xhigh/max→xhigh、off 省略）、`BTreeMap<u32, ToolAccumulator>` 按 `output_index` 排序累积工具并保留/补全 `item_id`、`apply_output_item_done`/`apply_function_call_item`/`backfill_output`（output_item.done 与终态 output 回填 function_call/文本/推理）、`parse_usage`（input/output + cached_tokens/cache_write_tokens）、`failed_response_error`/`stream_error_event`/`error_retryable`（response.error 优先、顶层/嵌套 error 兼容、错误类型重试分类）、`process_terminal`（completed/incomplete 映射，content_filter 报不可重试错，incomplete 保留 MaxTokens，completed 有工具提升 ToolUse，终态后立即 break）。
- 更新 `core/src/llm/adapter/mod.rs` 与 `core/src/llm/mod.rs` 导出 Responses 适配器。
- 新增 `core/tests/llm_responses.rs` 14 个测试：system 合并/空 instructions 省略、消息/工具/图片/历史 function_call 转换、reasoningEffort 映射与 endpoint 归一、headers（Bearer 覆盖、空 key 保留自定义头、非法头）、text/refusal/reasoning/usage/回调与空 delta 跳过、工具按 output_index 排序与 arguments.done 权威覆盖、畸形参数报错、终态 output 回填文本/推理/工具、output_item.done 回退、completed/incomplete stop reason 与 content_filter、缺失终态/非法 JSON/预取消/终态后提前结束、failed/error 错误提取与重试分类、data.type 优先与 SSE event 回退、缺失/零 usage 解析。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **317**（原 303 + 本项 14）。
- 踩坑/注意点：原 TS 的 `response.failed` 只读顶层 `error` 会漏标准 `response.error`，已修复；工具参数 `function_call_arguments.done` 与终态 `output` 的完整 arguments 会覆盖流式分片（避免分片缺失导致解析坏 JSON）；`output_item.added` 后 `output_item.done`/终态按 `call_id` 匹配补全 `item_id`，不重复生成工具调用；`content_filter` incomplete 不能按 MaxTokens 继续；终态事件后立刻停止读取，避免连接挂住或后续噪声事件影响结果。

**下一步**：进入阶段 2 `llm/adapter/google-generative-ai`（Gemini streamGenerateContent / alt=sse 适配器；先按固定要求在 GitHub/官方文档调研 Grok Build、pi agent、codex、Claude Code、ZCode、DeepSeek harness 并写入五问，再实现代码和测试），之后装配 `llm/client`。

---

## 2026-12-19 · 阶段 2 第二十九条：`llm/adapter/google-generative-ai`（进行中）

**调研来源**
- 原 TS：`packages/core/src/llm/adapter/google-generative-ai.ts`、`packages/core/src/llm/google-endpoint.ts`、`packages/core/tests/llm-stream.test.ts`（endpoint、systemInstruction、thinkingBudget/thinkingLevel、STOP 与缺失 finishReason、thought/正文/functionCall/usage 解析）。
- Pi agent：`https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/src/api/google-generative-ai.ts`、`https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/src/api/google-shared.ts`、`https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/src/api/google-model-id.ts`（消息/工具/图片转换、连续 functionResponse 合并、toolCall id 缺失/重复生成唯一 id、thinkingLevel/thinkingBudget 分模型预算、thinking 与正文块识别、finishReason 到 stop/error 的映射、流式 usage 字段、thoughtSignature 回传）。
- Google 官方文档/参考：`https://ai.google.dev/gemini-api/docs/generate-content/get-started?hl=zh-cn`（streamGenerateContent SSE 基本格式与 x-goog-api-key）；`https://ai.google.dev/gemini-api/docs/thought-signatures`（Gemini 3 函数调用回传 thoughtSignature）；`https://geminidocumentation.com/gemini-api/docs/gemini-3`（Gemini 3 手动处理 thought_signature 的要求：函数调用 part 必须原样回传签名，否则 400）。
- Gemini CLI（Google 官方开源 harness）：`https://raw.githubusercontent.com/google-gemini/gemini-cli/main/packages/core/src/core/geminiChat.ts`（历史有效性校验、functionResponse 必须合法成组、稳定工具 id、无 finishReason/SAFETY/MALFORMED_FUNCTION_CALL 等按无效流/阻塞错误处理）。
- Grok Build：`xai-org/grok-build` 的 sampler stream 仅提供 Anthropic Messages / OpenAI Responses 协议，不含 Google Generative Language 原生适配；不迁移其专有逻辑。
- Codex：仅 OpenAI Responses 协议，无 Google 原生适配；不适用。
- Claude Code：Anthropic Messages 协议原生，无 Google 原生适配；不适用。
- ZCode：`https://zcode.z.ai/en/docs/configuration` 确认自定义供应商仅支持 Anthropic / OpenAI（Chat Completions / Responses）协议，无 google-generative-ai 原生通道；不适用。
- DeepSeek：`https://api-docs.deepseek.com/zh-cn` 仅 OpenAI / Anthropic 兼容协议；无 Google 协议实现；不适用。

**五问结论**
- 是否做复杂了？没有。新增一个 `llm/google_endpoint.rs`（约 25 行）承载 `google_base_url` / `google_model_id`，适配器本身只做请求构造 + SSE 解析，不引入 Google SDK、不引入 regex 依赖、不做 schema 清洗/文件上传/缓存管理/会话 nudge 等高层逻辑。
- 是否有更好的实现方案？有，独立判断后采用以下更正确做法（相对原 TS）：
  1. 独立 `google_endpoint` 模块复用原 TS 的 Base URL / 模型 ID 归一逻辑（`trim`、去尾斜杠、`/v1beta/models`、`/models`、`/v1beta` 处理，模型去一个 `models/` 前缀再补 `models/`），并让 `config/model_discovery.rs` 改用同一公开 helper，消除重复实现。
  2. `headers` 用 `stream_headers` + `insert_header` 校验 `x-goog-api-key`（非法值返回不可重试 `Invalid request header ...`），`api_key` 为空时不发该头（兼容本地无鉴权端点）；自定义头保留。
  3. `body` 保持原格式：system 合并为 `systemInstruction.parts[0].text`；assistant→`role:"model"` 的 text + functionCall parts；user→text/inlineData parts；tools→`functionDeclarations`；`generationConfig.maxOutputTokens` + 条件 `thinkingConfig`。改进历史转换：
     - 连续多个 `tool` 消息合并为同一条 `user` 消息的多个 `functionResponse` parts（Pi 注释明确 Cloud Code Assist 要求所有 function response 在同一 user turn，避免并行/连续工具结果被拆成多轮导致 400）。
     - `CanonicalMessage::Tool` 没有工具名字段，按 tool_call_id 从历史 assistant toolCalls 反查名字并写入 `functionResponse.name`（Google FunctionResponse 标准字段），找不到时保持原 id-only 形态；始终带 `id` 保证 Gemini 3 与旧模型都能配对。
     - 空的 assistant 内容/工具列表不产生无效内容（原 TS 已跳过空 text，但会保留空 parts 的 model turn？这里改为无 parts 时不发）。
  4. 流解析修正工具调用 ID 逻辑：原 TS 的 `streamingToolId` 在 Gemini 2.x 并行多个无 id 的 functionCall 时会复用同一 id 覆盖合并。改为参考 Pi：每个 functionCall part 独立成为一个工具调用，保留插入顺序 `Vec<ToolAccumulator>`；显式 id 非空且未被占用则使用，缺失或与已有 id 重复时按 `${name}_${n}` 生成唯一 id（`n` 递增并避开已有 id）；args 缺失按 `{}`，存在则序列化后交给 `parse_tool_call`（非对象/畸形 JSON 报不可重试 `Malformed arguments for tool <name>`）。
  5. `finishReason` 映射与终态更严谨：`STOP→EndTurn`，`MAX_TOKENS|CONTINUATION→MaxTokens`，其余已知安全/截断/畸形/未指定等 finishReason（SAFETY、RECITATION、BLOCKLIST、PROHIBITED_CONTENT、SPII、IMAGE_*、MALFORMED_FUNCTION_CALL、UNEXPECTED_TOOL_CALL、TOO_MANY_TOOL_CALLS、MISSING_THOUGHT_SIGNATURE、MALFORMED_RESPONSE、LANGUAGE、OTHER、FINISH_REASON_UNSPECIFIED 等）一律 `Error`，不再因“有工具”误提升为 ToolUse；未知 finishReason 同样按 `Error`；仅 `EndTurn` 且有工具时提升为 `ToolUse`（与原 TS 末尾 `if end_turn && tools.size > 0` 同义但更安全）。缺失 finishReason 无论是否有工具都返回可重试 `Google stream ended before a finish reason`（对齐 Pi 的 pending stop 检查与 Gemini CLI 的 NO_FINISH_REASON；原 TS 在 tools.size>0 时放行会吞掉截断流）。
  6. 流内错误与拦截：顶层/嵌套 `error` 对象或顶层 `message` 字段按 `ProviderError` 抛出（错误类型取 `error.status`），并按 Google RPC status 分类重试——`UNAVAILABLE`/`RESOURCE_EXHAUSTED`/`DEADLINE_EXCEEDED`/`ABORTED`/`INTERNAL` 可重试；`INVALID_ARGUMENT`/`FAILED_PRECONDITION`/`OUT_OF_RANGE`/`UNAUTHENTICATED`/`PERMISSION_DENIED`/`NOT_FOUND`/`ALREADY_EXISTS`/`UNIMPLEMENTED`/`CANCELLED` 不可重试；未知保持默认。`promptFeedback.blockReason` 返回不可重试 `Google prompt blocked: <SUSPENDED/etc>` 并带 `error_type=blockReason`（保持原消息格式）。
  7. `thinkingConfig` 无 regex 依赖实现 Pi/原 TS 的模型判定：`gemini-3(?:.\d+)?-(?:pro|flash)`、`gemini` 主版本 >=4（支持 `gemini-live-N` 与前缀厂商模型名）、精确 `gemini-flash-latest` / `gemini-flash-lite-latest`、`gemma4`/`gemma-4` 使用 `thinkingLevel`（`off/None` 不发 thinking 配置；`minimal/low/medium/high/xhigh→LOW..XHIGH`，`max→XHIGH`）；其它模型使用 `thinkingBudget`（xhigh/max→high；2.5-flash-lite: 512/2048/8192/24576；2.5-flash: 128/2048/8192/24576；2.5-pro: 128/2048/8192/32768；其它 -1 动态）；判定前去掉 `models/` 前缀，避免带前缀的模型名误判。
  8. usage 仍用 `merge_usage` 跨 chunk 合并（非零 input/output 覆盖，cache 非空覆盖），`outputTokens = candidatesTokenCount + thoughtsTokenCount`（含思考 token），`inputTokens = promptTokenCount` 保持原口径（cacheRead 是子集不扣减，缓存 >0 才带 `cacheReadTokens`），加法用饱和避免溢出；无 usageMetadata 返回 None，有对象返回 Some。
  9. 文本/思考只对非空字符串追加并触发回调（空串不回调）；`thought === true` 的 text part 归入 reasoning 并触发 on_reasoning，否则归入 text；每 chunk 只取 `candidates[0]`（原 TS 与 Gemini 默认单候选）；parts 中同一 part 的 text 和 functionCall 按顺序处理；`finishReason` 之后继续读到流结束以便捕获迟到的 usageMetadata chunk，但保留最后一次 finishReason 结果。
- 能否用最小代码实现？可以。新增 `core/src/llm/google_endpoint.rs`、`core/src/llm/adapter/google_generative_ai.rs`、`core/tests/llm_google_generative_ai.rs`，更新 `llm/mod.rs`、`adapter/mod.rs` 与 `config/model_discovery.rs`（改为复用 helper）；不新增依赖。
- 性能是否最好？是当前约束下的最优简单实现：SSE 单次 JSON 解析、字符串增量 `push_str`、工具用极小 `Vec` 线性查找（通常 0–2 个）、usage 直接借用字段计算、headers 一次校验；没有 regex、没有额外 serde 重解析或整包克隆；HTTP 与流超时复用已经验证过的 `HttpTransport` / `SseStream`。
- 主流 agent harness 是否一致？核心逻辑与 Pi/Google 官方 Gemini CLI 一致：x-goog-api-key、`:streamGenerateContent?alt=sse`、systemInstruction、contents 角色与 parts 形状、functionCall/functionResponse、连续 functionResponse 合组、无 id 工具调用生成唯一 id、thinkingLevel/thinkingBudget 分模型配置、thought→reasoning、candidates[0] + 多 parts、usage 累加与 thoughtsTokenCount、finishReason 映射与缺失 finishReason 报错、安全/畸形 finishReason 报错、错误/拦截非重试边界。**未迁移项**：thoughtSignature 的流式保留与请求历史原样回传（canonical `CanonicalMessage`/`CanonicalToolCall`/`ModelResponse`/事件契约都没有签名字段；Gemini 3 函数调用回传缺签名会 400，需后续会话消息结构升级时统一处理，与 Anthropic thinking signature、Responses encrypted reasoning 同类）；Pi 的安全重试 nudge / 空响应重试、multimodal functionResponse images、JSON Schema 清洗 / parametersJsonSchema / strict/validated 工具模式、cachedContent 管理、Files API、Google Search grounding / code execution、Google Vertex 认证与端点；Gemini CLI 的历史硬化/合成响应/中断补全等会话层逻辑。

**设计决策（待实现）**
- `GoogleGenerativeAiAdapter` / `GOOGLE_GENERATIVE_AI_ADAPTER` 实现 `ProtocolAdapter`：
  - `id` = `ProviderApi::GoogleGenerativeAi`。
  - `endpoint` = `format!("{}/{}:streamGenerateContent?alt=sse", google_base_url(base_url), google_model_id(model))`。
  - `headers` 如上；`body` 如上（systemInstruction / contents / generationConfig / tools / thinkingConfig）。
  - `parse`：`SseStream`（idle timeout 同请求）；每次 data 解析 JSON 对象；错误与 promptFeedback 立即抛错；usageMetadata 合并；取 candidates[0]；parts 按顺序处理 text/thought/functionCall；finishReason 映射；流结束检查 `received_finish_reason`，否则可重试 `Google stream ended before a finish reason`；end_turn + 工具提升 ToolUse；工具按累积顺序 `parse_tool_call` 返回；`usage` 为 Option（未出现 usageMetadata 时 None）。

**实现产出（2026-12-19 第二十九条完成）**
- 新增 `core/src/llm/google_endpoint.rs`：公开 `google_base_url`（trim/去尾斜杠、`/v1beta/models` 保留 `/v1beta`、`/models` 补 `/v1beta`、其余补 `/v1beta`）与 `google_model_id`（trim 后去一个 `models/` 前缀再补 `models/`）。
- 新增 `core/src/llm/adapter/google_generative_ai.rs`：`GoogleGenerativeAiAdapter` / `GOOGLE_GENERATIVE_AI_ADAPTER`，实现 `ProtocolAdapter` 的 `id/endpoint/headers/body/parse`；内部 `contents_to_values`（system 过滤、assistant→model parts、text+functionCall、连续 tool→单个 user functionResponse 组、从历史 toolCalls 反查 functionResponse.name、user text/inlineData 图片、跳过空 parts）、`thinking_config`/`uses_thinking_level`/`gemini_major_version`/`matches_gemini_3_pro_or_flash`/`thinking_budget`（无 regex 依赖，支持 gemini-3 pro/flash、4+、gemini-live-N、flash-latest、gemma-4，`models/` 前缀归一；thinkingLevel 与 2.5 系列预算）、`map_finish_reason`（STOP/MAX_TOKENS/CONTINUATION 之外的已知与未知原因一律 Error，仅在 EndTurn 且有工具时提升 ToolUse）、`first_candidate`、`unique_tool_id`、`parse_usage`、`google_error_retryable`。
- 更新 `core/src/llm/mod.rs`、`core/src/llm/adapter/mod.rs` 导出新模块与适配器；更新 `core/src/config/model_discovery.rs` 复用 `crate::llm::google_endpoint::{google_base_url, google_model_id}`，删除重复本地实现。
- 新增 `core/tests/llm_google_generative_ai.rs` 12 个测试：endpoint/helper 归一与 headers（x-goog-api-key 覆盖/空 key 保留自定义头/非法头）、body（systemInstruction、contents/text/图片/工具声明、连续 tool_result 合并与 name 反查、空消息跳过）、Gemini 3+/4/latest/gemma/live 的 thinkingLevel 与 `models/` 前缀、2.5 各系列 thinkingBudget/未知模型 -1/off 省略、正文/thought/工具/usage/回调解析、缺失/重复 toolCall id 生成唯一 id 与顺序保留、畸形工具参数与非法 JSON、finishReason 全映射/安全拦截不误判 ToolUse/缺失 finishReason 重试/迟到 usage chunk、流内 error 状态重试分类与 promptFeedback block、非候选与空 parts/多候选过滤、预取消与无 usage 返回 None、跨 chunk usage 合并。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **329**（原 317 + 本项 12）。
- 踩坑/注意点：原 TS 的 `streamingToolId` 会把无 id 的并行 functionCall 合并，已改为每个 part 独立 tool call + 唯一 id；`functionResponse` 需要 `name` 才能最好地兼容 Google API，已从历史 assistant toolCalls 反查补上，并合并连续工具结果为单个 user turn；`functionCall.args` 缺失按 `{}`、非对象在 `parse_tool_call` 阶段报 `Malformed arguments for tool ...`；`finishReason` 缺失时即使有工具调用也返回可重试错误（对齐 Pi/Gemini CLI），不再吞截断流；`finishReason` 后继续读到 EOF 以接收迟到的 usageMetadata chunk。
- 已知未迁移限制：Gemini 3 函数调用回传需要原样回传 `thoughtSignature`，但 canonical `CanonicalMessage`/`CanonicalToolCall`/`ModelResponse` 与事件 schema 都没有签名字段，因此本适配器忽略 `thoughtSignature`，Gemini 3 多轮工具调用可能被 Google 以 400 拒绝；需后续统一升级会话消息结构（与 Anthropic thinking signature、Responses encrypted reasoning 同批处理）。

**下一步**：阶段 2 协议适配器（anthropic-messages / chat-completions / responses / google-generative-ai）已全部完成；接下来进入阶段 2 最后一个装配步骤 `llm/client`（`LlmClient::complete` 选择适配器、`validate_messages`、`with_retry`、`HttpTransport::with_response` 与回调/取消/流式中断重试衔接，并补齐 `llm/{client_identity,image_limits}` 等 client 依赖模块），仍先调研主流 harness 并写五问日志再实现。

---

## 2026-12-19 · 阶段 2：`llm/client`（`packages/core/src/llm/client.ts` → `core/src/llm/client.rs`）

**调研来源**

- 原实现：
  - `packages/core/src/llm/client.ts`（79 行）：`CompleteOptions { signal?, retry?, onText?, onReasoning?, onRetry? }`；`LlmClient` 构造时创建 `HttpTransport`、注册四个协议适配器、保存 runtime 注入和默认重试（`maxRetries=3`、`maxDelayMs=60_000`）；`complete` 顺序为 `validateMessages` → 查 adapter（找不到抛 `Unsupported LLM protocol: ${request.api}`）→ 合并本次 retry 覆盖（`options.retry` 优先于 client 默认）→ 构造 `RetryOptions`（有 signal 放入，`onRetry` 只在 `isIncompleteStreamError(error)` 时调用调用方 `options.onRetry?.()`，正则 `/stream (?:idle timeout|ended before)/i`）→ `withRetry` 包住 `transport.withResponse(request, adapter, signal, stream => adapter.parse(stream, request, onText, signal, onReasoning))`。
  - `packages/core/src/llm/http.ts`：`HttpTransport.withResponse` 内部完成 `adapter.endpoint`、`JSON.stringify(adapter.body)`、`adapter.headers`、缺失 UA 补 `CLIENT_USER_AGENT`，并把 combinedSignal（调用方 signal + 整体超时）传给 `consume`；Rust 第二十五/二十六条已把 HTTP 拆成低层 `HttpTransport::with_response(request, HttpRequestSpec, cancel, consume)` + 适配器 `endpoint/headers/body/parse`，装配职责由本次 `LlmClient` 补上。
  - 调用点：`packages/core/src/core.ts` 的 `#createLlmClient(retry)` 把项目级 `{ maxRetries, maxDelayMs }` 与 `env/now/random/sleep` 传给 `new LlmClient`；`packages/core/src/loop/agent-loop.ts` 在 `onRetry` 中清空本轮流式文本并回退 attempt 计数，说明 `onRetry` 的契约是“流式输出已产生、本次 attempt 将整体重放，请清掉已展示的半截文本”；`agent-loop.test.ts` 覆盖该行为。
  - 原 TS 的 `client` 没有单独测试文件，行为通过 `agent-loop.test.ts` 与 `llm-http.test.ts` / 适配器测试覆盖。
- 主流 agent harness 调研：
  - **Pi agent**：`packages/agent/src/agent-loop.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/agent/src/agent-loop.ts）与 `packages/agent/src/stream-fn.ts` / `agent.ts`：`streamAssistantResponse` 先 `transformContext` → `convertToLlm` → `normalizeContext` → 解析 apiKey → 调 `streamFunction(model, llmContext, { ...config, apiKey, identity, signal })`，随后消费流式事件并把 partial message 替换成最终 done/error message；provider 路由在 `pi-ai` 的 stream 函数/注册表层，`identity`（客户端标识）在 stream 边界合并；重试主要在 agent/session 外围层（外面重新调用），而不是把 HTTP 重试塞进适配器。
  - **Codex**：`codex-rs/core/src/client.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/client.rs）：`ModelClient` 为 session 生命周期持有稳定配置与传输状态，`ModelClientSession` 按 turn 创建；请求编排包含 Responses 流、auth 恢复（401 刷新一次后再试）、WebSocket → HTTP 回退与重试预算，传输层重试分类在 `codex-client`（第二十条已调研）；没有四协议运行期 Map，协议由 provider/endpoint 类型静态决定。
  - **Gemini CLI**：`packages/core/src/utils/retry.ts`（https://raw.githubusercontent.com/google-gemini/gemini-cli/main/packages/core/src/utils/retry.ts）：请求层统一 `retryWithBackoff(fn, { maxAttempts, initialDelayMs, maxDelayMs, signal, onRetry, shouldRetryOnError })`，`onRetry(attempt, error, delay)` 在每次重试退避前调用，按网络错误码/ApiError 状态分类，429/5xx 可重试，400 等快速失败；`streamingFallback` 场景在流式请求失败时切非流式重试。
  - **Grok Build**：第二十条调研的 `crates/codegen/xai-grok-sampler/src/retry.rs` 在 sampler 请求层做分类重试（含剥图重试、429 独立阈值），`xai-grok-http` 提供通用 `send_with_retry_escaping_pool`；协议面只支持 Anthropic Messages / OpenAI Responses，没有四协议映射表，与 Rust 侧按 `ProviderApi` 静态分派一致。
  - **Claude Code**：官方错误参考（https://code.claude.com/docs/en/errors）说明对 5xx/超时/429/529 最多 10 次指数退避重试，并明确“流已经开始后不重放请求”；这是它在客户端层最保守的边界。
  - **ZCode**：官方配置文档（https://zcode.z.ai/en/docs/configuration）以 provider/协议预设为主；第二十条记录的 ZCode CLI 配置显示默认 5 次重试、429/5xx/超时/断流/网络错误可重试，认证/非法请求快速失败，退避由 runtime 执行。
  - **DeepSeek Harness**：第二十条调研的 `packages/llm/llm-retry` 将重试放在持久步骤边界，`llm-pi-ai` / `llm-deepseek` 的 `ctx.llm.stream()` 保持单次尝试、由外层 provider 路由按 `retryPolicy` 决定；客户端本身只做请求适配与流式增量，不混入外层重试循环。
- 结论：主流 harness 在客户端/请求编排层都遵循同一骨架：**按协议静态分派 → 校验/组装请求 → 透传取消 → 在流式回调里推增量 → 只重试瞬时错误**。差异在于重试摆在哪一层：Pi/DeepSeek 偏外层（agent/session/持久步骤边界），Codex 在 session/turn 内有传输回退和 auth 恢复，Gemini CLI 在请求层统一 `retryWithBackoff`，Claude Code 流已开始后不重放。Moros 既有契约是请求层 `LlmClient` 调 `withRetry` 包住整次 `withResponse + parse`，并在流式中断错误重试前通过 `onRetry` 通知调用方清空半截文本；这与其他 harness 的“流式失败可重试”方向一致，且 LLM 请求在完整响应前不会执行工具、无外部副作用，重放安全，因此保留该契约，不改成外层重试。

**五问结论**

- 是否做复杂了？不复杂。TS `client.ts` 只有 79 行，职责就是选适配器、校验消息、合并重试配置、把 HTTP/重试/流解析串起来。Rust 不引入动态注册表/插件系统/传输层 trait 抽象，直接依赖已完成的四个静态适配器和现有 `HttpTransport`、`with_retry`、`validate_messages`。`ProviderApi` 是封闭枚举，四个协议在 `match` 中全部覆盖，新增协议时编译期就会报错，不需要运行期 `Unsupported LLM protocol` 分支；保留 `unsupported` 分支反而是不可达死代码。
- 有没有更好的实现方案？有，采用以下做法：
  1. 在 `retry.rs` 增加 `RetryLimits { max_retries: Option<u32>, max_delay_ms: Option<u64> }`（部分覆盖重试上限），`LlmClientOptions` 增加 `retry: RetryLimits` 对应 TS 构造函数里的 `retry?: Partial<RetryOptions>`；构造时解析默认值（`None → 3` / `None → 60_000`），每次 `complete` 的 `CompleteOptions.retry` 再按字段覆盖（`None` 沿用客户端默认，`Some` 覆盖），与 TS 的 `??` 合并语义一致。
  2. `CompleteOptions`：`signal: Option<CancellationToken>`、`retry: RetryLimits`、`on_text` / `on_reasoning: Option<Arc<dyn Fn(&str) + Send + Sync>>`、`on_retry: Option<Arc<dyn Fn() + Send + Sync>>`。回调使用 `Arc<Fn>`（而非借用 `&mut FnMut`）才能被 `with_retry` 的多次 attempt 复用，且与 `RetryCallback` 的 `Arc<dyn Fn + Send + Sync>` 风格一致；无闭包时零分配，有闭包时每次 attempt 只 clone 一个 Arc。
  3. `LlmClient::complete` 先 `validate_messages(&request.messages)`，把 `MessageValidationError` 映射为不可重试 `ProviderError { message: "Image data must be valid Base64", retryable: Some(false) }`，统一返回 `Result<ModelResponse, ProviderError>`；然后构造 `RetryOptions`：`cancel = options.signal.clone()`，`on_retry` 只在调用方提供 `on_retry` 时创建包装回调，内部用不依赖正则的大小写不敏感子串匹配 `"stream idle timeout"` / `"stream ended before"` 判定，只有匹配才通知调用方（HTTP 429/5xx 等重试不触发，避免调用方误清空）。
  4. 每次 attempt 由 `request_spec(adapter, request)` 调 `adapter.endpoint/headers/body` 生成 `HttpRequestSpec`，`serde_json::to_string(&adapter.body(request))` 序列化（序列化失败按不可重试 `ProviderError` 返回）；再调 `HttpTransport::with_response(request, spec, signal, |response, response_signal| adapter.parse(response, request, callbacks, Some(&response_signal)))`。**关键点**：传给 `adapter.parse` 的取消令牌必须是 `with_response` 交回的 combined child token（含用户取消 + 整体超时），而不是原始 `options.signal`，这样整体超时也能让 SSE 解析/空闲等待同时停止，对齐 TS `combinedSignal`。`with_retry` 的 cancel 仍用原始用户 signal，整体超时不取消重试退避（本次失败后正常进入下一次重试）。
  5. `ProtocolAdapter::parse` 带泛型 `S: SseChunkSource` + RPITIT，trait 本身不是 dyn-compatible；客户端内部用 `enum Adapter` 包四个零大小适配器并实现 `ProtocolAdapter`，在 `match` 中静态委托，避免 `Box<dyn>`/运行期 Map 和堆分配。
  6. `LlmClient::new(LlmClientOptions)` 同时实现 `Default`；`LlmClient` 只存 `HttpTransport`、已解析的默认 retry 上限、`RetryRuntime`，可 `Clone + Send + Sync`，无内部可变状态、无锁、无 spawn。
- 能否用最小代码实现？可以。新增 `core/src/llm/client.rs`、`core/tests/llm_client.rs`；`core/src/llm/retry.rs` 增加 `RetryLimits`（约 10 行）；`core/src/llm/types.rs` 的 `LlmClientOptions` 增加 `retry: RetryLimits` 字段并更新既有类型测试；`core/src/llm/mod.rs` 声明并导出 client 公开类型；0 新依赖、0 新配置键、不改 HTTP/SSE/适配器实现。`client_identity` 与 `image_limits` 是独立支撑模块（各约 50 行，不依赖 `LlmClient`），按“一次只做一件事”留作下一功能单独迁移，不在本次混入。
- 性能是否最好？是当前约束下的最优简单实现：`ProviderApi` 枚举 `match` + 内部 `Adapter` 枚举静态委托（零大小、无 vtable、无 HashMap 查找、无 `Box<dyn>` 堆分配）；请求体每 attempt 只构建并序列化一次（与 TS 一致，重试时需要新鲜 body/headers）；成功路径不创建 `on_retry` 包装、不调用 `to_ascii_lowercase`；流式增量直接经现有适配器回调，不缓存整段文本；回调只在配置时 clone Arc；整个调用链单 future 直接 `.await`，无 channel、无 spawn、无锁；错误路径才做一次小写匹配分配，可忽略。
- 主流 agent harness 是否一致？**客户端编排骨架一致，重试层级按 Moros 契约保留差异**：静态协议分派、消息校验前置、取消透传、流式增量回调、瞬时错误重试与其它 harness 方向一致（Gemini CLI 请求层 `retryWithBackoff` + `onRetry`、Pi/Codex 流式失败可重试）。不对齐部分及理由：
  1. Claude Code 在“流已开始”后不重放请求；Moros 对“流空闲超时/流提前结束”重试整次请求，并通过 `onRetry` 让调用方清空半截文本。独立判断后保留 Moros 行为：LLM 生成在完整响应返回前不执行工具、无外部副作用，重放安全；这类失败在 Pi/Codex/Gemini CLI 也会恢复，属于更完整的流式容错，不照搬 Claude Code 的保守限制。
  2. Pi/DeepSeek 把重试放在 agent/session/持久步骤外层；Moros 把重试放在 `LlmClient` 请求层。独立判断后保留 Moros 契约：`with_retry` 与 `onRetry` 已是既有公开模块契约，请求层重试让上层 loop 更简单；未来 loop 如需要在外层做“持久步骤重试/新 attempt 事件”，仍可在 `CompleteOptions.retry.max_retries=0` 基础上自行编排，不冲突。
  3. `ProviderApi` 封闭枚举使未知协议在请求反序列化阶段就失败，没有 TS 的运行期 `Unsupported LLM protocol: <api>` 文案，这是 Rust 类型系统的编译期保证，属于更好的实现方式。
  4. 客户端标识（`client-identity` / `requestClientHeaders`）与图片预算（`image-limits`）不在本模块内，TS 也在 core/loop 上层使用；留作后续独立功能按五问迁移，本项不提前耦合。

**设计决策（待实现）**

- `retry.rs` 新增 `RetryLimits { pub max_retries: Option<u32>, pub max_delay_ms: Option<u64> }`（`Debug + Clone + Copy + Default + PartialEq + Eq`），在 `llm` 根与 `types` re-export。
- `types.rs` 的 `LlmClientOptions` 增加 `pub retry: RetryLimits`，其余字段不变；更新 `llm_types.rs` 构造与默认断言。
- 新增 `core/src/llm/client.rs`：
  - `CompleteOptions`（`Clone + Default`）：`signal: Option<CancellationToken>`、`retry: RetryLimits`、`on_text` / `on_reasoning: Option<Arc<dyn Fn(&str) + Send + Sync>>`、`on_retry: Option<Arc<dyn Fn() + Send + Sync>>`。
  - `LlmClient`（`Clone`）：`transport: HttpTransport`、`runtime: RetryRuntime`、`default_retry: ResolvedRetry`；`new(options: LlmClientOptions)`、`Default`、`complete(&self, request: &ModelRequest, options: CompleteOptions) -> Result<ModelResponse, ProviderError>`。
  - `adapter_for(api: ProviderApi) -> Adapter` 穷举四个 `ProviderApi`；内部 `enum Adapter` 实现 `ProtocolAdapter` 静态委托（`ProtocolAdapter` 带泛型 `parse`，非 dyn-compatible），`id/endpoint/headers/body/parse` 均转发到对应常量适配器。
  - `is_incomplete_stream_error(error: &ProviderError) -> bool`：大小写不敏感包含 `"stream idle timeout"` 或 `"stream ended before"`。
  - `request_spec(adapter, request) -> Result<HttpRequestSpec, ProviderError>`；body 序列化失败返回不可重试 `ProviderError`。
  - `complete` 内按 attempt 构造回调包装并调用 `transport.with_response` + `adapter.parse`，外层 `with_retry`。
- 更新 `core/src/llm/mod.rs` 导出 `client` 模块与 `CompleteOptions`、`LlmClient`、`RetryLimits`。
- 新增 `core/tests/llm_client.rs` 集成测试（本地 TCP mock server + 注入 sleep/now/random）。

**实现产出（2026-12-19 第三十条完成）**
- 修改 `core/src/llm/retry.rs`：新增 `RetryLimits { max_retries: Option<u32>, max_delay_ms: Option<u64> }`（`Debug + Clone + Copy + Default + PartialEq + Eq`），用于客户端默认与单次调用覆盖重试上限。
- 修改 `core/src/llm/types.rs`：`LlmClientOptions` 增加 `retry: RetryLimits` 字段（对应 TS 构造函数里的 `retry?: Partial<RetryOptions>`），其余字段/derive 不变。
- 新增 `core/src/llm/client.rs`：
  - 公开类型：`StreamDeltaCallback = Arc<dyn Fn(&str) + Send + Sync>`、`RetryNotice = Arc<dyn Fn() + Send + Sync>`、`CompleteOptions { signal, retry, on_text, on_reasoning, on_retry }`（`Clone + Default`）、`LlmClient`（`Clone`，`new` + `Default` + `complete`）。
  - 内部 `enum Adapter` 实现 `ProtocolAdapter`，在四个零大小适配器间静态委托 `id/endpoint/headers/body/parse`；`adapter_for(ProviderApi) -> Adapter` 穷举全部协议。
  - `complete`：先 `validate_messages`（失败映射为不可重试 `ProviderError`，消息保持 `Image data must be valid Base64`）→ `adapter_for` → 合并 `CompleteOptions.retry` 与客户端默认（3 次 / 60_000ms）→ `RetryOptions { cancel: signal.clone(), on_retry: on_retry.map(retry_notice) }` → `with_retry` 包住每次 attempt 的 `request_spec` + `HttpTransport::with_response` + `adapter.parse`。
  - `retry_notice` 只在 `is_incomplete_stream_error`（消息大小写不敏感包含 `stream idle timeout` 或 `stream ended before`）时调用调用方 `on_retry`；HTTP 429/5xx、`Provider request timed out` 等重试不通知。
  - `request_spec` 调适配器 `endpoint/headers/body`，`serde_json::to_string` 序列化 body（失败返回不可重试 `ProviderError`）；每次 attempt 在闭包内 clone `http::HttpTransport`、`CancellationToken` 与回调 `Arc` 后进入 async block，避免 `FnMut` 借用逃逸；`adapter.parse` 接收 `with_response` 交回的 child token（含整体超时取消）。
  - 模块内 3 个单元测试：`adapter_for` 对四个协议 id 全部匹配、`LlmClient`/`CompleteOptions` 的 `Send + Sync + Clone` 编译期断言、`is_incomplete_stream_error` 大小写不敏感正反例。
- 修改 `core/src/llm/mod.rs`：增加 `pub mod client;`，re-export `CompleteOptions`、`LlmClient`、`RetryNotice`、`StreamDeltaCallback` 与 `RetryLimits`。
- 修改 `core/tests/llm_types.rs`：`LlmClientOptions` 构造包含 `retry: RetryLimits` 并断言其值与默认空覆盖。
- 新增 `core/tests/llm_client.rs`：**8 个集成测试**（本地 TCP mock server + 注入 sleep/now/random）覆盖：
  1. `complete_sends_request_streams_text_and_reasoning`：完整 Chat Completions 请求 path、Authorization、Content-Type/Accept/自定义 header、默认 Moros UA、JSON body；SSE 文本/推理增量回调、usage、stopReason 与最终响应。
  2. `retries_incomplete_stream_and_clears_partial_text_on_notice`：首个响应流提前结束 → `on_retry` 清空半截缓冲、延迟 500ms 后第二次请求成功；验证 `on_text` 收到两次 attempt 增量、最终文本为完整新文本。
  3. `does_not_retry_non_retryable_stream_errors`：流 JSON 非法 → 不可重试、不触发 `on_retry`、仅 1 次请求。
  4. `uses_default_three_retries_and_resolves_backoff`：3 次 HTTP 429 后成功；默认 3 次重试、退避延迟 `[500, 1000, 2000]`（固定 random=0.5）、`on_retry` 不触发。
  5. `client_and_per_call_retry_limits_compose`：客户端默认 `max_retries=0` 时 429 立即失败；单次调用覆写 `max_retries=1` + `max_delay_ms=50` 时按 `retry-after-ms=9999` 夹到 50ms 后重试成功。
  6. `validates_messages_before_transport`：非法 Base64 图片在传输前返回不可重试错误，消息保持 `Image data must be valid Base64`，`on_retry` 不触发。
  7. `pre_cancelled_signal_aborts_before_transport`：预取消 token 立即返回不可重试 `Request aborted`，无请求、无重试、无等待。
  8. `cancellation_during_stream_aborts_without_retry`：流式响应已返回部分数据后取消 token → 立即 `Request aborted`、不重试、`on_retry` 不触发、仅 1 次连接。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **329 → 340**（单元 12 → 15，新增 `llm_client` 集成测试 8）。
- 实现踩坑/注意点：
  - `ProtocolAdapter` 的 `parse` 是泛型方法 + RPITIT，不是 dyn-compatible，不能使用 `&dyn ProtocolAdapter` 或 `HashMap<_, Box<dyn ...>>`；改为内部 `enum Adapter` + 静态委托（ZST，零堆分配）。
  - `with_retry` 的闭包约束是 `FnMut() -> Fut`，不能在闭包内把 `&CancellationToken` 等捕获引用直接 `async move` 逃逸；每次 attempt 在闭包内 clone `transport` / `signal` / 回调 `Arc` 后再 move 进 async block，`adapter` 为 Copy。
  - `StreamCallbacks` 借用本地 `FnMut(&str) + Send`：每次 attempt 内部把 `Arc<dyn Fn>` 包装成本地闭包并转成 `&mut dyn FnMut(&str) + Send`，避免为回调额外 `Box` 分配。
  - `with_response` 的 consume 回调交回的 child token 必须传给 `adapter.parse`，整体超时 / 用户取消才能覆盖流解析；`with_retry` 的 cancel 仍使用用户原始 `signal`，超时后仍可正常重试。
  - `MessageValidationError` 在 `complete` 边界映射为不可重试 `ProviderError`，保持统一错误类型与非重试语义；`validate_messages` 在 `with_retry` 之前执行，保证非法消息优先于取消/网络错误。
- 已知差异/限制：
  - `ProviderApi` 封闭枚举使未知协议在反序列化阶段失败，没有 TS 的运行期 `Unsupported LLM protocol: <api>` 文案；新增协议由编译器强制补全 `adapter_for`。
  - `CompleteOptions` 回调使用 `Arc<dyn Fn(&str) + Send + Sync>` 而非可变闭包；需要可变状态的调用方在闭包内部使用 `Mutex` / 原子变量（与 `RetryCallback` 风格一致）。回调只在配置时 clone。
  - `LlmClientOptions` 不包含 `fetch` 注入（HTTP 由 `HttpTransport` + `reqwest` 负责，测试用本机 TCP mock）；其余 `env/now/random/sleep/retry` 与 TS 对齐。
  - `client_identity` 与 `image_limits` 支撑模块尚未迁移，按下一项独立功能处理。

**下一步**：迁移 `llm/client_identity`（客户端 User-Agent 预设，并接入 `core` 的请求头生成）与 `llm/image_limits`（图片体积预算/格式化/稳定省略占位，各按独立功能先调研写五问再实现）；完成阶段 2 全部 `llm/*` 基础能力后进入阶段 3 `tools/*`。

---

## 2026-12-19 · 阶段 2：`llm/client_identity`（`packages/core/src/llm/client-identity.ts` + `core.ts` `requestClientHeaders` → `core/src/llm/client_identity.rs`）

**调研来源**

- 原实现：
  - `packages/core/src/llm/client-identity.ts`（18 行）：`CLIENT_IDENTITIES` 固定六项：`default: ""`、`codex: "codex_cli_rs/0.177.1 (Mac OS 26.3.1; arm64) iTerm.app/3.6.9"`、`"claude-code": "claude-cli/2.1.321 (external, cli)"`、`opencode: "opencode/1.19.6"`、`zcode: "ZCode/4.2.0"`、`antigravity: "antigravity/hub/2.40.0 (aidev_client; os_type=darwin; arch=arm64; cl=1042482837)"`。
  - `packages/core/src/core.ts` 的 `requestClientHeaders(providerHeaders, identity)`（3344-3357 行）：
    - `default`：原样复制配置的 provider headers；若为空返回 `{}`（不写 `headers` 字段），让 `HttpTransport` 决定默认 Moros UA；若配置里已有 UA（任意大小写），继续沿用。
    - 预设值：复制 provider headers，移除所有 `name.toLowerCase() === "user-agent"` 的键，再写入 `"User-Agent": CLIENT_IDENTITIES[identity]`（即使 provider headers 为空也写入该头）。
  - 调用点：`core.ts` 的模型请求模板 `#modelRequest`（2129 行）与供应商连通测试（1718 行）都通过 `requestClientHeaders` 生成 `ModelRequest.headers`，未修改 `provider.headers` 本身。
  - TS 注释明确：这些预设只是让网关把请求呈现为受支持的编程客户端；很多网关还会校验配套 headers、会话 token 或服务端签名，切换标识不保证绕过限制。预设值参考 CLIProxyAPI 与 ZCode 官方仓库默认请求头。
  - 原 TS 无独立 `client-identity.test.ts`；Rust `config/schema.rs` 已有 `ClientIdentity` 枚举（`rename_all = "kebab-case"`，六个值 `default/codex/claude-code/opencode/zcode/antigravity` 与 TS 配置枚举一致）。
- 主流 agent harness 调研：
  - **Pi agent**：`https://pi-doc.com/news` 与 `packages/agent/README.md`（http://raw.githubusercontent.com/earendil-works/pi/main/packages/agent/README.md）：新增请求选项 `identity` / `createModels({ identity })`，可控制 User-Agent（带版本 detailed、short 或自定义）及 OpenRouter/NVIDIA NIM/OpenCode 的 Provider 归属请求头；AgentLoop 将 `DEFAULT_AGENT_IDENTITY`（`attribution: PI_ATTRIBUTION, client: "pi-agent-core"`）与调用方 `identity` 逐字段合并后传给 `streamFunction`。Pi 不是“六选一伪造 UA”的预设模式，而是显式身份对象 + SDK 生成 UA。
  - **Codex**：`codex-rs/core/src/client.rs`（第二十九条调研来源）调用 `codex_login::default_client::default_headers()`，并额外注入 `originator: codex_cli_rs`、`version`、`session-id` 等 Codex 专属头；第三方资料（https://lingtai.ai/en/blog/codex-http-anatomy/、https://www.npmjs.com/package/dsh-custom-header）确认默认 `DEFAULT_ORIGINATOR = "codex_cli_rs"`，UA 形状为 `codex_cli_rs/<version> (<os>; <arch>) <terminal>`。Codex 自身始终以 Codex 身份发出，没有第三方客户端预设。
  - **Claude Code**：官方环境变量/CLI 文档（https://code.claude.com/docs/en/env-vars、https://platform.claude.com/docs/en/cli-sdks-libraries/cli/using）说明可用 `ANTHROPIC_CUSTOM_HEADERS` 注入自定义头；默认请求带 `User-Agent: claude-cli/<version> (external, ...)` 与 `X-App: cli` 等 Claude Code 专属身份头（社区抓包/说明：http://raw.githubusercontent.com/louisphamdev/intact/HEAD/docs/class-a-claude.md）。同样没有第三方预设切换，且身份头不止 UA。
  - **Grok Build**：`crates/codegen/xai-grok-pager/docs/user-guide/11-custom-models.md`（http://raw.githubusercontent.com/xai-org/grok-build/main/crates/codegen/xai-grok-pager/docs/user-guide/11-custom-models.md）：支持全局 `[models].extra_headers` 与每模型 `[model.<id>].extra_headers`，按 header 名大小写不敏感逐键覆盖；环境变量 headers 优先于 extra_headers；推理请求以 `grok-shell/<version>` 自身身份发出，不提供他方客户端预设。
  - **ZCode**：官方仓库（http://raw.githubusercontent.com/zai-org/ZCode/main/README.en.md）与版本日志显示桌面/CLI/Agent 运行时统一自身身份，请求会带 `ZCode/<version> ...` UA 及 `HTTP-Referer`、`X-Title`、`X-ZCode-*` 等配套头（第三方包 https://www.npmjs.com/package/pi-zcode-headers 记录）；Moros 的 `zcode` 预设只覆盖 UA，是一个固定的兼容值。
  - **DeepSeek Harness**：`llm-deepseek` / `llm-pi-ai` 走 OpenAI / Anthropic 兼容 provider 配置，支持自定义 provider headers，不内置他方客户端 UA 预设；默认由自己的 provider client/适配器决定身份。
- 结论：主流 harness 在“客户端标识”上的共性是：**默认如实标识自己，显式配置的自定义 headers 优先且按 header 名大小写不敏感覆盖，不把身份硬编码散落在各 adapter 里**。Pi 把 identity 做成结构化配置，Codex/Claude Code/Grok/ZCode 都用自己固定身份 + 专属头；Moros 的“六选一 UA 预设”是面向第三方网关兼容的产品设定（TS 注释已说明只换 UA 不保证绕过校验），Rust 保留预设值原文与覆盖规则，不扩成配套头注入，也不按运行时平台动态生成 UA（固定快照正是为了稳定匹配网关期望版本）。

**五问结论**

- 是否做复杂了？不复杂。只有“身份 → UA 字符串”的穷举映射和“把身份应用到 provider headers”的纯函数；不引入 HeaderMap 转换、不引入运行期字符串注册表、不新增配置键/UI、不改 `HttpTransport` 的默认 UA 逻辑（`default` 仍留给 `HttpTransport` 决定）。
- 有没有更好的实现方案？有：
  1. 不照搬 TS 的字符串键对象；直接复用已有 `ClientIdentity` 枚举，用 `pub const fn client_identity_user_agent(identity: ClientIdentity) -> &'static str` 穷举 `match`。新增枚举值时编译期强制补全；返回 `&'static str` 零分配。
  2. `pub fn request_client_headers(provider_headers: &BTreeMap<String, String>, identity: ClientIdentity) -> Option<BTreeMap<String, String>>`：
     - `Default`：`provider_headers.is_empty()` 返回 `None`（对应 TS `{}`，不写 `headers` 字段，让 `ModelRequest` 序列化省略）；否则 `Some(provider_headers.clone())`，保留配置里的任意 UA。
     - 预设值：新建 `BTreeMap`，单次遍历复制非 UA 头；用 `name.eq_ignore_ascii_case("user-agent")` 大小写不敏感剔除旧 UA（HTTP header 名按 ASCII 大小写不敏感匹配，且避免 `to_ascii_lowercase` 分配）；插入 `"User-Agent"` → 固定 UA；返回 `Some`。输入 `provider_headers` 不被修改，对齐 TS “复制一份并覆盖，不改 provider.headers”。
  3. 返回 `Option<BTreeMap<...>>` 而不是裸 map，保留“默认且无自定义头时不设置 `headers`”的省略语义；未来 `ModelRequest` 构造处直接 `headers: request_client_headers(&provider_headers, config.client_identity)`。
  4. 在 `llm/client_identity.rs` 重新导出 `ClientIdentity` 方便调用方从 llm 路径拿到类型（底层仍用 `config::schema::ClientIdentity`，不重复定义枚举）。
- 能否用最小代码实现？可以。新增 `core/src/llm/client_identity.rs`（约 65 行）与 `core/tests/llm_client_identity.rs`；`core/src/llm/mod.rs` 增加 `pub mod client_identity;` 与函数 re-export；0 新依赖、0 新配置键、不动 `config/schema` 或 `HttpTransport`。
- 性能是否最好？是：`client_identity_user_agent` 是 `const fn` 穷举 `match`，返回静态字符串，无分配、无分支表之外开销；`request_client_headers` 预设路径单次遍历 + 仅克隆保留的 header，UA 匹配不分配小写字符串；`Default` 路径直接 `BTreeMap::clone`（`ModelRequest` 需要 owned headers）；仅 `Some` 时分配新 map，`Default + 空` 零分配。无锁、无 I/O、无正则。
- 主流 agent harness 是否一致？**核心原则一致，产品形态保留 Moros 契约**：
  - 一致处：默认如实标识（`default` 不写 UA，沿用 provider headers 或 Moros UA，与 Codex/Claude/Grok/ZCode/DeepSeek 默认用自身身份一致）；显式 provider headers 优先、按 header 名大小写不敏感覆盖 UA，与 Grok Build 的 extra_headers 大小写不敏感逐键覆盖一致；身份选择集中在请求构造层，不散落在各协议 adapter，与 Pi 在 stream 边界合并 identity 一致。
  - 差异及判断：Pi 用结构化 `identity` 对象并联动 Provider 归属头，Codex/Claude/Grok/ZCode 使用自身固定身份 + 多个专属头；Moros 的六项固定 UA 预设是兼容第三方网关的产品功能，保留原文与固定版本快照，不动态生成 UA、不注入配套头（配套头属于各客户端的额外协议/鉴权约定，且 TS 注释明确不保证绕过限制）。`BTreeMap` 会对 headers 按 key 排序（TS 保留插入顺序，`User-Agent` 最后插入），HTTP header 顺序无语义影响，后续转 `HeaderMap` 也不依赖顺序。

**设计决策（待实现）**

- 新增 `core/src/llm/client_identity.rs`：
  - `pub use crate::config::schema::ClientIdentity;`
  - `pub const fn client_identity_user_agent(identity: ClientIdentity) -> &'static str` 返回六个固定 UA，`Default` 返回 `""`。
  - `pub fn request_client_headers(provider_headers: &BTreeMap<String, String>, identity: ClientIdentity) -> Option<BTreeMap<String, String>>` 按上述规则生成请求 headers。
- 更新 `core/src/llm/mod.rs`：声明 `pub mod client_identity;`，re-export `client_identity_user_agent`、`request_client_headers`。
- 新增 `core/tests/llm_client_identity.rs`：六项 UA 精确值；`Default` 空/非空 provider headers；预设覆盖多大小写 UA 并保留其他头、不修改入参；六个预设逐一验证 `request_client_headers` 输出；`ClientIdentity` serde 字段与 kebab-case 值对齐配置。
- 日志进度表与本节实现产出待补。

**实现产出（2026-12-19 第三十一条完成）**
- 新增 `core/src/llm/client_identity.rs`：
  - `pub use crate::config::schema::ClientIdentity;`（复用既有 kebab-case 枚举，不重复定义）。
  - `pub const fn client_identity_user_agent(identity: ClientIdentity) -> &'static str`：六个固定 UA 原文（`default` 空串、`codex`、`claude-code`、`opencode`、`zcode`、`antigravity`），编译期 `match`、零分配。
  - `pub fn request_client_headers(provider_headers: &BTreeMap<String, String>, identity: ClientIdentity) -> Option<BTreeMap<String, String>>`：`default` 空返回 `None`、非空原样 clone；预设值单次遍历复制非 UA 头（`eq_ignore_ascii_case("user-agent")` 大小写不敏感剔除旧 UA）、插入 `"User-Agent"` 预设值并返回 `Some`；不修改传入的 provider headers。
  - 模块内 1 个单元测试确认 `default` 为空、其它五预设非空。
- 修改 `core/src/llm/mod.rs`：增加 `pub mod client_identity;`，re-export `ClientIdentity`、`client_identity_user_agent`、`request_client_headers`。
- 新增 `core/tests/llm_client_identity.rs`：**6 个集成测试**覆盖：
  1. `client_identity_user_agents_match_fixed_presets`：六项 UA 与 TS 原文逐字相等。
  2. `default_identity_preserves_provider_headers_or_omits_empty`：空 provider headers → `None`；非空（含自定义 `user-agent`）原样保留。
  3. `preset_identity_replaces_user_agent_case_insensitively_without_mutating_input`：同时存在 `user-agent` / `USER-AGENT` / `User-Agent` 时全部剔除并只保留一个 `"User-Agent"`；保留 `authorization`、`X-Test`；入参不变。
  4. `every_preset_sets_user_agent_even_with_empty_provider_headers`：五个预设对空 provider headers 都返回仅含 `User-Agent` 的 map。
  5. `every_preset_keeps_non_user_agent_headers`：五个预设保留非 UA 自定义头且 UA 唯一。
  6. `client_identity_serde_matches_config_values`：六项枚举值与配置契约 `default/codex/claude-code/opencode/zcode/antigravity` 序列化/反序列化一致。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **340 → 347**（单元 15 → 16，新增 `llm_client_identity` 集成测试 6）。
- 实现踩坑/注意点：
  - `ClientIdentity` 在阶段 1 `config/schema` 已按 TS 配置枚举落地；本次直接复用并 re-export，避免出现两套身份枚举。
  - 用 `eq_ignore_ascii_case` 代替 `to_ascii_lowercase() == "user-agent"`，不产生临时字符串；同时匹配 HTTP header 名为 ASCII 大小写不敏感语义。
  - 返回 `Option<BTreeMap>` 保留 TS `{}` 的“省略 headers 字段”语义；`Default` 非空时 clone 才分配。
  - `request_client_headers` 尚未被 `core.rs` 调用（`core.ts` 的 `#modelRequest` / 连通测试对应 Rust 服务层尚未迁移）；后续模型请求构造层直接使用该函数，不要在各服务里重复实现 UA 覆盖逻辑。
- 已知差异/限制：
  - 与 TS 一致只覆盖 `User-Agent`，不注入 Codex 的 `originator`、Claude 的 `X-App`、ZCode 的 `X-ZCode-*`、Grok 的 `x-grok-*` 等配套身份头；TS 注释已明确预设只是让请求呈现为对应客户端，不保证绕过网关校验。
  - Rust `BTreeMap` 会按 key 排序 headers（TS 对象保留插入顺序，UA 在末尾追加）；HTTP header 顺序无语义影响，后续转发 `HeaderMap` 不依赖顺序。
  - `client_identity_user_agent` 返回固定快照字符串，不按当前 OS/运行时动态生成，保持与 TS 预设值逐字一致。

**下一步**：迁移 `llm/image_limits`（图片体积预算、Base64 字节估算、可读格式化与稳定省略占位；先按固定流程调研写五问再实现），之后阶段 2 `llm/*` 基础支撑模块全部完成，进入阶段 3 `tools/*`。

---

## 2026-12-19 · 阶段 2：`llm/image_limits`（`packages/core/src/llm/image-limits.ts` → `core/src/llm/image_limits.rs`）

**调研来源**

- 原实现：
  - `packages/core/src/llm/image-limits.ts`（43 行）：3 个常量 `MAX_IMAGE_BYTES = 8 * 1024 * 1024`（单张原始字节）、`MAX_IMAGE_BYTES_PER_REQUEST = 20 * 1024 * 1024`（单次请求所有图片原始字节）、`MAX_IMAGES_PER_REQUEST = 8`（单次请求图片张数）；4 个纯函数：
    - `imageByteLength(data) = Buffer.byteLength(data, "base64")`：按 Base64 字符数估算解码后的原始字节，不解码、不分配缓冲区。
    - `formatImageBytes(bytes)`：`<1024` → `${bytes} B`；`<1 MiB` → `(bytes/1024).toFixed(1) + " KB"`；其余 → `(bytes/1048576).toFixed(1) + " MB"`。
    - `imageOmittedPlaceholder(mediaType, bytes)`：固定文本 `[image omitted: ${mediaType}, ${formatImageBytes(bytes)} — dropped to keep the request within the image budget]`（em dash U+2014；无时间戳/序号，保证后续每轮占位文本相同、prompt cache 前缀稳定）。
  - 调用点：`session/image-file.ts` 与 `session/image-url.ts` 用 `MAX_IMAGE_BYTES` + `formatImageBytes` 做附件入口校验；`core.ts` / `desktop/src/main/core-host.ts` 用 `MAX_IMAGES_PER_REQUEST`、`MAX_IMAGE_BYTES_PER_REQUEST`、`formatImageBytes` 做消息级校验；`loop/image-budget.ts` 用 `imageByteLength` 估算体积、把超预算旧图替换为 `imageOmittedPlaceholder` 文本部件（最新一张无条件保留，一旦放不下就整段截断，不允许更旧的小图插队）；`loop/message-replay.ts` 用元数据 `bytes` 生成占位，避免为被裁掉的旧图读附件/解码。
  - TS 测试：`packages/core/tests/image-budget.test.ts` 只断言占位以 `"[image omitted"` 开头（`image-limits.ts` 本身无专用测试）；`packages/core/tests/message-replay.test.ts` 断言包含 `"image omitted"`。Rust 侧补全精确文本和边界测试。
  - Node.js `lib/buffer.js`（https://github.com/nodejs/node/blob/main/lib/buffer.js）：`Buffer.byteLength(str, "base64")` 的 `base64ByteLength(str, bytes)` 只按 JS 字符串长度（UTF-16 code unit 数）计数，先看末尾是否为 `=` 并最多减 2 个 padding，再 `(bytes * 3) >>> 2`；**不校验 Base64 字母表、不解码**。本机 Node 实测边界：`"" -> 0`、`"A" -> 0`、`"AA" -> 1`、`"AA==" -> 1`、`"AAA=" -> 2`、`"AAAA" -> 3`、`"AA==AA==" -> 4`、`"==" -> 0`、`"====" -> 1`、`"AB CD" -> 3`、`"!!!" -> 2`、`"é" -> 0`、`"😀" -> 1`。
  - Node `Number.prototype.toFixed(1)`：输入是整数 `/ 1024` 或 `/ 1048576`（二进制精确的 dyadic rational），遇 `.x5` 平局按 ECMAScript `toFixed` 规则取更大的十进制结果（如 `1.25 -> "1.3"`、`1.75 -> "1.8"`），与 Rust `format!("{:.1}")` 的 ties-to-even（`1.25 -> "1.2"`）不同，必须显式对齐。
- 主流 agent harness 调研：
  - **Pi agent**：官方 Models Configuration（https://pi.dev/docs/latest/models-configuration#input-limits）：`inputLimits.images` 是模型级配置，包含 `resize.maxWidth/maxHeight/maxBytes/jpegQuality`（`maxBytes` 指 Base64 编码后的 payload 字节上限，默认约 2000x2000、4.5 MiB）以及 `images.maxPerMessage` / `images.maxPerRequest`；`@earendil-works/pi-durable` 文档（https://www.npmjs.com/package/@earendil-works/pi-durable）说明图片进入会话历史前按 resize profile 处理，默认 2000x2000、4.5MB Base64，缩图在入历史时做一次，避免每轮重编码；第三方 `@parcha/pi-vision` 文档显示 Claude 请求 cap 约 20 MiB 减去 1 MiB headroom（19 MiB），按模型选择最严格限制。
  - **Codex**：`codex-rs/utils/image/src/lib.rs`（http://raw.githubusercontent.com/openai/codex/main/codex-rs/utils/image/src/lib.rs）在客户端入历史前 resize/重编码：`MAX_DIMENSION = 2048`、`HIGH_DETAIL` 限制 2048px / 2500 patches、`ORIGINAL_DETAIL` 6000px / 10000 patches、`MAX_SANITIZED_IMAGE_BYTES = 79 MiB`、`MAX_PROMPT_IMAGE_INPUT_BYTES = 1 GiB` 仅作病态输入 sanity guard、另有 64 MiB 图片缓存；`view_image` 工具（http://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/view_image.rs）在读取时先校验原图/尺寸，再由 history 统一 resize；OpenAI 图像文档的 API 侧上限为单请求 512MB / 1500 张（客户端预算远小于 API 上限）。
  - **Claude Code / Anthropic API**：官方 Vision 文档（https://platform.claude.com/docs/en/build-with-claude/vision）：API 单请求 100 张（200k 上下文模型）/600 张（其余模型）、单图 Base64 上限 10 MB（Bedrock 5 MB）、单图尺寸 8000x8000px（>20 张时收紧到 3000px/2000px），标准端点请求体 32 MB；Claude Code 本身没有独立的“固定 8 张/20MB”常量，直接受平台上限约束，靠发送前压缩/缩放控制体积（社区实测 Claude Code 会在本地缩小大图）。
  - **Grok Build / xAI**：xAI 官方模型文档（https://docs.x.ai/docs/models）与 Grok API 图像理解文档（https://grok-api.apidog.io/image-understanding-934095m0）给出单图 10MiB（新文档 20MiB）、图片数量不限、支持 jpg/jpeg/png、服务端按 448x448 tile 计 token；Grok Build 仓库未检索到独立的 harness 侧图片张数/请求预算实现（其 `extra_headers`/模型配置文档不含图片预算字段），本地预算暂按 API 上限理解。
  - **ZCode**：官方 Connect Models 文档（https://zcode.z.ai/en/docs/configuration#image-input）：按模型 `Input types` 决定是否发送图片；当模型不支持 image 时，ZCode 在发送请求前移除图片并替换为文本 notice，而不是把图片原样发给模型——与 Moros “超预算旧图替换为固定文本占位”的 harness 侧降级思路一致；未公开固定字节预算常量。
  - **DeepSeek Harness / DeepSeek API**：DeepSeek 官方图像理解文档（https://api-docs.deepseek.com/zh-cn/guides/vision/）：请求体 48 MiB、单张 Base64/URL 图片上限 32 MiB、Files API 单图 64 MiB、单请求最多 600 张、请求图片总量 64 MiB（含 file_id 最高 200 MiB）、单边最长 8192px（≥15 张时 4096px）；社区 dsh 插件文档（https://www.npmjs.com/package/@x1a0f3n9/dsh-attachment-local）显示 harness/adapter 侧另设更小的本地预算（如 `llm-deepseek` 的 `maxRequestImageBytes` 20 MiB、附件预检 3.5 MiB/图、100 MiB/消息），说明主流做法是**客户端预算显著小于供应商 API 硬上限**。
- 结论：主流 harness 共性是“**在图片进入长会话/请求前做客户端侧预算控制**”：Pi 用模型级 `inputLimits`（张数 + Base64 payload 字节 + resize profile），Codex 在入历史时按尺寸/patch 上限缩图并缓存，ZCode 在不支持图片时用文本 notice 替换，DeepSeek adapter 设置低于 API 限额的本地预算；Claude API/Codex API/DeepSeek API 的硬限制都远大于日常推荐预算。Moros 的固定 8 张 / 20 MiB 原始字节 / 8 MiB 单图 + 固定文本占位属于同一类 harness 侧策略，数值更保守、跨供应商统一，适合当前单机桌面端；模型级可配置 `inputLimits`（Pi 风格）更灵活但会引入配置 schema 与 model catalog 变更，留待后续模型能力体系再评估，本次保持 TS 契约常量与文案不变。

**五问结论**

- 是否做复杂了？不复杂。原功能只有 3 个常量和 3 个纯函数，没有 I/O、状态或第三方依赖；Rust 不需要引入 Base64 解码库，也不应为了“精确”去分配解码缓冲区。
- 有没有更好的实现方案？
  1. `image_byte_length(&str) -> usize` 精确复刻 Node `Buffer.byteLength(data, "base64")` 语义：不校验/解码 Base64；长度按 UTF-16 code unit 计算（ASCII 快速走 `data.is_ascii()` + `len()`，非 ASCII 用 `encode_utf16().count()` 对齐 JS `str.length`）；末尾最多去掉两个 `=` padding（只检查最后两个 UTF-16 code unit，与 Node 公式一致）；最后 `(units * 3) / 4`。这样既保持与 TS 行为逐字节一致（含非法输入/空白/Unicode 边界），又不分配大缓冲区；正常 Base64 图片只做一次 ASCII 判定 + O(1) 长度计算。
  2. `format_image_bytes(usize) -> String` 不用浮点 `format!("{:.1}")`（Rust ties-to-even 与 JS `toFixed(1)` 的 .x5 平局不同，已验证 `1280` JS 为 `1.3 KB` 而 Rust 为 `1.2 KB`），改用整数 tenths 计算：`tenths = (bytes * 10 + divisor / 2) / divisor`（u128 防溢出），按 `KB`（1024）/`MB`（1048576）分支输出 `format!("{}.{} {unit}", tenths / 10, tenths % 10)`，与 JS 的二进制精确值 + half-up 结果一致，零浮点误差。
  3. `image_omitted_placeholder(ImageMediaType, usize) -> String` 复用现有 `adapter::shared::image_media_type_mime` 映射 MIME，避免再写一份 `match`；固定模板保持 em dash `—`（U+2014）和原有英文文案，无任何动态序号/时间戳，保证 prompt cache 前缀稳定。
  4. 类型选择 `usize`：`image_byte_length` 返回长度、预算常量用于 slice/vec 尺寸判断都是 `usize`；`UserInputImage.bytes` 目前是 `u32`，未来 `message-replay` 调用处显式 `usize::try_from` 或 `as usize`（8MB 在 32/64 位都安全）；不把常量做成泛型或新结构体，保持最小 API。
- 能否用最小代码实现？可以。新增 `core/src/llm/image_limits.rs`（约 90 行，含注释）+ `core/tests/llm_image_limits.rs`；`core/src/llm/mod.rs` 增加 `pub mod image_limits;` 与 3 个常量 + 3 个函数 re-export；0 新依赖、0 配置变更、0 修改其他模块。
- 性能是否最好？是：全部纯函数、无锁、无 I/O、无正则、无 Base64 解码/分配；`image_byte_length` 对正常 ASCII Base64 只做 `is_ascii()` 快速扫描（底层按字批量检查）和 O(1) 长度/末尾字节判断，不复制字符串；`format_image_bytes` 和 placeholder 仅在错误信息或图片被裁剪时调用，一次小字符串格式化即可；占位文案固定字符串结构便于缓存。
- 主流 agent harness 是否一致？**设计方向一致（harness 侧前置预算 + 文本降级 / 稳定占位），具体数值保留 Moros 契约**：
  - 一致处：Pi/Codex/DeepSeek 都在客户端设置低于供应商上限的请求预算（Pi 模型级 `maxPerMessage/maxPerRequest/resize.maxBytes`；Codex 入历史 resize + 图片缓存；DeepSeek adapter 20MiB 等）；ZCode 在不能发送图片时用文本 notice 替换；Moros 的“最近优先保留、超出预算旧图换固定文本占位、最新一张永远保留”符合 harness 正确逻辑——不让旧图挤掉新图，也不让“更旧但更小”的图插队，并向模型明确标注此处原有图片被省略。
  - 差异及判断：Pi 是模型级配置且 `resize.maxBytes` 量的是 Base64 编码后大小，Moros 当前是全局固定常量且量原始字节；Claude API 单图 10MB Base64 对应约 7.5MB 原始字节，Moros 单图 8MiB 原始字节（约 10.67MB Base64）理论上可能超过 Claude API 硬上限，但 Moros 的 8MiB/20MiB/8 张是产品既有契约且多数供应商（xAI 20MiB、DeepSeek 32MiB、Codex 1GiB sanity）更宽松，不能在本功能里擅自修改常量破坏 TS 错误文案/前端校验；后续接入 model catalog 时可参考 Pi 的 `inputLimits` 按模型叠加更严格上限。本次保持常量、估算函数与占位文案与 TS 逐字一致。
  - 文档/估算口径差异：Node `Buffer.byteLength("base64")` 只按字符长度粗估（不验证字母表），Moros 保留这一语义用于预算（输入校验另有 `validate_messages` 严格校验 Base64）；Rust 实现用 UTF-16 长度 + padding 规则精确对齐 Node，避免用 `base64` crate 解码造成额外内存与性能开销。

**设计决策**

- 新增 `core/src/llm/image_limits.rs`：
  - `pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;`
  - `pub const MAX_IMAGE_BYTES_PER_REQUEST: usize = 20 * 1024 * 1024;`
  - `pub const MAX_IMAGES_PER_REQUEST: usize = 8;`
  - `pub fn image_byte_length(data: &str) -> usize`：精确对齐 Node `Buffer.byteLength(data, "base64")`（UTF-16 长度、最多两个尾部 `=` padding、`floor(units * 3 / 4)`；不解码、不校验、不分配）。
  - `pub fn format_image_bytes(bytes: usize) -> String`：`B/KB/MB` 三档，KB/MB 用整数 tenths half-up 对齐 JS `toFixed(1)`。
  - `pub fn image_omitted_placeholder(media_type: ImageMediaType, bytes: usize) -> String`：复用 `image_media_type_mime`，输出固定 U+2014 文案。
- 更新 `core/src/llm/mod.rs`：声明 `pub mod image_limits;`，re-export 三个常量与三个函数。
- 新增 `core/tests/llm_image_limits.rs`：常量值；Base64 原始字节长度（1..6 字节、padding）；Node `Buffer.byteLength` 边界（空串、单字符、异常 padding、空格/非法字符、Unicode UTF-16）；`format_image_bytes` 的 B/KB/MB 分支边界；`.x5` half-up 舍入（1280→1.3 KB、1310720→1.3 MB 等）；`1048575→1024.0 KB`、`1048576→1.0 MB`、`8MiB→8.0 MB`、`20MiB→20.0 MB`；四种 MIME 的 placeholder 精确文本与固定 em dash；由 Base64 长度估算 + 占位文案联动的端到端用例。

**实现产出（2026-12-19 第三十二条完成）**

- 新增 `core/src/llm/image_limits.rs`：
  - 常量：`pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;`、`pub const MAX_IMAGE_BYTES_PER_REQUEST: usize = 20 * 1024 * 1024;`、`pub const MAX_IMAGES_PER_REQUEST: usize = 8;`。
  - `pub fn image_byte_length(data: &str) -> usize`：ASCII 快速路径 `data.len()`，非 ASCII 用 `encode_utf16().count()` 对齐 JS 字符串长度；末尾最多去掉两个 `=` padding；最后 `units * 3 / 4`；不解码、不校验、不分配。
  - `pub fn format_image_bytes(bytes: usize) -> String`：`B` / `KB` / `MB` 三档；KB/MB 用 `u128` 计算整数 tenths（`(bytes * 10 + divisor / 2) / divisor`），`format!("{}.{} {unit}", tenths / 10, tenths % 10)`，避免浮点 ties-to-even 与 JS `toFixed(1)` 不一致。
  - `pub fn image_omitted_placeholder(media_type: ImageMediaType, bytes: usize) -> String`：复用 `adapter::shared::image_media_type_mime` 输出 MIME，固定 U+2014 em dash 文案，无时间戳/序号。
- 修改 `core/src/llm/mod.rs`：新增 `pub mod image_limits;`，re-export `MAX_IMAGE_BYTES`、`MAX_IMAGE_BYTES_PER_REQUEST`、`MAX_IMAGES_PER_REQUEST`、`format_image_bytes`、`image_byte_length`、`image_omitted_placeholder`。
- 新增 `core/tests/llm_image_limits.rs`：**7 个集成测试**覆盖：
  1. `image_constants_match_ts_contract`：3 个常量精确值。
  2. `image_byte_length_matches_base64_raw_sizes`：原始 0..6 字节 Base64 长度估算（含 `1`/`2` 字节补 `=`）。
  3. `image_byte_length_matches_node_buffer_base64_semantics`：25 项 Node `Buffer.byteLength(data, "base64")` 边界，含异常 padding（`"="`/`"=="`/`"===="`/`"A==="`/`"AAA==="`）、内部 padding、空白/非法字符、`é`/`😀` UTF-16 长度。
  4. `format_image_bytes_uses_b_kb_mb_thresholds`：B 边界、`1023→1023 B`、`1024→1.0 KB`、`1048575→1024.0 KB`、`1048576→1.0 MB`、8 MiB/20 MiB 常量格式。
  5. `format_image_bytes_rounds_half_up_like_js_to_fixed`：JS `toFixed(1)` 平局与近边界值（`1280→1.3 KB`、`2304→2.3 KB`、`1310720→1.3 MB`、`1835008→1.8 MB` 等 10 项），锁定不与 Rust `{:.1}` ties-to-even 混淆。
  6. `image_omitted_placeholder_matches_exact_text_for_every_media_type`：PNG/JPEG/WebP/GIF 四种 MIME 的 placeholder 逐字精确文本。
  7. `image_omitted_placeholder_uses_estimated_byte_length_and_stays_stable`：1708 字符 Base64（1707 个 `A` + `=`）估出 1280 原始字节 → placeholder 显示 `1.3 KB`，重复调用结果完全一致，并断言包含 U+2014。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **347 → 354**（新增 `llm_image_limits` 集成测试 7，单元测试保持 16）。
- 实现踩坑/注意点：
  - Node `Buffer.byteLength(str, "base64")` 并不“按 Base64 解码长度”严格计算：只看 JS 字符串的 UTF-16 code unit 数，且只削减末尾最多两个 `=`，不校验字母表、不忽略空白。Rust 实现按本机 Node 实测结果逐项对齐（包括 `"====" -> 1`、`"AA==AA==" -> 4`、`"é" -> 0`、`"😀" -> 1`）；`validate_messages` 仍负责严格 Base64 校验，二者职责分离。
  - JS `Number.prototype.toFixed(1)` 在二进制精确值 `.x5` 平局时向远离零方向舍入（`1.25 -> 1.3`），Rust `{:.1}` 默认 ties-to-even（`1.25 -> 1.2`）；用整数 tenths + half-up 完全避开浮点格式化，并覆盖 KB/MB 两档所有边界。
  - `ImageMediaType` 没有 `Display`，复用 `adapter::shared::image_media_type_mime` 得到与 serde wire 值一致的 MIME（`image/png` 等），避免在 image_limits 再维护一份映射。
  - `MAX_IMAGE_BYTES` 是原始字节预算（Base64 估算去 padding 后的字节）；`UserInputImage.bytes` 在事件模型中是 `u32`，后续 `message-replay` 调用 `image_omitted_placeholder` 时需要显式转换到 `usize`（8 MiB/20 MiB 范围内 32 位安全）。
- 已知差异/限制：
  - 与 TS 一样，`image_byte_length` 对非 ASCII 字符按 UTF-16 code unit 长度计算而非 UTF-8 字节数（仅为了逐字节对齐 Node 行为；合法图片 Base64 全为 ASCII，走 `is_ascii()` 快速路径）。
  - 当前预算为全局固定常量（8 MiB/20 MiB/8 张），未像 Pi `inputLimits` 那样做模型级配置；Claude API 单图 10 MB Base64（约 7.5 MiB 原始字节）比 `MAX_IMAGE_BYTES` 略严格，后续若引入 model catalog/输入限制可再按模型叠加更严格上限，本次保持 TS 契约不变。
  - 与 TS 相同，`image_byte_length` 对极大字符串（>1.43 GB）不模拟 Node `(bytes * 3) >>> 2` 的 32 位回绕；图片预算场景（≤20 MiB）无影响。

**下一步**：阶段 2 的 `llm/*` 基础支撑模块全部完成；进入工具层阶段（按方案与既有进度继续 `tools/*`，先迁 `output_collector` 等运行时基础，再逐个内置工具；每个功能仍先调研写五问再实现）。

---

## 2026-12-19 · 阶段 3：`tools/output_collector`（`packages/core/src/tools/output-collector.ts` → `core/src/tools/output_collector.rs`）

**调研来源**

- 原实现：
  - `packages/core/src/tools/output-collector.ts`（154 行）：3 个常量 `DEFAULT_SPILL_THRESHOLD = 32 KiB`、`SPILL_READBACK_MAX_BYTES = 64 KiB`、`READ_RESULT_MAX_BYTES = 16 KiB`；私有 `PREVIEW_HEAD_BYTES = 2 KiB`、`PREVIEW_TAIL_BYTES = 1 KiB`、默认 `maxBytes = 16 MiB`。
  - `OutputCollector({ threshold, directory?, name, maxBytes? })`：`write(chunk)` 按顺序收集；未超 `threshold` 时留在内存；`byteLength > threshold` 且 `threshold > 0` 且配置了 `directory` 时落盘（文件名 `${name 清洗为 [A-Za-z0-9_-]}-${randomUUID()}.log`，递归创建目录、`wx` 排他创建），把已累积文本写入后后续块串行追加；每块接受量受 `maxBytes` 限制，超出时用 `utf8BoundaryEnd` 回退到 UTF-8 字符边界并置 `truncated`；同时维护头 2 KiB / 尾 1 KiB 预览、换行计数和末尾是否换行。
  - `finish()`：有 spill 文件时执行 `sync()`、关闭文件，返回模型可见的 `text`（spill notice，见下）、`spillPath`、`truncated`；无文件时返回累积文本（若 `truncated` 追加 `\n[Output truncated at the configured safety limit.]`）。
  - spill notice 固定格式：
    - `Full output saved to ${path} (${lines} lines, ${byteLength} bytes)\n`
    - `Preview (first 2 KB, then last 1 KB):\n${head}` +（tail 非空时 `\n...\n${tail}`）+（truncated 时 `\n[Output truncated at the configured safety limit.]`）+ `\n`
    - `[Read the file with the read tool when the preview is not enough; offset is a line number and one read returns at most 16 KiB.]`
  - 行数计算：`byteLength === 0 ? 0 : lineBreaks + (endsWithNewline ? 0 : 1)`（按字节统计 `0x0A`，不在多字节字符边界上解码）。
  - 依赖 `packages/core/src/tools/tool-utils.ts` 的 `utf8BoundaryEnd/utf8BoundaryStart`：截断/预览按 UTF-8 字节封顶并落在字符边界上，避免半个汉字/代理对变成 U+FFFD；`truncateUtf8` 本次不迁移（属于 `tool_utils` 功能）。
  - 调用点：`harness/pipeline.ts` 创建 collector（`readingSpill` 或 `background_logs` 时 `threshold=0`，回读 spill 时 `maxBytes=SPILL_READBACK_MAX_BYTES`）；工具流式 `writeOutput` 与最终 `result.content` 都写入 collector；`collected.spillPath` 作为结构化通道写入 `tool.result` 事件的 `spillPath`，`truncated` 写入 `truncated`；`tools/builtins/read.ts` 使用 `READ_RESULT_MAX_BYTES` 控制单次返回；`config/schema.ts` 的 `spillThreshold` 默认值 32 KiB 与 `DEFAULT_SPILL_THRESHOLD` 对齐。
  - TS 测试 `packages/core/tests/tool-output-collector.test.ts`（4 个）：未超阈值原样返回不落盘；超阈值落盘且 notice 含 `(200 lines, ${bytes} bytes)`、头部行、尾部行、不含中段行、含 `read`，文件内容与原始 body 一致；无结尾换行时行数不多算；`threshold=0, maxBytes=2048` 时截断且总输出 `<2200` 字节。`harness/pipeline-spill.test.ts` 验证普通文件落盘带 `spillPath`、读取 spill 文件时不二次落盘并受 64 KiB 回读上限约束。
- 主流 agent harness 调研：
  - **Claude Code**：官方 Tools reference（https://code.claude.com/docs/en/tools）：Bash 命令输出会流式写入工作文件，超过 5 GB 杀掉进程；结果视为成功时默认内联约 30,000 字符，超过则把文件保存到 session 目录（超过 64 MiB 截断）并给模型“文件路径 + 最多前 2,000 字符预览”，需要其余内容时由模型自行 read/search；失败结果内联约 10,000 字符，超出则给同窗口的头尾摘录且不给文件路径。`BASH_MAX_OUTPUT_LENGTH` 默认 30,000（上限 150,000）控制回读窗口，`bashOutputMaxChars` 可调成功内联上限（最高 128,000）。
  - **Codex**：`codex-rs/core/src/tools/context.rs`（http://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/context.rs）：引入 `codex_utils_output_truncation::{TruncationPolicy, truncate_function_output_payload, with_serialization_allowance}`；`ExecCommandToolOutput` 保存 `raw_output`（未截断的原始收集结果）与 `truncation_policy`，模型可见输出经 `TruncatedOutputWithPolicy::render(Some(policy), original_token_count)` 生成，并带 `Original token count` 等响应头；`McpToolOutput` 在 history 用 token 预算截断。Codex 配置文档（`tool_output_token_limit`）默认约 12,000 tokens 保存每个工具输出（每 token 约 4 字节估算，约 48 KB）。其策略是“原始输出保留在内存、模型侧按 token/字节预算截断（社区记录为中间省略、保留头尾）”，不是必须落文件。
  - **Pi agent**：Pi 官方 changelog 1.6.1（https://pi.dev/changelog/releases/1.6.1）记录 bash 工具被截断的输出保存到临时文件，并在保存失败时通过 `full_output_error` / `fullOutputError` 告知模型与 TUI“被截断但没有保存文件”；`pi-output-limits` 文档（https://www.npmjs.com/package/pi-output-limits）说明 Pi 内置工具自身按 2000 行 / 50KB（先到者）硬上限截断，bash 合并 stdout+stderr 做尾部截断并保存完整输出到临时文件。
  - **Grok Build**：Release notes（Build 1.0.91，https://patchbot.io/games/grok/articles/2355-build-1090-1092）记录直接 MCP 工具调用会对超大结果做截断并 spill 到文件；0.2.92（https://www.havoptic.com/r/grok-build-0.2.92）记录用户直接运行的 shell 命令显示完整输出而非静默丢弃中间行；未检索到公开发布的固定阈值常量。
  - **ZCode**：官方 changelog（https://zcode.z.ai/en/changelog）记录大文本预览上限提升到 512 KB、超出时可打开原文件；官方文档未公开通用工具输出阈值；社区桥接/插件记录 ZCode 预设 Bash 输出超过 30,000 字节持久化到 `call_<n>_0-stdout.log` 并给 2 KB 预览（https://www.npmjs.com/package/@240xu/dsh-zcode-bash），与 Claude Code 的 spill 模式一致。
  - **DeepSeek Harness**：插件文档 `dsh-spill-policy`（https://www.npmjs.com/package/@prettier-ai/dsh-spill-policy 与 https://www.npmjs.com/package/@dangzhuotong/dsh-spill-policy）：Plain-text 工具结果超过 `maxInlineBytes` 时保存完整文本到 `ctx.spillStore`，把模型可见结果替换为**有界头/尾预览 + 存储位置 + 检索提示**（预览预算会扣除 notice 成本，整个替换不超过上限）；写盘失败时保留原始结果（best-effort）。`dsh-funnel`（https://awesome-dsh-plugin.com/p/YuanyuanMa03/dsh-funnel/）同样“错误/警告行 + 头尾 + 完整文本落盘指针”；社区文档（http://raw.githubusercontent.com/blugart-dev/dsh-superpowers/HEAD/skills/using-superpowers/references/dsh-tools.md）说明长输出截断到尾部并把完整输出保存到结果中给出的文件路径（`[exit code: N]` 也在输出中）。
- 结论：主流 harness 的共性是 **“有界内联 + 明确截断信号 + 完整输出可回取”**：Claude Code/DeepSeek spill 插件/Pi bash/Grok MCP 都是超限后落盘并给路径与预览（Claude 2k 头预览、DeepSeek 头+尾预览+检索指引、Pi 临时文件+失败提示）；Codex 以内存 token 预算截断但保留 `raw_output`。Moros 的 `OutputCollector` 方案（32 KiB 落盘阈值、2 KiB 头 + 1 KiB 尾预览、固定“read tool / offset is a line number / at most 16 KiB”续读指引、默认 16 MiB 安全上限、回读 64 KiB 不再落盘）与 DeepSeek spill-policy 最接近，位于 Claude Code 30k / Pi 50KB / Codex 12k tokens 的同一档位；属于正确且成熟的 harness 逻辑。

**五问结论**

- 是否做复杂了？不复杂。原功能只有一个内存/落盘双态收集器 + 几个 UTF-8 字节边界辅助，无外部依赖；Rust 不需要引入 `uuid`/`rand`（文件名唯一后缀用 `pid + 进程内 AtomicU64 + 纳秒时间戳`，与 `support/atomic_file.rs` 同风格），也不需要 Base64/编码转换。
- 有没有更好的实现方案？
  1. **去掉 TS 的 `#pending` Promise 串行链**：Rust `OutputCollector::write(&mut self, chunk: &str)` 与 `finish(&mut self)` 用独占 `&mut self` 在类型层保证串行，不需要内部 `Mutex`/队列；如果未来多个任务并发产生 output，调用方在 pipeline 层用 `tokio::sync::Mutex` 或单任务 channel 串行化，避免把锁藏进 collector。
  2. **零拷贝截断**：直接对 `chunk.as_bytes()` 计算 `utf8_boundary_end(bytes, remaining)`，再用 `&chunk[..accepted_len]` 借用切片；不 `Buffer.from` 复制整块、不分配独立 decoded buffer；换行计数直接遍历接受字节中的 `0x0A`。
  3. **增量预览，避免每块重新拼接/编码**：TS 每次 `headBytes(this.#head + value, 2048)` 与 `tailBytes(this.#tail + value, 1024)` 都会重新构造字符串/编码。Rust 维护 `head: String`（最多 2 KiB）与 `tail: String`（最多 1 KiB）：
     - head：只追加到剩余 2 KiB 预算的 UTF-8 边界，填满后不再处理后续块（与 `headBytes(head + value, 2048)` 等价）。
     - tail：维护最后 ≤1 KiB 的 UTF-8 后缀；value ≥1 KiB 时直接从 value 尾部按 `utf8_boundary_start` 截取；否则按需从旧 tail 前部 drain 或从 value 中部截取，避免为每个大块拼接 `old_tail + value`。
  4. **落盘 IO**：`tokio::fs::OpenOptions::new().write(true).create_new(true).open(...)`（对应 `wx`）排他创建；触发时将已累积内存文本一次 `write_all` 写入并清空 `text`，后续每块 `write_all(&accepted)` 追加；`finish` 调 `sync_all()` 后关闭（drop）。路径清洗按 JS 正则 `/[^A-Za-z0-9_-]/g` 的 UTF-16 code unit 语义逐单元替换为 `_`（不用 Unicode scalar，保证代理对/非 ASCII 与 TS 文件名一致）；`directory` 为空路径时按 `"."` 创建目录。
  5. **类型与接口**：`OutputCollectorOptions { threshold: usize, directory: Option<PathBuf>, name: String, max_bytes: Option<usize> }`；`CollectedOutput { text: String, spill_path: Option<PathBuf>, truncated: bool }`；常量 `DEFAULT_SPILL_THRESHOLD` / `SPILL_READBACK_MAX_BYTES` / `READ_RESULT_MAX_BYTES` 公开导出；`spill_path` 为 `Option<PathBuf>` 保留结构化通道，后续 pipeline 可直接转字符串写事件。UTF-8 边界 helper 暂在模块内私有实现，等迁移 `tool_utils` 时再统一复用/去重（避免一次做两个功能）。
- 能否用最小代码实现？可以。新增 `core/src/tools/mod.rs`（`pub mod output_collector;` + re-export 常量/类型）与 `core/src/tools/output_collector.rs`（约 230 行含注释），`core/src/lib.rs` 增加 `pub mod tools;`，新增 `core/tests/tool_output_collector.rs`；**0 新依赖、0 配置/事件格式变更、0 修改其他业务模块**。
- 性能是否最好？是：内存路径一次遍历接受字节计换行 + 有界预览追加（最多 2 KiB + 1 KiB）+ `String::push_str` 均摊追加；预览更新不再每块重新分配/编码；落盘路径触发时一次写历史 + 后续每块一次 `write_all`，最终一次 `sync_all`；`tokio::fs` 异步 IO 不阻塞 executor；截断/预览只在切点做 O(边界长度) 的回退扫描。
- 主流 agent harness 是否一致？**一致，保留 Moros 既有契约数值与文本**：
  - 一致处：有界内联超过阈值后把完整结果落盘并给模型“路径 + 头尾预览 + 续读指引”；保留最新/尾部内容用于错误诊断（Moros 头 2 KiB + 尾 1 KiB；Claude 头 2,000 字符预览；DeepSeek spill-policy 头尾预览+locator+hint）；`threshold=0`/不回读二次落盘对应 Claude 失败结果不给路径、DeepSeek spill 失败保留原结果、Pi 保存失败通过 `full_output_error` 告知；默认阈值 32 KiB 与 Claude 30k 字符、Pi 50KB / 2000 行、Codex 约 12k tokens 处于同一 30–50KB 档位。
  - 差异及判断：Codex 在内存中按 token/字节预算截断模型可见输出（保留 `raw_output`），Moros 选择落盘保留完整原文并由 read 工具按 offset/limit 回读，和 Claude Code/Pi/DeepSeek 一致，长输出可完全恢复、不丢中间段；Claude Code 成功预览只给前 2k 字符而 Moros 给头+尾，Moros 的尾部 1 KiB 更利于看到报错/测试结论，且与 DeepSeek spill 插件一致；Claude Code 阈值按字符 30k 且可配置，Moros 当前按 UTF-8 字节固定 32 KiB（与 TS 契约一致，配置 `limits.spillThreshold` 可改但 schema 默认值固定 32 KiB）。本次不改阈值/文案/文件名扩展名（仍为 `.log`，唯一后缀不用 UUID 而用进程+计数+纳秒，属于不可见实现细节）。

**设计决策**

- 新增 `core/src/tools/mod.rs`：`pub mod output_collector;`，re-export 三个常量和 `CollectedOutput`、`OutputCollector`、`OutputCollectorOptions`。
- 新增 `core/src/tools/output_collector.rs`：
  - 常量：`DEFAULT_SPILL_THRESHOLD = 32 * 1024`、`SPILL_READBACK_MAX_BYTES = 64 * 1024`、`READ_RESULT_MAX_BYTES = 16 * 1024`；私有 `PREVIEW_HEAD_BYTES = 2 * 1024`、`PREVIEW_TAIL_BYTES = 1024`、`DEFAULT_MAX_BYTES = 16 * 1024 * 1024`。
  - `OutputCollectorOptions { threshold: usize, directory: Option<PathBuf>, name: String, max_bytes: Option<usize> }`。
  - `CollectedOutput { text: String, spill_path: Option<PathBuf>, truncated: bool }`。
  - `OutputCollector::new(options) -> Self`；`async fn write(&mut self, chunk: &str) -> io::Result<()>`；`async fn finish(&mut self) -> io::Result<CollectedOutput>`。
  - 私有 helper：`utf8_boundary_end`、`utf8_boundary_start`、`count_newlines`、`sanitize_spill_name`、`unique_spill_path`、`spill_notice`，内部字段状态对齐 TS（`text/head/tail/byte_length/line_breaks/ends_with_newline/spill_path/file/truncated`）。
- 更新 `core/src/lib.rs`：增加 `pub mod tools;`。
- 新增 `core/tests/tool_output_collector.rs`（预计 8–9 个集成测试）：未超阈值原样返回且不落盘；超阈值落盘 notice 行数/字节/头尾预览/不含中段/含 `read` 且文件内容完整；多 chunk 追加顺序；无结尾换行行数不多算；`threshold=0` + `maxBytes` 截断且包含 `Output truncated` 且总长受控；UTF-8 截断与预览边界（中文/emoji 不产生非法字符、不 panic）；`max_bytes=0` 行为；目录递归创建与文件名清洗（非 `[A-Za-z0-9_-]` 字符与 Unicode code unit 替换）；spill 同时触发 `maxBytes` 截断时 notice 含安全上限提示且落盘内容为已接受前缀。

**实现产出（2026-12-19 第三十三条完成）**

- 新增 `core/src/tools/output_collector.rs`：
  - 常量：`DEFAULT_SPILL_THRESHOLD = 32 * 1024`、`SPILL_READBACK_MAX_BYTES = 64 * 1024`、`READ_RESULT_MAX_BYTES = 16 * 1024`；私有默认 `max_bytes = 16 MiB`、预览 `2 KiB` 头 + `1 KiB` 尾。
  - `OutputCollectorOptions { threshold: usize, directory: Option<PathBuf>, name: String, max_bytes: Option<usize> }`（`Debug + Clone`）；`CollectedOutput { text: String, spill_path: Option<PathBuf>, truncated: bool }`（`Debug + Clone + PartialEq + Eq`）。
  - `OutputCollector::new(options) -> Self`；`async fn write(&mut self, chunk: &str) -> io::Result<()>`；`async fn finish(&mut self) -> io::Result<CollectedOutput>`。
  - 写入逻辑对齐 TS：空 chunk / 已截断直接返回；按 `max_bytes` 计算 `remaining`，`utf8_boundary_end` 回退到字符边界；只对接受切片计 `0x0A` 换行；增量维护 head（≤2 KiB）与 tail（≤1 KiB）；`byteLength > threshold && threshold > 0 && directory.is_some()` 时触发落盘；`tokio::fs::OpenOptions::create_new(true)` 排他创建文件，先写已累积文本、清空内存文本，再逐个 chunk `write_all` 追加；`finish` 对文件 `sync_all()` 后 drop，返回 spill notice / `spill_path` / `truncated`；未落盘时 `truncated` 追加 `\n[Output truncated at the configured safety limit.]`。
  - 辅助函数：`utf8_boundary_end` / `utf8_boundary_start`（UTF-8 续字节 `10xxxxxx` 回退/前进）、`count_newlines`（字节计数不解码）、`sanitize_spill_name`（按 UTF-16 code unit 复刻 `/[^A-Za-z0-9_-]/g`）、`unique_spill_path`（`pid + AtomicU64 计数 + 纳秒时间戳`，免 `uuid` 依赖）、`spill_notice`（固定行数/字节/头尾预览/续读指引文案，`readKiB = 16`）。
- 新增 `core/src/tools/mod.rs`：`pub mod output_collector;` 并 re-export `CollectedOutput`、`DEFAULT_SPILL_THRESHOLD`、`OutputCollector`、`OutputCollectorOptions`、`READ_RESULT_MAX_BYTES`、`SPILL_READBACK_MAX_BYTES`。
- 修改 `core/src/lib.rs`：增加 `pub mod tools;`。
- 新增 `core/tests/tool_output_collector.rs`：**12 个集成测试**覆盖：
  1. `collector_constants_match_ts_contract`：3 个公开常量值。
  2. `inline_output_below_threshold_is_returned_unchanged`：未超阈值原样返回、无 spillPath、不创建文件。
  3. `output_above_threshold_spills_with_preview_and_read_hint`：200 行 body 落盘，notice 含路径、`(200 lines, bytes bytes)`、头 `line-1`、尾 `line-200`、不含中段 `line-100`、16 KiB 续读提示，文件内容与原文一致，文件名以 `7-web_fetch-` 开头、`.log` 结尾。
  4. `spills_append_multiple_chunks_in_order`：多 chunk 写入，首个 chunk 不落盘，触发后后续 chunk 顺序追加，文件为 `alpha\nbeta\ngamma\n`，`(3 lines, 17 bytes)`。
  5. `line_count_handles_trailing_newline`：无结尾换行 `a\nb\nc` → `(3 lines, 5 bytes)`；有结尾换行 `a\nb\nc\n` → `(3 lines, 6 bytes)`。
  6. `threshold_zero_disables_spill_and_truncates_at_max_bytes`：`threshold=0, max_bytes=2048` 写 8192 `y`，不落盘、`truncated=true`、输出精确等于 2048 个 `y` + 截断提示。
  7. `directory_none_disables_spill_even_above_threshold`：未配置目录即使超过阈值也不落盘，原样返回。
  8. `truncation_respects_utf8_boundaries`：`max_bytes=4` 对 `ab汉字` 回退到 `ab`；`max_bytes=5` 恰好落在字符边界保留 `ab汉`；`max_bytes=3` 对 emoji（4 字节）回退为空且标记 truncated。
  9. `spill_previews_respect_utf8_boundaries`：4000 字节中英混合 body，head 截到 682 个 `汉`（2046 字节，UTF-8 边界回退）、tail 截到 341 个 `汉`（1023 字节，UTF-8 边界前进），无 U+FFFD，落盘原文完整。
  10. `zero_max_bytes_marks_truncated_with_empty_prefix`：`max_bytes=0` 时输出 `\n[Output truncated at the configured safety limit.]` 且 truncated。
  11. `spill_name_is_sanitized_and_directory_is_created_recursively`：嵌套目录自动递归创建；`7-web fetch/测试😀` 清洗为 `7-web_fetch` + 5 个 `_`（空格 `/` 测 试 各 1 个 + emoji 两个 UTF-16 code unit 共 2 个），.log 文件存在且内容完整。
  12. `truncated_spill_notice_includes_safety_limit_and_ignores_late_chunks`：`threshold=10, max_bytes=100` 写 500 `z` 并追加 late chunk：落盘仅 100 `z`、truncated、notice 含 `(1 lines, 100 bytes)`、安全上限提示和续读提示，已截断后写入被忽略。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **354 → 366**（新增 `tool_output_collector` 集成测试 12，单元测试保持 16）。
- 实现踩坑/注意点：
  - Rust 用 `write(&mut self)` 独占借用取代 TS 私有 `#pending` Promise 串行链：调用方按顺序 await 即串行；后续 pipeline 若 stdout/stderr 并发回调，需要在 pipeline 层用 `tokio::sync::Mutex` 或单任务 channel 串行，不在 collector 内部藏锁。
  - 预览更新是热路径：TS 每块重新拼接+编码 `head + value` / `tail + value`；Rust 增量写入 `head`（只到 2 KiB 边界）和 `tail`（只保留末尾 ≤1 KiB 后缀，value ≥1 KiB 时直接截取 value 尾部），避免大 chunk 反复分配；边界计算必须同时处理 `end == len`（JS 取到 `buffer[len]` 为 undefined 时位运算为 0，Rust 加 `index < bytes.len()` 守卫）。
  - `utf8BoundaryEnd` 的 JS 语义是 `subarray(0,end)` 终点回退到“当前被切字符的起始字节”（若 `end` 正好指向下一个字符的 lead byte 则保留前一个完整字符）；`utf8BoundaryStart` 则把起点前进到下一个字符起始字节（若 `start` 落在多字节字符中间会丢掉整个该字符，尾部略小于 1 KiB），测试用 4000 字节中英 body 精确锁定 2046/1023 字节结果。
  - 文件名清洗正则 `/[^A-Za-z0-9_-]/g` 无 `u` 标志，JS 按 UTF-16 code unit 匹配；Rust 对 `encode_utf16()` 逐单元替换，因此 emoji 会变成两个下划线（与 TS 一致），不能用 `chars()` 否则文件名不同。
  - 文件名唯一后缀不引入 `uuid` crate：沿用 `support/atomic_file.rs` 的 `pid + 进程内 AtomicU64 + 纳秒时间戳`，扩展名保持 `.log`；文件名不是对外稳定契约（模型只看 spillPath 字符串），但路径/通知格式与 TS 一致。
  - 切块截断时 `bytes.len() > remaining` 即置 `truncated=true`（即使回退后 accepted 稍小于 remaining），与 TS 一致；`max_bytes=0` 时 `finish` 生成前导换行 + 截断提示，也与 TS 模板一致。
- 已知差异/限制：
  - `spill_path` 使用 `PathBuf` 而非 `String`，后续事件写入需 `display().to_string()` 或 `to_string_lossy()`；Windows 上路径分隔符与 Node `path.join` 一致为 `\`。
  - `finish(&mut self)` 在 spill 后第二次调用不会再次返回 `spill_path`（与 TS 第二次调用一致）；正常路径只调用一次。
  - UTF-8 边界 helper 暂在 `output_collector` 模块内私有实现；迁移 `tools/tool_utils` 时再抽公共函数复用，避免本次同时改两个功能。
  - 尚未接入 `harness/pipeline`（pipeline 尚未迁移）；后续 pipeline 应使用本次导出的 `DEFAULT_SPILL_THRESHOLD` / `SPILL_READBACK_MAX_BYTES` 与 `OutputCollector`，并保持 `readingSpill || background_logs => threshold=0`、回读 spill 时 `max_bytes=SPILL_READBACK_MAX_BYTES` 的规则。

**下一步**：继续工具层基础模块，下一步迁移 `tools/tool_utils`（`asToolArguments`、`utf8BoundaryEnd/Start`、`truncateUtf8`），随后按依赖顺序迁 `tools/tool_images`、`tools/environment`、`tools/mod` 的 Tool trait/registry 与内置工具；每个功能仍先调研写五问再实现。

---

## 2026-12-19 · 阶段 3：`tools/tool_utils`（`packages/core/src/tools/tool-utils.ts` → `core/src/tools/tool_utils.rs`）

**调研来源**

- 原实现 `packages/core/src/tools/tool-utils.ts`（33 行，无专用测试）：
  - `asToolArguments(value: unknown): Record<string, unknown>`：`value && typeof value === "object" && !Array.isArray(value) ? value : {}`；对象原引用返回（不 clone），`null`/`undefined`/数组/字符串/数字/布尔一律返回空对象。
  - `utf8BoundaryEnd(buffer: Buffer, end: number): number`：把 `end` clamp 到 `[0, buffer.length]`，然后 `while (index > 0 && (buffer[index] & 0xc0) === 0x80) index -= 1`；返回“截取 `[0, index)` 时不会切开多字节字符”的终点（若 `end` 正好在下一字符 lead byte 上则保留前一完整字符；若在续字节上则回退到当前字符 lead byte，整字符舍弃）。
  - `utf8BoundaryStart(buffer: Buffer, start: number): number`：把 `start` clamp 到 `[0, len]`，`while (index < len && (buffer[index] & 0xc0) === 0x80) index += 1`；用于保留尾部预算时跳过被切开的半个字符，结果可能略小于预算。
  - `truncateUtf8(text: string, maxBytes: number): { text: string; truncated: boolean }`：`Buffer.from(text, "utf8")`；`bytes.length <= maxBytes` 原样返回 `{text, truncated:false}`；否则 `bytes.subarray(0, utf8BoundaryEnd(bytes, maxBytes)).toString("utf8")` + `truncated:true`。边界：`maxBytes=0` 空串返回 `("", false)`，非空串返回 `("", true)`；负 `maxBytes` 在 TS 中 clamp 为 0 并返回 `("", true)`（Rust 用 `usize` 不允许负值）。
  - 调用点：`asToolArguments` 被几乎所有内置工具（read/write/edit/bash/grep/glob/lsp/task/todo/plan/spec/skill/web-fetch/ask-user/background-task 等）用于在 `execute`/路径解析中收窄 `unknown` 参数；`utf8BoundaryEnd` 用于 `output-collector`、`read` 超长行截断（`limit - 3` 再拼 `...`）；`utf8BoundaryStart` 用于 `output-collector` 尾部预览与 `subagent-task`/`background-task` 的环形日志尾部读取；`truncateUtf8` 用于 `web-fetch` 正文限长（`MAX_RESULT_BYTES`）与搜索结果标题/摘要截断（256/512 字节）。
  - 注意 `instructions.ts` 另有一份字段名不同的 `truncateUtf8(content, maxBytes) -> {content, truncated}`（含 `TextDecoder(fatal)` 循环和 `replace(/\s+$/, "")` 去尾空白），属于后续 `instructions` 功能，不复用本次工具层的返回结构，本次不迁移。
  - 工具参数校验的上下文：`harness/pipeline.ts` 在执行前已有 `tool.schema.safeParse(rawArgs)`，失败返回 `invalid-arguments` 错误结果；`asToolArguments` 不是校验器，而是工具实现/辅助函数里对 `unknown` 的零成本兜底，保证数组/null/原始值不会进入字段访问，缺失字段自然读成 `undefined` 并由各工具约定处理。
- 主流 agent harness 调研：
  - **Pi agent**：官方 Extensions 文档（https://docs.pi.dev/latest/extensions）说明工具参数按 JSON Schema 用 `@earendil-works/pi-schema` 校验，校验前会做宽松类型转换（数字字符串→数字、`"true"`→`true`、单值→单元素数组、可选属性 `null`→丢弃）；校验失败会以工具结果把错误列表返回给模型（`- path: missing` 等），不会把非法参数静默当成空对象继续执行；`validateToolCall` 同样在 execute 前校验并抛出错误（https://www.npmjs.com/package/@lastwar/pi-ai）。
  - **DeepSeek Harness**：官方 `@deepseek-ai/dsh-tools`（https://www.npmjs.com/package/@deepseek-ai/dsh-tools）的 `defineTool` 在 execute 前校验模型参数，缺失必填/类型错误/枚举/嵌套违规统一转为 `ToolArgsError`（`INVALID_ARGS`）走正常错误结果路径；不自动填默认值；隐式根参数 open，显式对象默认 open、只有 `additionalProperties:false` 才拒绝额外键。
  - **Claude Code / Anthropic**：工具定义带 `input_schema`，官方错误文档（https://code.claude.com/docs/en/errors）记录 API 拒绝非法 `input_schema`、工具名超长截断为 200 字符等边界；工具调用参数必须符合 schema，未匹配 schema 时由运行时报错而非当对象字段随便读取（Anthropic SDK 侧同样按 schema 校验）；Claude Code 的字符串截断按 JS 字符数（如 Bash 30,000 chars），不是 UTF-8 字节预算。
  - **Codex**：工具输出/字符串截断 crate `utils/string/src/truncate.rs`（Harness Handbook 对其源码的逐函数解析：https://ruhan-wang.github.io/Harness-Handbook/codex-handbook/en/stage-22.2.1.html）提供字节/token 两种预算，内部按字符边界切分，token 预算用 `bytes/4` 粗估；不会按裸字节切坏 UTF-8。Codex CLI 工具参数由 Rust serde/typed params 反序列化，失败作为工具错误返回（OpenAI Codex 提示指南也强调工具响应截断应在字符/安全边界做，保留头尾并用明确截断标记）。
  - **DeepSeek terminal / 其他工具包**：官方 `@deepseek-ai/dsh-tool-terminal`（https://www.npmjs.com/package/@deepseek-ai/dsh-tool-terminal）配置 `maxResultBytes`（默认 262144，最小 64）为 UTF-8 字节上限，超过后为控制元数据与截断标记预留空间，“cuts preserve UTF-8 boundaries”；`dsh-spill-policy` 同样用字节预算做有界头尾预览；即字节预算必须配合 UTF-8 边界回退。
  - **ZCode / Grok Build**：未检索到独立公开的 `tool-utils` 等价实现；其工具输出/大文本处理仍遵循相同模式（ZCode 大文本预览 512 KB、Grok Build 超大工具结果截断/spill 到文件），相关调研见第三十三条。
- 结论：主流共识是 **(1) 工具参数在进入工具实现前做 schema 校验，失败返回可重试错误；(2) 只要按字节限长输出/预览，就必须按 UTF-8 字符边界切分，不能产生 U+FFFD 或破坏文本**。Moros 管线层的 zod `safeParse` 与 Pi/DeepSeek 的校验边界一致；`asToolArguments` 属于校验之后的工具实现内部兜底（把 `unknown` 变成可安全读取的 `Record`），Rust 保持同一语义、不擅自改成返回 `Result` 的验证器。UTF-8 边界辅助与 `truncateUtf8` 与 DeepSeek terminal/Codex 的做法一致：字节预算超限时回退/前进到完整字符边界，宁可略短也不切坏字符。

**五问结论**

- 是否做复杂了？不复杂。四个纯函数 + 一个小结果结构；无 I/O、无状态、无第三方依赖。`asToolArguments` 的“非对象→空对象”是 TS 既有兜底契约，不是校验框架，保持最小。
- 有没有更好的实现方案？
  1. `as_tool_arguments(value: &Value) -> &Map<String, Value>`：对象直接借用原 `Map`（零拷贝）；非对象返回 `OnceLock` 初始化的全局空 `Map` 引用（同样零分配）；返回值是只读引用，符合工具实现只读参数语义；若后续需要改名路径（如 `applyResolvedPaths` 的 `{...args, path}`），调用方自行 `clone()` 成新 `Map`，与 TS 展开生成新对象一致。与现有 `llm::json::{as_object, string_at}` 的借用风格一致。
  2. `utf8_boundary_end(buffer: &[u8], end: usize) -> usize` / `utf8_boundary_start(buffer: &[u8], start: usize) -> usize`：直接操作字节切片，支持任意 `&[u8]`（读取文件、ring buffer、日志拼接缓冲）；`end` 版本补 `index < bytes.len()` 守卫，复刻 JS 在 `end === len` 时 `buffer[index]` 为 `undefined`、`undefined & 0xc0` 为 0 的行为；clamp 用 `.min(len)`，不需要 `Math.max(0, ...)`（`usize` 已非负）。
  3. `truncate_utf8(text: &str, max_bytes: usize) -> TruncatedText { text: String, truncated: bool }`：不做 `Buffer.from` 全量编码副本，直接取 `text.as_bytes()`；`bytes.len() <= max_bytes` 直接 `to_owned()`；否则 `let end = utf8_boundary_end(bytes, max_bytes); text[..end].to_owned()`，切片端点保证在字符边界；只用一次 length 检查 + 最多 3 次续字节回退，无需 `TextDecoder(fatal)` 循环。
  4. 迁移后让 `output_collector` 复用 `super::tool_utils::{utf8_boundary_end, utf8_boundary_start}`，删除第三十三条里临时私有的两份实现，消除重复（行为不变，由既有 12 个测试回归保护）。
- 能否用最小代码实现？可以。新增 `core/src/tools/tool_utils.rs`（约 95 行含注释）和 `core/tests/tool_utils.rs`（5 个集成测试）；`core/src/tools/mod.rs` 导出新模块；`core/src/tools/output_collector.rs` 删除重复 UTF-8 helper 改为复用；**0 新依赖、0 配置/事件变更**。
- 性能是否最好？是：`as_tool_arguments` 对对象和非法输入均 O(1) 零分配；两个边界函数只有常数级尾字节检查（UTF-8 续字节最多 3 个，循环最多 3 次）+ O(1) slice；`truncate_utf8` 只分配最终返回的 `String`（未截断路径一次 clone，截断路径一次前缀 clone），不再额外分配编码 Buffer，且正常 ASCII/已合规文本不触碰解码器；作为对比 TS `Buffer.from(text,"utf8")` 会在每次限长检查时分配整段 UTF-8 副本。
- 主流 agent harness 是否一致？**一致，按 Moros 既有实现与字节预算契约落地**：
  - 参数校验：Pi `pi-schema`、DeepSeek `defineTool` 在 execute 前校验并返回 `INVALID_ARGS`，Moros pipeline 已用 zod `safeParse` 做同样的事；`asToolArguments` 只是校验后工具内部对 `unknown` 的防御性收窄，不改变校验语义，也不新增重复校验。差异：Pi 会做宽松类型转换（数字字符串→数字等），Moros 当前 schema/工具不做隐式转换——这属于 schema/工具层行为，不在 utility 函数里改变；保持 TS 契约。
  - UTF-8 字节截断：DeepSeek terminal `maxResultBytes` 明确“cuts preserve UTF-8 boundaries”，Codex string truncate 走字符边界并按 `bytes/4` 估算 token 预算，Pi/web-fetch 等按字节/行上限输出；Moros `utf8BoundaryEnd/Start` + `truncateUtf8` 正是同一原则。差异：Claude Code 的 Bash 输出上限按 JS 字符数（约 30,000 chars），Moros 按 UTF-8 字节数（配置/事件/输出预算都以 byte 为单位）；按字节更严格且跨语言一致，保留不改。`truncate_utf8` 在截断时舍弃被切到的整个多字节字符（结果 ≤ 预算），与 `utf8BoundaryEnd` 现有语义一致；不追加 `...` 省略号（由调用方如 `read` 自行拼 `...`，与 TS 一致）。`truncate_utf8` 未截断时 Rust 返回 owned `String`（TS 返回原字符串引用），多一次 clone 是无 GC 所有权下的必要代价，调用点均为即将拼接/发送的文本，性能可接受。

**设计决策**

- 新增 `core/src/tools/tool_utils.rs`：
  - `pub fn as_tool_arguments(value: &serde_json::Value) -> &serde_json::Map<String, serde_json::Value>`：对象借用原 map，其他类型返回 `OnceLock<Map<...>>` 空 map 引用。
  - `pub fn utf8_boundary_end(buffer: &[u8], end: usize) -> usize`。
  - `pub fn utf8_boundary_start(buffer: &[u8], start: usize) -> usize`。
  - `pub struct TruncatedText { pub text: String, pub truncated: bool }`（`Debug + Clone + PartialEq + Eq`）。
  - `pub fn truncate_utf8(text: &str, max_bytes: usize) -> TruncatedText`。
- 更新 `core/src/tools/mod.rs`：增加 `pub mod tool_utils;` 并 re-export `as_tool_arguments`、`truncate_utf8`、`utf8_boundary_end`、`utf8_boundary_start`、`TruncatedText`。
- 更新 `core/src/tools/output_collector.rs`：引入并复用 `super::tool_utils::{utf8_boundary_end, utf8_boundary_start}`，删除私有重复 helper（`is_utf8_continuation` 一并移除）。
- 新增 `core/tests/tool_utils.rs`（计划 5 个集成测试）：`as_tool_arguments` 对象借用/非对象（null、bool、数字、字符串、空数组、非空数组）返回空 map；`utf8_boundary_end` ASCII/中文/emoji/混合/越界 clamp/空串；`utf8_boundary_start` 同类边界；`truncate_utf8` 未超预算原样且 `truncated=false`（含空串、刚好等于预算、预算更大）；`truncate_utf8` 超预算按字符边界截断（中文、emoji、混合、`max_bytes=0`、全程无 U+FFFD）。

**实现产出（2026-12-19 第三十四条完成）**

- 新增 `core/src/tools/tool_utils.rs`：
  - `pub fn as_tool_arguments(value: &serde_json::Value) -> &serde_json::Map<String, serde_json::Value>`：`value.as_object()` 时直接借用原 map；非对象（null/bool/number/string/array）返回 `OnceLock<Map<...>>` 初始化的共享空 map 引用，不 clone、不分配、不 panic。
  - `pub fn utf8_boundary_end(buffer: &[u8], end: usize) -> usize`：`end.min(len)` 后按 `(byte & 0xc0) == 0x80` 回退，带 `index < bytes.len()` 守卫复刻 JS `buffer[index]` 在 `end == len` 时为 undefined 的行为。
  - `pub fn utf8_boundary_start(buffer: &[u8], start: usize) -> usize`：`start.min(len)` 后前进到字符起始字节。
  - `pub struct TruncatedText { pub text: String, pub truncated: bool }`（`Debug + Clone + PartialEq + Eq`）；`pub fn truncate_utf8(text: &str, max_bytes: usize) -> TruncatedText`：不创建 `Buffer.from` 编码副本，直接检查 `text.as_bytes().len()`；未超预算返回 `text.to_owned(), truncated:false`；超预算用 `utf8_boundary_end` 得到字符边界并切片 `&text[..end]` 返回 owned String + `truncated:true`。
- 更新 `core/src/tools/mod.rs`：新增 `pub mod tool_utils;`，re-export `TruncatedText`、`as_tool_arguments`、`truncate_utf8`、`utf8_boundary_end`、`utf8_boundary_start`。
- 更新 `core/src/tools/output_collector.rs`：改为 `use super::tool_utils::{utf8_boundary_end, utf8_boundary_start};`，删除模块内重复的 `utf8_boundary_end`/`utf8_boundary_start`/`is_utf8_continuation`（共约 20 行），公共 UTF-8 边界实现统一到 `tool_utils`；第三十三条 12 个测试无改动全部回归通过。
- 新增 `core/tests/tool_utils.rs`：**5 个集成测试**覆盖：
  1. `as_tool_arguments_returns_object_or_empty_map`：对象字段读取与指针借用原 map（零拷贝）；空对象；`null`/`true`/整数/小数/字符串/空数组/对象数组全部返回空 map。
  2. `utf8_boundary_end_handles_ascii_and_multibyte`：ASCII 截断/clamp/空串；`汉字` 每字节位置（0/1/2/3/4/5/6/99）；`😀` 1..3 字节回退 0、4 字节完整；`a汉b` 混合边界（1→1、2→1、3→1、4→4）。
  3. `utf8_boundary_start_handles_ascii_and_multibyte`：ASCII/clamp/空串；`汉字` 起点（1/2→3，4/5→6）；`😀` 1..4→4；`a汉b`（0→0、1→1、2/3→4、4→4）。
  4. `truncate_utf8_returns_original_when_within_budget`：空串、`hello` 5/10、`汉字😀` 10、`a汉b` 5 全部 `truncated=false` 且文本一致；空串预算 5、`a` 预算 100 同样不截断。
  5. `truncate_utf8_cuts_on_char_boundaries`：18 组截断输入（ASCII、中文 3 字节、emoji 4 字节、混合文本、`max_bytes=0`、emoji 预算 4/5/7 等），断言结果精确、`truncated=true`、长度 ≤ 预算、不含 U+FFFD。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿；测试总数 **366 → 371**（新增 `tool_utils` 集成测试 5，单元测试保持 16）。
- 实现踩坑/注意点：
  - `utf8_boundary_end` 必须带上 `index < bytes.len()` 守卫：JS `buffer[index]` 在 `index == buffer.length` 时为 `undefined`，`undefined & 0xc0` 为 0，循环直接结束；Rust 若直接 `bytes[index]` 会越界 panic。测试 `end == len` 覆盖该路径。
  - `truncate_utf8` 用 `text.as_bytes()` 零拷贝检查长度再 `&text[..end]` 切片（`end` 保证是合法字符边界），避免 TS 每次 `Buffer.from(text, "utf8")` 全量编码副本；但返回结构字段为 `text: String`，未截断时需一次 `to_owned()`（无 GC 所有权模型的必要成本，调用方随后本就要拼接/发送字符串）。
  - `as_tool_arguments` 返回不可变 `&Map`：工具实现中若需改参数（如 `applyResolvedPaths` 的 `{...args, path}` 展开）需显式 `clone()` 后插入，与 TS 展开生成新对象语义一致；共享空 map 由 `OnceLock` 初始化，`Map<String, Value>` 为 `Send + Sync`，多线程安全。
  - `a汉b` 的 UTF-8 长度是 `1 + 3 + 1 = 5` 而非 4，`max_bytes=4` 应截到 `a汉` 并标记 `truncated=true`；测试首版误把 4 当作完整预算已修正，并在截断用例中锁定该边界。
- 已知差异/限制：
  - `truncate_utf8` 的 `max_bytes` 为 `usize`，TS 中传负数会被 clamp 成 0 并返回 `("", true)`；Rust 类型层面不接受负数（等价调用方传 0），正常配置/工具调用均为非负字节预算。
  - `as_tool_arguments` 不是参数校验器：主流 harness 在工具执行前按 JSON Schema 校验并返回 `INVALID_ARGS` 类错误（Pi `pi-schema`、DeepSeek `defineTool`），Moros 的 TS 管线已用 zod `safeParse` 在 execute 前返回 `invalid-arguments`；Rust pipeline 尚未迁移，后续迁移时必须保留同样的前置校验，不能只依赖 `as_tool_arguments` 把非法参数收窄成空对象。
  - `instructions.ts` 中另一份 `truncateUtf8` 返回 `{content, truncated}` 且带 `TextDecoder(fatal)` 循环与尾部空白清理，字段/语义不同，不属于 `tool_utils`，留待迁移 `instructions` 时单独实现。
  - 对比 Claude Code 按 JS 字符数（UTF-16 code unit）限长，本实现按 UTF-8 字节预算并落在字符边界，字节口径更严格且跨语言一致；符合 DeepSeek terminal `maxResultBytes`“cuts preserve UTF-8 boundaries”和 Codex 字符边界截断原则。
  - 迁移 `tools/tool_images` 前需先处理其依赖 `session/image-file.ts`（`prepareImageBuffer`/格式尺寸嗅探）与 `session/attachment-store.ts`，本次未触碰；`tools/environment` 为独立可先做的下一个工具层基础功能。

**下一步**：继续工具层基础，下一步迁移 `tools/environment`（探测常见本机开发工具及版本，纯进程/文件探活）；随后补齐 `session/image-file`、`session/attachment-store` 依赖再迁 `tools/tool_images`，按依赖顺序推进 `tools/mod`（Tool trait/registry）、`tools/builtin` 与各内置工具；每个功能先调研写五问再实现。

---

## 2026-12-19 · 阶段 3：`tools/environment`（`packages/core/src/tools/environment.ts` → `core/src/tools/environment.rs`）

**调研来源**

- 原实现 `packages/core/src/tools/environment.ts`（100 行，无专用测试）：
  - `TOOL_NAMES` 固定 12 项：`git`、`docker`、`node`、`npm`、`pnpm`、`yarn`、`python`、`pip`、`go`、`cargo`、`mysql`、`psql`。
  - `detectEnvironment({ platform?, env?, timeoutMs? })`：默认 `process.platform`、`process.env`、`timeoutMs=600`；`Promise.all` 并发探测 12 个工具；返回 `Record<name, { found, path?, version? }>`。
  - `findExecutable(name, platform, env)`：
    - `platform === "win32"`：扩展名来自 `env.PATHEXT ?? ".EXE;.CMD;.BAT"`，按 `;` 拆分并转小写；否则扩展名为 `[""]`。
    - PATH 来自 `env.PATH ?? ""`，按 `platform === "win32" ? ";" : path.delimiter` 拆分（外层循环 PATH 目录、内层循环扩展名；空目录段保留，`join("", "git")` 得到相对路径 `git`）。
    - `access(candidate, platform === "win32" ? F_OK : X_OK)`：Windows 只校验存在；其他平台校验可执行权限；候选不存在或不可执行就静默跳过。
  - `readVersion(executable, platform, timeoutMs)`：
    - Windows 上可执行文件以 `.cmd` / `.bat` 结尾（大小写不敏感）时直接返回 `undefined`，不启动进程（`cmd/bat` 需要 shell，不能按普通可执行文件 spawn）。
    - `spawn(executable, ["--version"], { stdio: ["ignore","pipe","ignore"], windowsHide: true })`；仅收 stdout，stderr 丢弃；每次 data 解码后拼接并 `.slice(0, 512)`（按 JS UTF-16 code unit 截断前 512）。
    - `setTimeout(() => child.kill(), timeoutMs)`；spawn error -> undefined；close 时 `code === 0 ? output.trim().split(/\r?\n/)[0] : undefined`；空字符串/空白-only 结果为空串，随后 `detectEnvironment` 通过 `...(version ? { version } : {})` 省略 `version` 字段。
  - 调用点：`core.ts` 的 `getDiagnosticReport`（`DiagnosticReport.environment`）做只读诊断报告；不安装/不下载任何东西，参数 `env` 覆盖仅供测试/诊断环境。
- 主流 agent harness 调研：
  - **Codex**：`codex doctor`（v0.135，https://codex.danielvaughan.com/2026/05/31/codex-doctor-comprehensive-diagnostics-troubleshooting-v0135/）的 Environment 段只读检查 runtime provenance（版本、安装方式、commit、可执行路径）、安装一致性（npm/bun 包管理器检测、PATH 验证）、`ripgrep` 可用性与版本、终端元数据（TERM/tmux/zellij）、状态数据库完整性；支持 `codex doctor --json` 输出结构化报告用于自动化/支持；与本功能“PATH 查找 + `--version` 探测”的核心方法一致，但诊断项更广。
  - **Claude Code**：官方 Advanced setup（https://code.claude.com/docs/en/getting-started/）说明 `claude --version` 验证安装、`claude doctor` 打印只读安装与设置诊断（安装健康、settings 校验错误、警告与修复建议，不启动会话）；`/doctor` 检查 duplicate/leftover installs、PATH 问题、不可解析配置文件、可用更新、扩展/插件/CLAUDE.md 等，确认后再修（https://code.claude.com/docs/en/skills）。只读性、PATH 检查和版本探测与 Moros 一致。
  - **Grok Build**：Release v0.2.108（https://www.havoptic.com/r/grok-build-0.2.108）记录新增 `grok doctor`，无需启动 TUI 即可显示 standalone terminal、tmux、剪贴板、键盘诊断；v0.2.112（https://ppcbasic.com/changelog/grok-build/0.2.112/）继续增强 `/doctor` 终端排障建议；无独立公开的“12 个工具版本表”实现细节。
  - **Pi agent**：官方 CLI `/doctor`（https://docs.pi.dev/latest/cli）及生态 `pi-rakit Doctor`（https://raw.githubusercontent.com/4nndmw/pi-rakit/HEAD/docs/rakit/Doctor.md）检查 Node.js 主版本 ≥20、`pi --version` 可执行、settings JSON 可解析、环境变量是否存在；`@bacnh85/pi-windows-tools`（https://www.npmjs.com/package/@bacnh85/pi-windows-tools）的 `windows_doctor` 探测已安装开发工具、PATH、WSL、长路径、开发者模式。共同做法：PATH 查找 + `--version` + 超时/失败降级为未知，不自动安装。
  - **DeepSeek Harness**：`dsh-doctor-cli`（https://www.npmjs.com/package/dsh-doctor-cli）只读检查 `pnpm` 是否在 PATH、是否有 bundled pnpm 路径；`dsh doctor` / `dsh doctor --node` 验证环境与 Node harness 探针（https://pypi.org/project/deepseek-harness-cli/）；`@beihaizb/dsh-envsel`（https://www.npmjs.com/package/@beihaizb/dsh-envsel）按 Python/R/CLI 工具槽位管理 conda/standalone/WSL/自定义路径。强调只读探测、明确 PATH 与运行时路径。
  - **ZCode**：`zcode-app-cli`（https://www.npmjs.com/package/zcode-app-cli）提供 `zcode doctor --json`，检查加载的配置路径、MCP 名称与来源、校验错误，不启动 MCP server、不发模型请求；`zcode-mcp --doctor` 自动探测已安装 CLI 并打印解析结果（https://lobehub.com/zh/mcp/le-poete-zcode-mcp）。同样是只读、结构化诊断。
- 结论：主流 harness 普遍提供**只读环境/doctor 诊断**：在 PATH 中查找外部工具是否存在、用 `--version` 子进程获取版本、失败/超时降级为无版本、不自动下载安装；Windows 脚本需特殊处理，结果常以结构化 JSON 输出。Moros 的 `detectEnvironment` 是其中最小而正确的核心：固定 12 个开发工具列表、并发布局、600ms 版本探测超时、Windows `.cmd/.bat` 不直接 spawn、失败静默省略 version。Rust 保持同一语义，并补强三处工程质量：(1) 版本输出读取必须有内存上限并持续排空管道，避免只读 512 字符后管道写满死锁或恶意输出耗尽内存；(2) 超时必须 kill 并回收子进程；(3) `platform` 选项覆盖时 PATH 分隔符按目标平台取 `;` / `:`，避免 TS 用宿主 `node:path.delimiter` 在跨平台测试/诊断时不一致的问题。

**五问结论**

- 是否做复杂了？不复杂。核心是 PATH 候选枚举 + 进程版本探测 + 并发聚合，无新依赖（tokio 已有 `process`/`rt`/`time`/`fs` 特性），无配置/事件格式变化；不引入安装器或环境修复，保持只读。
- 有没有更好的实现方案？
  1. **预计算探测配置**：在 `detect_environment` 开头根据 `platform`/`env` 一次解析出 `ExecutableSearch { extensions, directories }`（Windows 扩展名小写化、默认 `.EXE;.CMD;.BAT`；PATH 按目标平台分隔符拆分），用 `Arc` 共享给 12 个探测任务，避免 TS 每个工具重复读取/拆分 PATH 和 PATHEXT。
  2. **并发探测**：用 `tokio::task::JoinSet` 并发 spawn 12 个 async 任务等全部完成，语义等价 `Promise.all`；不必引入 `futures` crate，也不手写 12 路 `join!`。结果收集进 `BTreeMap<String, EnvironmentTool>`（JSON 序列化为对象，键按字母序；TS 为插入顺序，JSON 对象键顺序无语义差异）。
  3. **可执行检查**：Windows 平台只查 `tokio::fs::metadata(path).await.is_ok()`（对应 `F_OK`，跟随符号链接、目录也算存在）；Unix 平台对非 win32 检查 `metadata.permissions().mode() & 0o111 != 0`（对应 `X_OK`，允许目录/脚本/二进制）；非 Unix 主机上非 win32 覆盖值退化为存在性检查，保证跨平台测试可跑。目录外层、扩展名内层顺序与 TS 完全一致，找到即返回。
  4. **版本探测健壮实现**：
     - 提前过滤：`platform == "win32"` 且路径按不区分大小写以 `.cmd` / `.bat` 结尾时直接返回 `None`，不 spawn。
     - `tokio::process::Command::new(path).arg("--version")`，stdin/stderr `Stdio::null()`、stdout piped；`kill_on_drop(true)`；Windows 设置 `CREATE_NO_WINDOW = 0x0800_0000` 对应 Node `windowsHide: true`（避免弹出控制台窗口）。
     - stdout 循环读取 4 KiB 缓冲：只保留前 `MAX_VERSION_OUTPUT_BYTES = 2048` 字节，其余继续读并丢弃直到 EOF（防止子进程因 pipe 写满阻塞，也保证内存有界；2048 字节足够覆盖 512 个 UTF-16 code unit 的合法 UTF-8 版本输出）。
     - 用 `tokio::time::timeout(Duration::from_millis(timeout_ms), collect_version_output(&mut child, stdout))` 包裹“读完 stdout + `child.wait()`”；超时/读取错误/等待错误统一 `start_kill()` + `wait()` 回收子进程并返回 `None`；退出码非 0 返回 `None`。
     - 解析输出：先 `String::from_utf8_lossy` 对前缀解码，再 `encode_utf16().take(512)` 精确复刻 JS `.slice(0, 512)`（按 UTF-16 code unit，而非 char/byte），然后 `trim()`、按 `\n` 取第一行并去掉行尾 `\r`（等价 `trim().split(/\r?\n/)[0]`）；为空返回 `None`。`detect_environment` 只在 `Some` 时写 `version` 字段。
  5. **选项与类型**：
     - `EnvironmentTool { found: bool, path: Option<String>, version: Option<String> }`，`#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]`，`path`/`version` 标注 `skip_serializing_if = "Option::is_none"`，序列化形状严格对应 TS `{found, path?, version?}`。
     - `EnvironmentOptions { platform: Option<String>, env: Option<HashMap<String, String>>, timeout_ms: Option<u64> }` + `Default`；`platform` 用 NodeJS.Platform 字符串（"win32"/"linux"/"darwin" 等），默认映射：`windows -> "win32"`、`macos -> "darwin"`、其余 `std::env::consts::OS`；`env=None` 时从当前进程 `std::env::var_os` 读取（Windows 上系统 API 本身大小写不敏感），自定义 `env` 精确按 `PATH`/`PATHEXT` 键查找（与 TS 普通对象一致）。
     - `detect_environment(options: EnvironmentOptions) -> BTreeMap<String, EnvironmentTool>`；公开 `TOOL_NAMES` 常量便于诊断渲染/测试按固定列表核对。
- 能否用最小代码实现？可以。新增 `core/src/tools/environment.rs`（约 260 行含注释与单元测试）和 `core/tests/tool_environment.rs`（4 个集成测试 + 1 个 `cfg(unix)` 超时测试），`core/src/tools/mod.rs` 增加 `pub mod environment;` 并 re-export；**0 新依赖、0 配置/事件格式变更**。
- 性能是否最好？是：12 个工具用 `JoinSet` 并发探测，最坏等待时间约为单个 `timeout_ms=600` 而非 12×600ms；PATH/PATHEXT 只解析一次并 `Arc` 共享；每个候选路径一次异步 `metadata`，命中即停止；版本探测 stdout 内存占用上限 2 KiB 且持续排空管道；失败/超时立刻 kill + wait 回收，不遗留 zombie；正常版本子进程通常几毫秒退出，12 个并发启动总耗时仍是单进程量级。
- 主流 agent harness 是否一致？**一致，保留 Moros 固定探测列表和 600ms 默认超时**：
  - 一致处：只读诊断、PATH 查找 + `--version` 子进程、超时/非零退出/空输出降级为无版本、不自动安装或修改环境；Codex/Claude Code/Grok Build/ZCode/DeepSeek 的 doctor 命令都强调不启动业务服务/不发模型请求、只输出诊断结果。
  - 差异及判断：Codex/Claude Code 的 doctor 还检查安装来源一致性、重复安装、包管理器、ripgrep/DB 等，属于更上层诊断功能，不在 `detectEnvironment` 职责内；Moros 当前固定探测 12 个开发工具（含 mysql/psql 等），保持 TS 契约不增删；Claude Code 按字符数截断版本输出，Moros 按 JS UTF-16 code units 取前 512 与 TS 逐字一致；返回 `BTreeMap` 键排序而非 JS 对象插入顺序（JSON 语义等价）；Rust 版修正了 TS 跨平台 `platform` 覆盖时 PATH 分隔符仍用宿主 `node:path.delimiter` 的隐患，改为按目标平台选择 `;`/`:`；超时后 Rust 立即 kill+wait 并返回 `None`，TS 仅 `child.kill()` 后等 `close` 事件再按退出码解析（极端竞态下若 kill 前恰好 exit 0 可能仍返回版本），Rust 语义更明确。

**设计决策**

- 新增 `core/src/tools/environment.rs`：
  - `pub const TOOL_NAMES: [&str; 12]` 固定 12 个工具名。
  - `EnvironmentTool`、`EnvironmentOptions`（实现 `Default`）、`detect_environment`。
  - 私有常量 `DEFAULT_TIMEOUT_MS = 600`、`MAX_VERSION_CHARS = 512`、`MAX_VERSION_OUTPUT_BYTES = 2048`。
  - 私有类型/函数：`ExecutableSearch`、`env_value`、`find_executable`、`is_executable`（`cfg(unix)` / `cfg(not(unix))`）、`read_version`、`collect_version_output`、`parse_version_output`、`stop_child`、`default_platform`、`is_windows_batch_file`。
  - 单元测试（模块内）：`parse_version_output` 的 trim/CRLF/多行/空输出/512 UTF-16 code unit 截断（含 emoji 代理对边界）。
- 更新 `core/src/tools/mod.rs`：增加 `pub mod environment;`，re-export `TOOL_NAMES`、`EnvironmentOptions`、`EnvironmentTool`、`detect_environment`。
- 新增 `core/tests/tool_environment.rs`（Windows 上 4 个集成测试 + Unix 额外 1 个超时测试）：空目录 PATH 时 12 个工具全部 `found:false` 且序列化仅 `{"found":false}`；Windows 扩展名/PATH 顺序与 `.cmd/.bat` 跳过版本探测；默认 PATHEXT 回退 + 非 Windows 忽略 PATHEXT；真实子进程版本读取（Unix shell 脚本多行/非零退出/空白输出；Windows 复制系统 `cmd.exe` 作为假 `git.exe` 验证版本读取）；Unix 上 sleep 脚本触发超时并验证耗时受控与子进程回收。

**实现产出（2026-12-19 第三十五条完成）**

- 新增 `core/src/tools/environment.rs`：
  - 公开 `TOOL_NAMES: [&str; 12]`、`EnvironmentTool`、`EnvironmentOptions`（`Default`）、`detect_environment`。
  - `ExecutableSearch::new` 按目标平台预计算扩展名与 PATH 目录（win32：`PATHEXT` 缺省 `.EXE;.CMD;.BAT` 并小写化、PATH 按 `;` 拆分；非 win32：仅无扩展名、PATH 按 `:` 拆分、Unix 上要求可执行位）。
  - `detect_environment` 用 `JoinSet` 并发探测 12 项，`Arc<ExecutableSearch>` 共享配置，返回 `BTreeMap<String, EnvironmentTool>`。
  - `find_executable` 按目录外层、扩展名内层查找，命中即停；`is_executable` 在 Unix 上检查 `mode & 0o111 != 0`（win32 目标只查存在性），非 Unix 主机退化为 `metadata.is_ok()`。
  - `read_version` 对 win32 `.cmd`/`.bat` 直接返回 `None`；`tokio::process::Command` 设置 stdin/stderr null、stdout piped、`kill_on_drop(true)`、Windows `creation_flags(0x0800_0000)`（CREATE_NO_WINDOW）；`tokio::time::timeout` 包裹读取与等待，失败/超时 `start_kill()` + `wait()` 回收子进程。
  - `collect_version_output` 循环读取 stdout、仅保留前 2048 字节并继续排空管道，退出码为 0 才解析。
  - `parse_version_output` 按 UTF-16 code unit 截前 512（`encode_utf16().take(512)` + `from_utf16_lossy`），`trim()` 后取 `\n` 第一行并去掉行尾 `\r`，空则 `None`。
  - 模块内 3 个单元测试：`parse_version_output_trims_and_takes_first_line`、`parse_version_output_caps_at_512_utf16_units`（ASCII 600→512、emoji 300→256 验证按 UTF-16 而非 char/byte）、`executable_search_parses_platform_specific_env`（win32 自定义 PATHEXT 小写化、默认 PATHEXT 回退、`;`/`:` PATH 拆分、require_execute_bit）。
- 更新 `core/src/tools/mod.rs`：`pub mod environment;`，re-export `EnvironmentOptions`、`EnvironmentTool`、`TOOL_NAMES`、`detect_environment`。
- 新增 `core/tests/tool_environment.rs`（Windows 上 4 个集成测试；Unix 上另有 2 项额外覆盖）：
  - `empty_path_reports_all_tools_missing_and_omits_optional_fields`：空目录 PATH 时 12 项按字母序齐全、全部 `found:false`、序列化形状 `{"found":false}` 且不含 `path`/`version` 键。
  - `windows_search_respects_path_and_extension_order_and_skips_script_probe`：PATH 首目录优先于后目录，PATHEXT `.CMD;.BAT;.EXE` 内层顺序命中 `git.cmd`/`cargo.bat`；`.cmd`/`.bat` 不 spawn、`version=None`；不存在工具不出现。
  - `default_windows_pathext_fallback_and_non_windows_ignores_pathext`：无 PATHEXT 时按默认 `.EXE` 找到 `git.exe`；Unix 下验证非 win32 忽略 PATHEXT 且找到无扩展名可执行脚本并读出 `node v20.0.0`。
  - `reads_version_skips_failures_and_serializes_present_fields`（Unix）：shell 脚本验证多行取首行、CRLF 清理、非零退出/空白输出降级为 `None`、序列化含 `found/path/version`。
  - `reads_version_from_windows_executable`（Windows）：复制系统 `cmd.exe` 为假 `git.exe`，实际 spawn 读取 `--version` 首行非空版本。
  - `version_probe_timeout_kills_child`（Unix）：`exec sleep 10` 脚本在 80ms 超时后 `version=None` 且整体耗时受控（<3s），验证 kill + wait。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --quiet` 全绿；测试基线 **371 → 378**（单元 16→19，新增集成测试 4；Unix 上另多 1 个超时测试与非 win32 脚本查找覆盖）。

**踩坑 / 已知差异**

- 编写测试时最初把 PATHEXT 设为 `.CMD;.EXE` 却期望 `cargo.bat` 被找到，失败后改为 `.CMD;.BAT;.EXE`，确认扩展名列表严格来自 PATHEXT，不自带 `.BAT`。
- 在 Windows 主机上用 `platform: "linux"` 覆盖并传入 Windows 临时目录绝对路径（含盘符 `C:`）时，按目标平台 `:` 拆分 PATH 会把盘符拆开，导致找不到文件；非 win32 可执行查找集成测试因此用 `#[cfg(unix)]` 在 Unix 上运行，Windows 上由 `executable_search_parses_platform_specific_env` 单元测试覆盖解析逻辑。这是按目标平台分隔符的预期语义（Windows 主机正常调用使用默认/win32 平台）；对应 TS 在 Windows 上用宿主 `;` 拆分的行为，日志保留该改进取舍。
- 版本探测 `kill_on_drop(true)` 兜底任务取消/提前返回；`stop_child` 忽略 `start_kill`/`wait` 的错误（进程已退出时 `start_kill` 报错属正常）。
- `read_version` 不读取 stderr，只认退出码 0 且 stdout 首个非空行；非零退出/空输出均省略 `version`，与 TS 一致。
- `BTreeMap` 输出键按字母序而非 `TOOL_NAMES` 插入序；JSON 语义等价。

**下一步**：继续工具层，下一步先迁移 `tools/tool_images` 所依赖的 `session/image-file` 与 `session/attachment-store`（按依赖顺序并各自独立调研/五问/实现），再迁 `tools/tool_images`；随后 `tools/mod`（Tool trait/registry）、`tools/builtin` 及各内置工具，逐个功能推进。

---

## 2026-12-19 · 阶段 3：`session/image-file`（`packages/core/src/session/image-file.ts` → `core/src/session/image_file.rs`）

**调研来源**

- 原实现 `packages/core/src/session/image-file.ts`（153 行，无专用 TS 测试）：
  - `SessionImageInput { mediaType, data, width, height, sourceUrl? }`；`mediaType` 仅 `image/png` / `image/jpeg` / `image/webp` / `image/gif`，`sourceUrl` 仅网络图片带。
  - 私有常量 `MAX_IMAGE_DIMENSION = 2000`；不缩放、不转码。
  - `prepareImageFile(projectRoot, path)`：`resolve(projectRoot, path)` 后 `readFile`；`isMissingPath(error)`（仅 ENOENT）→ `Image file not found: ${target}`；其他 I/O 错误原样抛出；之后调用 `prepareImageBuffer(bytes)`。
  - `prepareImageBuffer(bytes)`：`sniffImageDimensions` 返回 undefined → `Unsupported or corrupt image; PNG, JPEG, WebP, and GIF are supported`；宽或高 >2000 → `Image is ${w}x${h}; the maximum is 2000x2000. Resize it before attaching.`；`bytes.byteLength > MAX_IMAGE_BYTES` → `Image is ${formatImageBytes(len)}; the maximum is ${formatImageBytes(MAX_IMAGE_BYTES)}. Recompress or resize it before attaching.`（校验顺序：格式/头 → 边长 → 体积）；返回 `bytes.toString("base64")` 标准 Base64（无 data URL 前缀、无换行）。
  - 嗅探只读头部、不解码像素：
    - PNG：8 字节签名 `89 50 4E 47 0D 0A 1A 0A` 且长度 ≥24，offset 16/20 读大端 u32 宽高；不校验 IHDR 内容/零尺寸。
    - GIF：前 4 字节 `GIF8` 且长度 ≥10，offset 6/8 读小端 u16 宽高。
    - JPEG：前两字节 `FF D8`；从 offset 2 起要求每段以 `FF` 开头：`FF 01`（TEM）和 `FF D0..D7`（RST）无长度前进 2；`FF D8`/`FF D9` 直接失败；其他 marker 读大端 u16 长度 `<2` 失败；SOF 为 `C0..CF` 且排除 `C4`/`C8`/`CC`，要求 `offset+9 <= len`，高在 offset+5 大端 u16、宽在 offset+7 大端 u16；其他段 `offset += 2 + length`；越界/非 FF/循环结束返回 undefined。
    - WebP：`RIFF` + 第 8..12 字节 `WEBP` 且长度 ≥30；`bytes[12..16]`：`VP8X` 用 offset 24/27 小端 24 位 +1 得宽高；`VP8 ` 要求 `bytes[23..26] == 9D 01 2A`，offset 26/28 小端 u16 各 `& 0x3fff`；`VP8L` 要求 `bytes[20] == 0x2F`，offset 21 小端 u32，宽 `(bits & 0x3fff)+1`、高 `((bits >> 14) & 0x3fff)+1`。
- 主流 agent harness 调研：
  - **pi agent**：`packages/coding-agent/src/utils/mime.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/utils/mime.ts）从魔数识别 PNG/JPEG/GIF/WebP（另支持 BMP）：PNG 校验签名 + IHDR 长度/类型并拒绝 APNG（扫描 `acTL` chunk）；JPEG 要求 `FF D8 FF` 且第三字节非 `F7`；GIF 要求 `GIF87a`/`GIF89a`；WebP 要求 `RIFF....WEBP`；读文件只读前 4100 字节头部。`packages/coding-agent/src/utils/image-process.ts` 与 `read.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/read.ts）在读取后调用 `processImage`：统一 MIME、BMP 等不支持内联格式转 PNG、默认自动 resize 到模型限制、输出标准 Base64 + `mimeType`，图片以 `{type:"image", data, mimeType}` 附件返回并附带尺寸/转换提示；没有单独会话附件目录概念。
  - **Codex**：`codex-rs/core/src/tools/handlers/view_image.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/view_image.rs）校验路径是文件、sanitizer 模式下先查 `MAX_SANITIZED_IMAGE_BYTES`，legacy 模式用 `image::load_from_memory` 完整解码校验，构造 `data:application/octet-stream;base64,...` 的 `image_url`，日志省略图片数据；`codex-rs/utils/image/src/lib.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/utils/image/src/lib.rs）按前 96 KiB 头部用 `ImageReader` 猜格式读取尺寸并按 EXIF orientation 交换宽高，`MAX_DIMENSION = 2048`，解码后重编码/缩放/剥离不安全 ICC，并做 64 MiB 图片缓存；Base64 用标准 alphabet。
  - **Claude Code / Claude API**：官方 Vision 文档（https://platform.claude.com/docs/en/build-with-claude/vision?budget=1）支持 JPEG/PNG/GIF/WebP，动画只取首帧；Claude Code 自定义工具文档（https://code.claude.com/docs/en/agent-sdk/custom-tools?tool=claude）要求图片块 `{type:"image", data, mimeType}` 的 `data` 为纯 Base64（不带 data URL 前缀），MIME 为上述四种之一。
  - **DeepSeek Harness**：官方 Vision 文档（https://api-docs.deepseek.com/guides/vision/）支持 JPEG/PNG/GIF/WebP，并明确按实际文件内容而非文件名/声明 MIME 识别；社区/生态包文档（https://www.npmjs.com/package/@x1a0f3n9/dsh-attachment-local 、https://www.npmjs.com/package/@dangzhuotong/dsh-attachment）显示其附件层在接收前校验格式、尺寸、像素预算并归一化为 sRGB raster（EXIF 旋转、去元数据/ICC、长边与像素预算缩放、WebP/JPEG 质量阶梯），写入 `DSH_HOME/attachments/v1` 持久化对象，会话事件只存引用/元数据，不存 base64；同字节内容寻址去重、原子写入。
  - **ZCode**：公开仓库 `zai-org/ZCode` README（http://raw.githubusercontent.com/zai-org/ZCode/main/README.en.md）含 `apps/zcode-cli` 与桌面/Web/服务端源码；配置文档（https://zcode.z.ai/en/docs/configuration）说明仅对开启 Image 输入的模型发送图片，否则移除图片替换为文字提示；桌面端/社区 CLI 文档（https://www.npmjs.com/package/zcode-app-cli）支持剪贴板粘贴图片与待发送附件区；第三方 ACP bridge 文档（http://raw.githubusercontent.com/spacering-net/codeg/main/docs/agents/zcode.md）要求图片为 PNG/JPEG/WebP/GIF/BMP/SVG，非法 Base64 与超限直接报错。公开源码未定位到统一嗅探实现，但产品行为同样是“入口校验格式/大小、非法数据拒绝”。
  - **Grok Build**：xAI Grok API 图像理解文档（https://grok-api.apidog.io/image-understanding-934095m0）使用 base64 字符串或 URL 传入模型，服务端支持 jpg/jpeg/png；Grok Build CLI 为终端编码 agent（https://codersera.com/blog/how-to-install-grok-build-cli-2026/），图片输入最终同样需要本地字节编码为 base64 或 URL 进入模型请求；未检索到独立图片头嗅探细节。
- 结论：主流 harness 一致认为图片进入模型前必须做**真实字节格式识别 + 体积/尺寸约束 + 标准 Base64（无 data URL 前缀）**，失败显式拒绝。Pi/Codex/DeepSeek 的额外解码、缩放、转码、EXIF 处理属于更重的“附件归一化管线”：Pi 用 Node/原生图片库自动 resize，Codex 用 `image` crate 完整解码并重编码，DeepSeek 归一化后落盘内容寻址；Moros 当前模块是**只读校验门卫**——不缩放、不转码、原样保留字节与标准 Base64，事件 `UserInputImage` 记录原始 `bytes`（工具图片测试断言 70 字节 PNG 原样落盘），尺寸超限显式要求调用方先缩放。为保持 Rust 最小实现且不改变磁盘/事件契约，本次不引入 `image`/`base64` 依赖，不照搬 Pi/Codex 的自动缩放；只保持与主流一致的入口校验与编码语义，并采用 Rust 侧更稳健的边界检查与错误类型。

**五问结论**

- 是否做复杂了？不复杂。一块纯内存头嗅探 + 标准 Base64 编码 + 异步读文件/路径解析，无新依赖、无配置/事件格式变化；不引入图片解码/缩放流水线。
- 有没有更好的实现方案？
  1. **不引 `base64`/`image` crate**：标准 Base64 编码用私有 `encode_base64`（O(n) 单次分配，容量 `ceil(len/3)*4`，查表写入 ASCII，尾部按余数补 `=`/`==`）；图片识别按 TS 规则直接读头部字节，避免完整解码带来的 CPU/内存开销。`llm/image_limits` 已有 `MAX_IMAGE_BYTES` 与 `format_image_bytes`，直接复用。
  2. **类型化错误**：新增 `ImageFileError`（`FileNotFound(String)` / `UnsupportedOrCorrupt` / `DimensionsTooLarge { width, height }` / `BytesTooLarge(usize)` / `Io(io::Error)`），`Display` 逐字对齐原 TS 英文文案，`Error::source` 返回底层 `io::Error`；比 `Result<_, String>` 更利于调用层区分错误，同时不丢失原始 I/O 错误。
  3. **路径解析**：`resolve_image_path(project_root, path)` 复刻 Node `path.resolve`：绝对路径覆盖 projectRoot、相对路径基于 projectRoot、若结果仍相对则拼当前目录，再做纯词法归一化（`.` 丢弃、`..` pop、根目录忽略多余 `..`），不做 canonicalize（不解析符号链接、不额外触碰文件系统）；错误文案里的 `target` 与 TS 归一化路径一致。文件读取用 `tokio::fs::read`，只有 `ErrorKind::NotFound` 映射 `FileNotFound`（对应 `isMissingPath` 仅 ENOENT），其他错误透传 `Io`。
  4. **嗅探边界安全**：所有切片读取都先保证长度/索引边界（PNG ≥24、GIF ≥10、WebP ≥30、JPEG 每步检查 `offset + 4 <= len` 与 SOF `offset + 9 <= len`，用 `checked_add`/`saturating_add` 前进），保证任意损坏字节都不会 panic；逻辑逐项对齐 TS，包括 GIF 只看 `GIF8`、PNG 不校验 IHDR、`VP8 ` 宽高 `& 0x3fff`、`VP8L` 位打包 14 位 +1。
  5. **数据契约**：`SessionImageInput` 派生 `Debug, Clone, PartialEq, Eq, Serialize, Deserialize`，`#[serde(rename_all = "camelCase")]`，`source_url` `Option<String>` + `skip_serializing_if = "Option::is_none"`，JSON 形状 `{mediaType, data, width, height, sourceUrl?}` 供 Tauri/TS 直接消费；`media_type` 复用强类型 `ImageMediaType`。公开函数：`prepare_image_buffer(&[u8]) -> Result<SessionImageInput, ImageFileError>`、`prepare_image_file(&Path, &Path) -> Result<SessionImageInput, ImageFileError>`（async）。
- 能否用最小代码实现？可以。新增 `core/src/session/mod.rs` + `core/src/session/image_file.rs`（约 330 行含单测）与 `core/tests/session_image_file.rs`，`core/src/lib.rs` 加 `pub mod session;`；**0 新依赖、0 配置/事件变化**。
- 性能是否最好？是。文件只读一次；嗅探在头部常量/线性扫描（不解码像素）；Base64 编码一次分配、O(n) 查表无二次拷贝；错误路径不分配多余数据；路径归一化纯词法 O(路径段数)；大文件（8 MiB 上限内）最重开销就是标准 Base64 输出本身。
- 主流 agent harness 是否一致？**方向一致，保留 Moros 校验门卫定位**：
  - 一致处：四种格式白名单 PNG/JPEG/GIF/WebP、按真实字节识别、拒绝损坏/不支持格式、标准 Base64 无 data URL 前缀、约束单图字节与边长、失败直接报错；Claude/Pi/Codex/DeepSeek 均同此方向。
  - 差异及判断：Pi 增加 BMP 并自动转换/缩放、拒绝 APNG；Codex 完整解码 + EXIF 方向 + 2048 边长 + 重编码/ICC 清理；DeepSeek 归一化并内容寻址存储。Moros 此模块明确不缩放/不转码、保留原始字节供附件存储与事件记录，且已由 `MAX_IMAGE_DIMENSION=2000`、`MAX_IMAGE_BYTES=8 MiB` 守住模型预算，故不引入重解码依赖（若未来要做附件归一化，应另立功能并在存储前统一处理，而不是改这个校验函数）。Grok API 只服务端支持 jpg/png；Moros 保持 provider 无关的四种格式。

**设计决策**

- 新增 `core/src/session/mod.rs`：`pub mod image_file;` 并 re-export `ImageFileError`、`SessionImageInput`、`prepare_image_buffer`、`prepare_image_file`。
- 新增 `core/src/session/image_file.rs`：
  - `SessionImageInput`（camelCase serde，`source_url` 省略 None）、`ImageFileError`（Display/Error/source）。
  - `pub fn prepare_image_buffer(bytes: &[u8]) -> Result<SessionImageInput, ImageFileError>`：嗅探 → 边长 → 体积 → Base64 编码，`source_url: None`。
  - `pub async fn prepare_image_file(project_root: &Path, path: &Path) -> Result<SessionImageInput, ImageFileError>`。
  - 私有：`SniffedImage`、`MAX_IMAGE_DIMENSION = 2000`、`sniff_image_dimensions`、`sniff_jpeg`、`sniff_webp`、`read_u16_be/le`、`read_u32_be/le`、`read_u24_le`、`encode_base64`、`resolve_image_path`、`normalize_path`。
  - 模块内单元测试：Base64 标准向量（空/1/2/3/4/5/6 字节及高字节值）；嗅探各格式合法头/边界/损坏/截断（PNG 短头、GIF 短头、JPEG TEM/RST 跳过、非 SOF 段跳过、非 FF 失败、SOI/EOI/len<2/短 SOF、WebP VP8X/VP8/VP8L/未知子格式/短头/错误同步码）；校验顺序与 2000 边长/8 MiB 体积错误文案；路径归一化。
- 更新 `core/src/lib.rs`：`pub mod session;`。
- 新增 `core/tests/session_image_file.rs`：真实文件读取（相对/绝对路径、`..` 归一化、缺失文件文案、目录 I/O 错误透传、不支持/超限错误）；`prepare_image_buffer` 的 PNG/JPEG/GIF/WebP 输出 Base64 与 serde 形状（含 `sourceUrl` 可选字段）。

**实现产出（2026-12-19 第三十六条完成）**

- 新增 `core/src/session/mod.rs`：`pub mod image_file;`，re-export `ImageFileError`、`SessionImageInput`、`prepare_image_buffer`、`prepare_image_file`。
- 新增 `core/src/session/image_file.rs`：
  - 公开 `SessionImageInput`（`#[serde(rename_all = "camelCase")]`，字段 `media_type`/`data`/`width`/`height`/`source_url`，`source_url` 省略 None）、`ImageFileError`（枚举 `FileNotFound(String)`、`UnsupportedOrCorrupt`、`DimensionsTooLarge { width, height }`、`BytesTooLarge(usize)`、`Io(io::Error)`；`Display` 逐字对齐 TS 文案；`Error::source` 返回 `Io` 底层错误）、`prepare_image_file(&Path, &Path)`（async，`tokio::fs::read` + `is_missing_path` 仅映射 ENOENT 为 `FileNotFound`，其余透传 `Io`）、`prepare_image_buffer(&[u8])`（顺序：嗅探 → 边长 >2000 → 体积 >`MAX_IMAGE_BYTES` → Base64 编码，`source_url: None`）。
  - 私有嗅探 `sniff_image_dimensions` / `sniff_jpeg` / `sniff_webp`：逐项复刻 TS 规则（PNG 签名+≥24 大端宽高；GIF `GIF8`+≥10 小端宽高；JPEG 跳过 `01` 与 `D0..D7`、拒绝 SOI/EOI/长度 <2、匹配 SOF `C0..CF` 排除 `C4/C8/CC` 且偏移 5/7 大端高/宽；WebP RIFF+WEBP+≥30，VP8X 24 位小端+1、VP8 9D 01 2A 同步码 + 14 位掩码、VP8L `0x2F` + 打包 14 位+1）；使用 `checked_add`/`saturating_add` 与切片前长度守卫保证任意损坏字节不 panic。
  - 私有 `encode_base64`：`bytes.as_chunks::<3>()` 查表输出标准 Base64、容量 `ceil(len/3)*4`、余 1 字节补 `==`、余 2 字节补 `=`；无换行/无 data URL 前缀。复用 `crate::llm::image_limits::{MAX_IMAGE_BYTES, format_image_bytes}`。
  - 私有 `resolve_image_path` / `normalize_path`：绝对路径覆盖 projectRoot、相对路径基于 projectRoot、若仍相对则拼 cwd；纯词法处理 `.`/`..`（不 canonicalize、不解析符号链接、不触碰文件系统）；缺失文件错误中的路径与 Node `path.resolve` 一致。
  - 模块内 5 个单元测试：`encode_base64_matches_standard_vectors`（空串与 1~6 字节标准向量、`0x00/0xFF/0xFE/0x80`、`+/+/`）；`sniffs_supported_formats_and_dimensions`（PNG/GIF/JPEG/WebP VP8X/VP8/VP8L）；`rejects_unsupported_and_corrupt_headers`（空/非图片/PNG 短头/GIF 短头/JPEG 截断/非 FF/EOI/二次 SOI/长度 <2/短 SOF/WebP 短头/未知子格式/错误 VP8 同步码/错误 VP8L 标记）；`prepare_image_buffer_enforces_limits_in_order`（2000 边长、8 MiB 体积文案、格式与边长错误优先于体积）；`normalizes_paths_lexically`。
- 更新 `core/src/lib.rs`：增加 `pub mod session;`。
- 新增 `core/tests/session_image_file.rs`（4 个集成测试）：
  - `prepare_image_file_reads_relative_absolute_and_normalized_paths`：相对路径 `nested/../cat.png` 词法归一化读取、绝对路径覆盖 projectRoot、PNG/GIF 尺寸与 `mediaType`、无 `sourceUrl` 的 JSON 形状。
  - `prepare_image_file_maps_missing_unsupported_and_io_errors`：缺失文件归一化路径精确文案、目录读取映射 `ImageFileError::Io` 且 `source()` 非空、文本文件 `UnsupportedOrCorrupt`、2001 边长文案。
  - `prepare_image_buffer_supports_all_four_formats_and_is_typed`：四种格式头解析尺寸、`sourceUrl` 序列化存在/反序列化缺省 None。
  - `prepare_image_buffer_rejects_oversized_bytes_after_header_and_dimensions`：`MAX_IMAGE_BYTES + 1` 字节 PNG 头报 `BytesTooLarge` 且文案 `Image is 8.0 MB; the maximum is 8.0 MB...`；单字节垃圾报 `UnsupportedOrCorrupt`。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --quiet` 全绿；测试基线 **378 → 387**（单元 19→24，新增集成测试 4）。

**踩坑 / 已知差异**

- Rust 1.100 clippy 的 `clippy::chunks-exact-to-as-chunks` 要求把 `bytes.chunks_exact(3)` 改为 `bytes.as_chunks::<3>()`；已按建议改成 `let (chunks, remainder) = bytes.as_chunks::<3>()`，同时省掉迭代器可变借用。
- `ImageFileError::Io` 的 `Display` 直接输出底层 `io::Error` 文案（对应 TS “非 ENOENT 原样 rethrow”）；`FileNotFound` 仅由 `ErrorKind::NotFound` 触发，与 `isMissingPath` 只认 ENOENT 对齐。
- 路径解析为词法归一化而非 `canonicalize`，与 Node `path.resolve` 一致（不解析 `/var` → `/private/var` 等符号链接）；正常文件打开不受影响，错误文案保持归一化形态。
- 保持 Moros 现有产品契约：不缩放、不转码、不拒绝 APNG（Pi 会拒绝 APNG，Codex/DeepSeek 会解码重编码），原始字节与事件 `bytes` 元数据不变；若后续要做附件归一化管线，另立功能实现。

**下一步**：继续 `tools/tool_images` 依赖，下一步迁移 `session/attachment-store`（`AttachmentStore::put` 复用 `support::atomic_file`、`get` 读取附件、ID 校验 `/^[A-Za-z0-9_-]+$/` 非法报 `Invalid attachment id`），随后迁 `tools/tool_images`；再按顺序推进 `tools/mod`（Tool trait/registry）、`tools/builtin` 及各内置工具。

---

## 2026-12-19 · 阶段 3：`session/attachment_store`（`packages/core/src/session/attachment-store.ts` → `core/src/session/attachment_store.rs`）

**调研来源**

- 原实现 `packages/core/src/session/attachment-store.ts`（22 行）：
  - `AttachmentStore` 无状态类；`put(sessionDirectory, attachmentId, content: Uint8Array)` 调 `atomicWriteFile(join(sessionDirectory, "attachments", attachmentId), content)`；`get(sessionDirectory, attachmentId)` 调 `readFile` 返回 `Buffer`。
  - 私有 `#attachmentPath`：`!/^[A-Za-z0-9_-]+$/.test(attachmentId)` 立即抛 `Error("Invalid attachment id")`，再返回 `join(sessionDirectory, "attachments", attachmentId)`；`put` 与 `get` 都先走该函数。
  - 调用点：`tools/tool-images.ts` 用 `randomUUID().replaceAll("-", "")`（32 位小写 hex）作 ID，`put` 原始图片字节；`core.ts` 的 `forkSession` 按事件中的 `attachmentId` 从源会话 `get` 再 `put` 到分叉会话；`readAttachment` 从 `user.input`/`tool.result` 事件元数据找到 ID 后 `get` 并转 Base64；`core.ts` 用户输入存图也走 `randomUUID().replaceAll("-", "")` + `put`。事件 JSONL 只写 `{ attachmentId, mediaType, width, height, bytes }` 元数据，不写 Base64（`tool-images.test.ts` 明确断言 `JSON.stringify(records)` 不含 PNG Base64、`root/attachments/<id>` 文件长度等于元数据 `bytes`）。
  - 原 `atomic-file.ts` 对应 Rust 已有 `core/src/support/atomic_file.rs::atomic_write_file`：父目录递归创建、同目录唯一临时名（`create_new`）、`write_all` + `sync_all` + `rename`，Windows 瞬时占用退避重试 5 次。
- 主流 agent harness 调研：
  - **pi agent**：`session-format.md`（https://raw.githubusercontent.com/earendil-works/pi-mono/main/packages/coding-agent/docs/session-format.md）与 `session-manager.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/session-manager.ts）：会话是 `~/.pi/agent/sessions/--<path>--/<timestamp>_<session-id>.jsonl`，`message` / `custom_message` 的 `content` 可为 `(TextContent | ImageContent)[]`；`ImageContent` 自带 Base64 `data` 与 `mimeType`，整条消息 entry 由 `appendFileSync`/`writeFileSync` 追加进 JSONL，没有独立附件目录或按 ID 的 blob store；复制/分支会话直接复制含内联 Base64 的 JSONL 记录。
  - **Codex**：`codex-rs/protocol/src/protocol.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/protocol/src/protocol.rs）：`UserMessageEvent` 持久化 `images: Option<Vec<String>>`（发送给模型的内联 URL/数据 URL，可安全重放）、`file_ids`（透传的 opaque 引用）、`local_images: Vec<PathBuf>`（原始本地路径，仅用于 UI 编辑历史时重新附加）与 `image_order`（`Inline`/`File` 顺序）；`UserInput::Image` 持有 `ImageReference::Inline { image_url }` 或 `File { file_id }`，`UserInput::LocalImage` 是路径输入；会话持久化在 `~/.codex/sessions` 的 rollout JSONL 中，图片作为消息内容/引用进入历史，没有独立的按 ID 附件目录；`view_image` 只有带有大小上限的读取缓存。（SDK 文档：https://raw.githubusercontent.com/openai/codex/d5998e74522245ce6e7b746dab6c5f0ed428a8d1/sdk/typescript/README.md）
  - **Claude Code**：官方 `.claude` 目录文档（https://code.claude.com/docs/en/claude-directory）：粘贴/附加的图片保存在临时目录下按会话划分的 `images/` 目录（v2.1.274 及更早为 `~/.claude/image-cache/<session>/`），web/mobile 上传的附件在 `~/.claude/uploads/<session>/`，旧文件按 `cleanupPeriodDays`（默认 30 天）清理；官方 sessions 文档（https://code.claude.com/docs/en/sessions）说明会话 transcript 是 `~/.claude/projects/<project>/<session-id>.jsonl`，每行一条 JSON 记录。图片字节按会话暂存、生命周期由保留期清理，不是调用方 ID 的内容寻址存储。
  - **DeepSeek Harness**：官方 `@deepseek-ai/dsh-attachment-local` 文档（https://www.npmjs.com/package/@deepseek-ai/dsh-attachment-local）：实现 `@deepseek-ai/dsh-attachment` 的私有本地 `AttachmentStore` 接缝；对象落在 `<DSH_HOME>/attachments/v1/objects/<sha256-prefix>/<sha256>`，以 `sha256:<...>` opaque id 寻址、相同字节去重；写前同步 home 祖先目录，写入使用私有 staging 目录 + owner-only 文件 + 临时文件 fsync + 原子独占 hard link 发布 + 发布路径目录 sync（POSIX；Windows 依赖文件系统元数据日志）；读时完整解码并复验 digest 与日志元数据；会话日志只记录引用与验证后的元数据，绝不记录宿主路径。`@preambient/dsh-attachment` 文档（https://www.npmjs.com/package/@preambient/dsh-attachment）说明图片归一化后存储、其他文件原字节只读保存，消息只记文件名/大小/摘要，模型按需读只读路径。
  - **ZCode**：`@gugu-acp/zcode-acp` 文档（https://www.npmjs.com/package/@gugu-acp/zcode-acp）：PDF/图片字节直接作为 native attachments 转发；其他二进制资源私有暂存在 `$ZCODE_HOME/v2/acp-attachments`（默认 `~/.zcode/v2/acp-attachments`），私有权限、为 native tool 读取与 session resume 持久保留、不自动删除，转换失败时回滚本次新建的文件；是全局 staging 目录，不是 per-session 内容寻址目录。`zcode-app-cli` 文档（https://www.npmjs.com/package/zcode-app-cli）仅有待发送图片行、提交后随该轮 prompt 发送的 UI 行为。
  - **Grok Build**：`xai-org/grok-build` 已开源（Rust CLI，https://github.com/xai-org/grok-build）；生态文档（https://www.npmjs.com/package/grok-telegram-bot）说明 Grok Build 会话媒体目录为 `~/.grok/sessions/<cwd>/<session>/images/` 与 `.../assets/`，工具生成的图片写入该会话媒体目录并以绝对路径提供给项目使用；`infer-xai` 文档（https://docs.rs/infer-xai/0.1.0/infer_xai/）说明图片以编码字节进入会话历史并按出现顺序保留 `asset_ids`（相同字节重复出现也各有 ID），保留原始 blocks/asset_ids 供后续轮次重发。未检索到按调用方 ID 的统一附件 blob store；其做法是会话目录下按媒体目录持久化文件、历史保留引用。
- 结论：主流分成三种做法——（1）**内联**：Pi、Codex、Claude transcript 把图片 Base64 放进消息记录，Claude 另把粘贴图片暂存到按会话的 `images/` 临时目录并按保留期清理；（2）**内容寻址 AttachmentStore**：DeepSeek 把附件存到 `DSH_HOME/attachments/v1/objects/<prefix>/<sha256>`，`sha256:` 引用、原子发布、读时校验 digest/元数据，事件只记引用和元数据；（3）**会话/全局暂存目录**：Grok Build 在会话 `images/`、`assets/` 存媒体文件并保留 `asset_ids`；ZCode ACP bridge 在 `$ZCODE_HOME/v2/acp-attachments` 私有暂存、失败回滚。共同点是：**字节与文本事件日志分离（除内联派外）、事件只记引用/元数据、写入必须原子完整不能留下半截文件、读取时非法/缺失引用显式失败、路径必须限制在受控目录内**。

**五问结论**

- 是否做复杂了？不复杂。只做 `AttachmentStore` 的 `put`/`get` 两个异步方法 + ID 校验 + 类型化错误：复用已有 `support::atomic_file::atomic_write_file` 与 `tokio::fs::read`，无缓存、无索引、无哈希、无清理策略、无锁状态；不引入 `regex`/`sha2`/`uuid` 依赖。
- 有没有更好的实现方案？
  1. **复用 `atomic_write_file`**：直接复用其“同目录临时名 + `create_new` + `write_all` + `sync_all` + `rename` + Windows 瞬时错误退避”的已验证语义，不重复实现写入逻辑；`put` 自动递归创建 `attachments/`。
  2. **类型化错误**：新增 `AttachmentStoreError { InvalidAttachmentId, Io(io::Error) }`；`InvalidAttachmentId` 的 `Display` 逐字为 `Invalid attachment id`（对齐 TS 文案），`Io` 输出底层错误文本，`Error::source` 返回 `Io` 底层错误，`From<io::Error>` 简化传播。
  3. **ID 校验无正则**：校验非空且每个字节均为 ASCII 字母/数字/`_`/`-`（等价 `/^[A-Za-z0-9_-]+$/` 的意图）；拒绝空串、`../x`、`a/b`、`a\b`、`.`/`..`、非 ASCII、空白与换行，杜绝路径逃逸。先校验再 `session_directory.join("attachments").join(attachment_id)`，`put`/`get` 共用私有 `attachment_path`；非法 ID 不会创建任何目录或触碰文件系统。
  4. **结构与签名**：`AttachmentStore` 用零大小结构体（`Debug, Clone, Copy, Default` + `const fn new()`），无运行时状态，可作为 `&AttachmentStore` 或 `Arc<AttachmentStore>` 共享给未来 harness；`put(&self, session_directory: &Path, attachment_id: &str, content: impl AsRef<[u8]>) -> Result<(), AttachmentStoreError>`（async，兼容 `&[u8]`/`Vec<u8>`），`get(&self, session_directory: &Path, attachment_id: &str) -> Result<Vec<u8>, AttachmentStoreError>`（async，返回 `Vec<u8>` 对齐 TS `Buffer`）。
  5. **不照搬 DeepSeek 内容寻址**：Moros 既有事件/磁盘契约使用调用方生成的 32 位 hex opaque ID（`UserInputImage.attachmentId`）、路径固定 `attachments/<attachmentId>`、`forkSession` 按事件 ID 复制文件；改成 sha256 会改变磁盘布局、事件字段语义与已有会话兼容性，还需全局 GC/引用计数。DeepSeek 的读时 digest 校验也依赖内容寻址 ID；Moros 附件元数据（`bytes`/`mediaType`/尺寸）记录在事件层，`AttachmentStore` 保持纯 blob 存取职责，不越层读取事件。当前每会话目录随会话生命周期清理/分叉，已满足正确性；不因“主流用了哈希”而增加无需求复杂度。
- 能否用最小代码实现？可以。`core/src/session/attachment_store.rs` 约 60 行实现 + 单元测试，`core/src/session/mod.rs` 增加一行导出；0 新依赖、0 配置/事件/磁盘格式变化。
- 性能是否最好？是。`put` 一次顺序写 + `sync_all` + 原子 rename（与 TS `atomicWriteFile` 同级持久性保证），无多余内存拷贝/编码/哈希；`get` 一次 `tokio::fs::read` 直接按文件大小分配读取；ID 校验 O(长度) 常数级无正则编译开销；零大小结构体无状态、无锁、可并发调用；同 ID 并发覆盖由原子替换保证读者只看到完整旧内容或完整新内容。
- 主流 agent harness 是否一致？**核心不变量一致，保留 Moros 的会话内 opaque-ID 存储模型**：
  - 一致处：字节独立于 JSONL 事件日志，事件只记录引用与元数据；写入原子/完整落盘；读取按受控引用定位，非法 ID 与缺失文件显式报错；路径限制在会话目录内。
  - 差异及判断：Pi/Codex 将 Base64 内联进会话 JSONL（Codex 另有 `local_images` 路径重附加），会放大 JSONL 体积并使删除/分叉需处理整段历史；Claude 用按会话 `images/` 临时目录 + 保留期清理，不是稳定 ID blob store；DeepSeek 内容寻址全局 Store 去重/校验更强，但绑定 `sha256:` ID 且需 GC；ZCode 全局 staging 目录不自动清理；Grok Build 在会话目录按 `images/`/`assets/` 存文件并以路径/`asset_ids` 引用。Moros 的“事件元数据 + 每会话 `attachments/<attachmentId>`”既有 `tool-images`、`session-fork` 契约，兼顾事件轻量与生命周期一致（删/分叉会话即处理目录）；不在本次改为内容寻址（会破坏兼容），也不改为内联（违背既有 JSONL 不含 Base64 的测试契约）。`AttachmentStore` 只负责字节存取与 ID 合法性，与主流“入口校验、失败显式”一致。

**设计决策**

- 新增 `core/src/session/attachment_store.rs`：`AttachmentStore`（零大小结构体，`new`/`Default`）、`AttachmentStoreError`（`InvalidAttachmentId`/`Io(io::Error)`，`Display`/`Error::source`/`From<io::Error>`）、`pub async fn put(&self, session_directory: &Path, attachment_id: &str, content: impl AsRef<[u8]>) -> Result<(), AttachmentStoreError>`、`pub async fn get(&self, session_directory: &Path, attachment_id: &str) -> Result<Vec<u8>, AttachmentStoreError>`；私有 `attachment_path` + `is_valid_attachment_id`。
- `put`：校验 ID → `atomic_write_file(&session_directory.join("attachments").join(id), content)`；`get`：校验 ID → `tokio::fs::read(path)`。
- 更新 `core/src/session/mod.rs`：`pub mod attachment_store;` 并 re-export `AttachmentStore`、`AttachmentStoreError`。
- 测试：模块内单元测试覆盖 ID 校验（合法 32 位 hex/`_`/`-`，非法空串、路径分隔符、`..`、点、Unicode、空白、换行）、路径布局、错误文案；集成测试 `core/tests/session_attachment_store.rs` 覆盖 `put` 自动建目录/原始字节含二进制与 0xFF 往返/覆盖旧内容且无残留临时文件、`get` 缺失返回 `Io(NotFound)`、非法 ID 的 `put`/`get` 均报 `Invalid attachment id` 且 `put` 不创建目录、同一 ID 在不同会话目录隔离及 `forkSession` 式跨会话复制、非图片二进制字节原样保存。

**实现产出（2026-12-19 第三十七条完成）**

- 新增 `core/src/session/attachment_store.rs`：
  - 公开 `AttachmentStore`（零大小结构体，派生 `Debug, Clone, Copy, Default`，`const fn new()`）：`pub async fn put(&self, session_directory: &Path, attachment_id: &str, content: impl AsRef<[u8]>) -> Result<(), AttachmentStoreError>`、`pub async fn get(&self, session_directory: &Path, attachment_id: &str) -> Result<Vec<u8>, AttachmentStoreError>`。
  - 公开 `AttachmentStoreError { InvalidAttachmentId, Io(io::Error) }`：`Display` 对非法 ID 输出 `Invalid attachment id`、`Io` 输出底层 `io::Error` 文案；`Error::source` 返回底层 I/O 错误；实现 `From<io::Error>`。
  - 私有 `attachment_path` / `is_valid_attachment_id`：非空且每个字节为 ASCII 字母/数字/`_`/`-`；`put`/`get` 都先校验再构造 `<sessionDirectory>/attachments/<attachmentId>`；非法 ID 不创建目录、不触碰文件系统。
  - `put` 复用 `crate::support::atomic_file::atomic_write_file`（同目录临时文件 + `sync_all` + rename + Windows 瞬时占用重试）；`get` 用 `tokio::fs::read`。
  - 模块内 4 个单元测试：`validates_attachment_ids`（合法 32 位 hex/`_`/`-`；拒绝空串、斜杠、反斜杠、`..`、`.`、空格、换行、点、Unicode、NUL）；`builds_attachment_path_under_attachments_directory`；`rejects_invalid_attachment_ids_before_touching_disk`（错误类型与 `Invalid attachment id` 文案）；`io_error_exposes_source_and_display`。
- 更新 `core/src/session/mod.rs`：增加 `pub mod attachment_store;`，re-export `AttachmentStore`、`AttachmentStoreError`。
- 新增 `core/tests/session_attachment_store.rs`（5 个集成测试）：
  - `put_creates_attachments_directory_and_get_returns_exact_bytes`：自动创建 `attachments/`、0..=255 与 `0/255/10/13/0` 字节原样落盘与读回、目录内只有目标文件。
  - `put_replaces_existing_attachment_and_leaves_no_temporary_files`：同 ID 覆盖为完整新内容、无 `.tmp` 残留。
  - `rejects_invalid_ids_and_reports_missing_attachments`：非法 ID 的 `put`/`get` 均返回 `InvalidAttachmentId` 且 `put` 不创建会话目录；缺失附件 `get` 返回 `Io(NotFound)`。
  - `stores_attachments_per_session_and_copies_between_sessions`：同一 ID 在不同会话目录互相隔离；`forkSession` 式 `get` 源会话 → `put` 分叉会话可复制；分叉会话的附件不会在源会话可见。
  - `reports_io_errors_when_attachment_directory_cannot_be_created`：`attachments` 被普通文件占用时 `put` 返回 `Io` 错误。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --quiet` 全绿；测试基线 **387 → 396**（单元 24→28，新增集成测试 5）。

**踩坑 / 已知差异**

- Rust 1.100 clippy 的 `clippy::default-constructed-unit-structs` 不允许测试里写 `AttachmentStore::default()`；集成测试改为直接写 `AttachmentStore`（单元结构体），`Default` 派生仍保留供泛型/配置组合使用。
- ID 校验用字节判断而非 `regex` crate：空串与任何非 `[A-Za-z0-9_-]` 字符（包括换行、Unicode、路径分隔符、`.`）全部拒绝；比 JS 正则更直接地保证单一路径组件，不需要额外依赖。
- 保持 Moros 契约：不引入内容寻址/哈希/去重/GC（DeepSeek 方案需要 `sha2` 依赖并改变 `attachmentId` 语义）；不校验事件元数据（`bytes`/尺寸/`mediaType`），该职责在调用方（`readAttachment` / 工具图片管线），本模块只做受控路径下的原始字节存取。

**下一步**：完成 `session/attachment_store` 实现与测试全绿后，继续迁移 `tools/tool_images`（Base64 宽松解码 + 32 位 hex ID 生成 + `prepare_image_buffer` + `AttachmentStore::put`），随后 `tools/mod`（Tool trait/registry）、`tools/builtin` 及各内置工具。

---

## 2026-12-19 · 阶段 3：`tools/tool_images`（`packages/core/src/tools/tool-images.ts` → `core/src/tools/tool_images.rs`）

**调研来源**

- 原实现 `packages/core/src/tools/tool-images.ts`（30 行）：
  - `ToolImageInput { mediaType: ImageMediaType; data: string /* 标准 Base64 */; width: number; height: number }`（`harness/types.ts`）；`ToolResult.images?: readonly ToolImageInput[]`，`PipelineResult.storedImages?: readonly UserInputImage[]`。
  - `storeToolImages(images, { attachments?, sessionDirectory? })`：`images.length === 0` 直接返回 `[]`（即使未配置存储也不报错）；否则若 `attachments` 或 `sessionDirectory` 任一缺失抛 `Tool image storage is not configured`。
  - 逐个处理（保持顺序、串行 `await`）：`bytes = Buffer.from(image.data, "base64")` → `prepareImageBuffer(bytes)` → `attachmentId = randomUUID().replaceAll("-", "")`（32 位小写 hex）→ `attachments.put(sessionDirectory, attachmentId, bytes)` → push `{ attachmentId, mediaType: prepared.mediaType, width: prepared.width, height: prepared.height, bytes: bytes.byteLength }`。
  - 注意：输入声明的 `image.mediaType` / `image.width` / `image.height` 不参与输出；输出元数据全部来自 `prepareImageBuffer` 对真实字节的嗅探结果，且不带 `sourceUrl`；写入附件的是解码后的原始字节（不是重新编码的 Base64）。前一张已写入后后续失败时不回滚（无事件引用它）。
  - 原测试 `tool-images.test.ts`：1×1 PNG 70 字节，事件 `images[0]` 仅 `{mediaType,width,height,bytes}` 等元数据，`root/attachments/<attachmentId>` 文件长度等于 `bytes`，`JSON.stringify(records)` 不含 PNG Base64；`Pipeline` 在 `tool.result` 事件与 `storedImages` 中保存落盘后的元数据。
  - Node v22.23.2 实测 `Buffer.from(data, "base64")` 语义（宽松解码）：跳过空白与非法字符（含非 ASCII）、`-`/`_` 等价 `+`/`/`、遇到第一个 `=` 停止并忽略其后内容、容忍缺失/多余 `=`、尾部不足 8 位的余数位丢弃（`"A"` → 空、`"AQ"` → 1 字节、`"AQI"` → 2 字节、`"AQID===="` → 3 字节）。
- 主流 agent harness 调研：
  - **pi agent**：`packages/coding-agent/src/core/tools/read.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/read.ts）读取图片先 `processImage(buffer, mimeType, { autoResizeImages, resizeOptions })` 统一 MIME/缩放/转码，成功时工具结果 `content` 为 `[text note, { type: "image", data: processed.data, mimeType: processed.mimeType }]`（Base64 在结构化图片块里），图片作为附件发给模型；会话 `session-manager.ts` 把整条消息（含 `ImageContent[]`）直接追加进 JSONL，无独立附件落盘/ID 存储。
  - **Codex**：`codex-rs/core/src/tools/handlers/view_image.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/view_image.rs）：`view_image` 校验文件、`data_url_from_bytes("application/octet-stream", &file_bytes)` 把原始字节编成 data URL，`to_response_item` 返回 `FunctionCallOutputContentItem::InputImage { Inline { image_url } }`；`log_output()` 输出 `<image data URL omitted: {len} bytes>`，显式保证人类可读日志不落图片数据；sanitizer 路径先检查 `MAX_SANITIZED_IMAGE_BYTES` 并 `resize_image`。
  - **Claude Code / Agent SDK**：官方 custom tools 文档（https://code.claude.com/docs/en/agent-sdk/custom-tools?tool=claude）规定工具 `content` 块支持 `type: "image"`：`data` 为纯 Base64（禁止 `data:image/...;base64,` 前缀）、`mimeType` 必填，PNG/JPEG/GIF/WebP 作为视觉输入，其他类型保存为文件并把路径作为文本返回；tool result 会进入会话 transcript。
  - **DeepSeek Harness**：官方附件包文档（https://www.npmjs.com/package/@deepseek-ai/dsh-attachment-local 、https://www.npmjs.com/package/@preambient/dsh-attachment）显示图片通过 `saveImages` 类入口校验/归一化后进入内容寻址对象存储，会话日志只存引用与验证后的元数据（`{ type: 'image', attachment: { attachmentId } }` / `sha256:`），不存 Base64；`dttxorg/deepseekeyes` 架构文档（http://raw.githubusercontent.com/dttxorg/deepseekeyes/HEAD/docs/architecture.md）说明 MCP 图片块先解码并一次性提交 `ctx.attachments.saveImages()`，批量校验失败时不发布任何前缀引用，工具结果图片走同一附件接缝。
  - **ZCode**：`@gugu-acp/zcode-acp` 文档（https://www.npmjs.com/package/@gugu-acp/zcode-acp）：PDF/图片字节作为 native attachments 转发，其他二进制资源私有暂存在 `$ZCODE_HOME/v2/acp-attachments`，单图上限 10 MiB，非法 Base64/超限报错，暂存文件持久供 native tool 读取与 session resume；`@gugu-acp/zcode-acp` 的协议文档说明 ACP `resource`/image block 转成 native `attachments` 数组携带 `kind/filename/mimeType/sizeBytes/dataBase64`。
  - **Grok Build**：`infer-xai` 文档（https://docs.rs/infer-xai/0.1.0/infer_xai/）说明 MCP 结果的 `McpOutcome::Content` 可以把 `GrokBuildMcpResultPart::Image(GrokBuildImage::Png(bytes))` 与文本交错返回，支持 PNG/JPEG/WebP/静态 GIF；图片以编码字节（非 Base64/像素/路径）保留在历史中供后续轮次重发，并按出现顺序分配 `asset_ids`（相同字节重复出现也各有 ID），不支持动态 GIF。
- 结论：主流都把工具返回的图片当作**结构化 image 内容/附件**而非文本：先按真实字节验证格式并（可选）缩放/归一化，再把图片字节与文本结果分离；Codex 明确让日志只输出省略提示、DeepSeek 只在会话日志存引用与元数据，Pi/Claude 在消息/响应项里存 Base64 图片块。Moros 现有契约是“事件 JSONL 只写元数据 + 会话 `attachments/<id>` 存原始字节”，与 DeepSeek 的“日志只存 ref/元数据”方向一致，同时保持 Pi/Claude 的工具结果图片块输入形式（`ToolImageInput` 使用 Base64 + 声明 MIME/尺寸，入库时按真实字节重新嗅探）。

**五问结论**

- 是否做复杂了？不复杂。只迁一个函数：`store_tool_images` + `ToolImageInput` + 类型化 `ToolImageError` + 私有 Node 语义 Base64 解码器 + 私有 32 位 hex ID 生成器；复用已迁移的 `validate_image_buffer`（从 `prepare_image_buffer` 抽出的纯校验/嗅探部分）与 `AttachmentStore::put`。不引入 pipeline/harness 的大结构，不做回滚/批处理/并行，不改事件 schema。
- 有没有更好的实现方案？
  1. **避免重复 Base64 编码**：原 TS `storeToolImages` 调 `prepareImageBuffer` 会 `bytes.toString("base64")` 生成完整 Base64 却只取 `mediaType/width/height`，大图（上限 8 MiB）白分配约 10.7 MiB 字符串。Rust 在 `session/image_file.rs` 抽出 `pub(crate) fn validate_image_buffer(bytes) -> Result<ImageBufferMetadata, ImageFileError>`（嗅探 → 边长 >2000 → 体积 >8 MiB），`prepare_image_buffer` 调它后再 `encode_base64`；行为与文案完全不变，`store_tool_images` 只做校验拿元数据，不生成 Base64。
  2. **Node 宽松 Base64 解码**：不引 `base64` crate，私有 `decode_base64(&str)` 单遍 O(n) 扫描：跳过所有非字母表字符、`-`/`_` 映射 62/63、遇到 `=` 立即停止、按 6-bit 累积满 8 位输出字节、尾部余位丢弃；输出容量 `data.len()/4*3` 预分配。与 Node v22 实测向量逐条对齐（含多余 `=`、缺失填充、非法字符、换行、URL-safe、非 ASCII、截断）。
  3. **无新依赖生成 32 位 hex ID**：沿用 `support/atomic_file.rs` 的“pid + 进程内 `AtomicU64` 自增 + 纳秒时间”无 uuid/rand 思路，用 SplitMix64 把 `nanos`、`pid`、`counter` 混成 64+64 位输出 32 位小写 hex；同进程内 counter 不同 → 输出不同（mix 为双射），跨进程有 pid+时间差异，碰撞概率可忽略。满足 `AttachmentStore` 的 `[A-Za-z0-9_-]+` 与 TS 32 位 hex 形状（不保证 UUID v4 version/variant 位；仓库无任何代码校验 UUID 版本）。
  4. **类型化错误**：`ToolImageError { StorageNotConfigured, Image(ImageFileError), Attachment(AttachmentStoreError) }`；`Display` 对未配置输出逐字 `Tool image storage is not configured`，其余透传底层错误文案；`Error::source` 保留原因链，`From` 便于 `?` 传播。
  5. **顺序与失败语义**：严格按 TS：`images` 为空先返回空 `Vec`（即使未配置存储）；非空但 `attachments` 或 `session_directory` 任一缺失才报未配置；按输入顺序逐个解码→校验→生成 ID→`put`→push 元数据；任一步失败立即返回，不回滚之前已写入的文件（与 TS 一致，且管线失败时不会追加 `tool.result` 事件）。输出 `Vec<UserInputImage>` 使用真实嗅探的 `media_type/width/height`、`bytes = bytes.len() as u32`（已由 8 MiB 上限保证不溢出）、`source_url: None`。
- 能否用最小代码实现？可以。`core/src/tools/tool_images.rs` 约 110 行实现（含少量单测另计），`tools/mod.rs` 增加模块声明与导出，`session/image_file.rs` 仅抽函数不改行为；0 新依赖、0 配置/事件/磁盘格式变化。
- 性能是否最好？是。Base64 解码单遍线性、单次预分配；图片校验只读文件头不完整解码；不产生无用的重新编码 Base64 字符串（比 TS 少一次 O(n) 分配和编码）；写入只落一次原始字节（`AttachmentStore::put` 原子写）；ID 生成 O(1) 无系统熵池阻塞；循环串行与 TS 一致，保证顺序与首错即停。
- 主流 agent harness 是否一致？**核心行为一致，保留 Moros 会话内附件引用模型**：
  - 一致处：工具返回图片以结构化方式处理而非混入文本；按真实字节校验格式与尺寸/体积；文本结果/日志不包含图片 Base64（Codex `log_output` 省略、DeepSeek 只存 ref、Moros 事件只写 `UserInputImage` 元数据）；输出给事件/历史的是元数据/引用，图片字节进入受控存储；失败显式报错且不产生事件引用。
  - 差异及判断：Pi/Claude 把 Base64 图片块内联在消息/会话 JSONL，Codex 在响应项里用 data URL；Moros 沿用已确认的“事件只存 `attachmentId/mediaType/width/height/bytes` + `attachments/<id>` 原始字节”（`tool-images.test.ts` 明确断言 JSON 不含 Base64，文件字节数等于元数据 `bytes`），更接近 DeepSeek 的 ref 模型。DeepSeek 另有完整解码/归一化/内容寻址和批量无前缀发布，Pi 会 auto resize/转码，Codex 会 decode/sanitize/resize；Moros 当前 `image_file` 决定不缩放/不转码、保留原始字节，本次保持同一决策，仅复用其真实字节校验；`ToolImageInput` 的声明 `mediaType/width/height` 与 TS 一样被忽略，输出以嗅探结果为准（与主流“真实字节优先”一致）。Grok Build 将原图字节与 `asset_ids` 保留在历史、ZCode 暂存私有文件，Moros 用会话附件目录 + 事件引用，生命周期随会话目录。Node 宽松 Base64 是 Moros TS 管线既有行为（从 `Buffer.from(data,"base64")` 迁移）；模型输入层的 `llm/messages` 仍保持标准 Base64 严格校验，不混淆两处语义。

**设计决策**

- `core/src/session/image_file.rs`：抽出 `pub(crate) struct ImageBufferMetadata { pub(crate) media_type, width, height }` 与 `pub(crate) fn validate_image_buffer(&[u8]) -> Result<ImageBufferMetadata, ImageFileError>`；`prepare_image_buffer` 调用它后 `encode_base64`，输出不变。`session/mod.rs` 增加 `pub(crate) use image_file::validate_image_buffer;`。
- 新增 `core/src/tools/tool_images.rs`：
  - `pub struct ToolImageInput { pub media_type: ImageMediaType, pub data: String, pub width: u32, pub height: u32 }`（`Debug, Clone, PartialEq, Eq`）。
  - `pub enum ToolImageError { StorageNotConfigured, Image(ImageFileError), Attachment(AttachmentStoreError) }`（`Display`/`Error::source`/`From`）。
  - `pub async fn store_tool_images(images: &[ToolImageInput], attachments: Option<&AttachmentStore>, session_directory: Option<&Path>) -> Result<Vec<UserInputImage>, ToolImageError>`。
  - 私有 `decode_base64` / `base64_value` / `new_attachment_id` / `mix64` + `static ATTACHMENT_ID_COUNTER: AtomicU64`。
  - 单元测试：Node Base64 宽松解码向量；ID 32 位小写 hex 与 1000 次唯一性；未配置错误文案。
- `core/src/tools/mod.rs`：`pub mod tool_images;` 并 re-export `ToolImageError`、`ToolImageInput`、`store_tool_images`。
- 集成测试 `core/tests/tools_tool_images.rs`：空数组未配置也返回空；单张 PNG 落盘+元数据+声明字段被忽略+JSON 形状无 Base64；多张按顺序、不同 ID、文件长度与 `bytes` 一致；未配置存储报错；损坏图片/超 2000 边长报对应错误且不写文件；宽松 Base64 带空白/缺填充也能还原同样 70 字节；`attachments` 被文件占用等存储错误透传。

**实现产出（2026-12-19 第三十八条完成）**

- 修改 `core/src/session/image_file.rs`：新增 `pub(crate) struct ImageBufferMetadata { media_type, width, height }` 与 `pub(crate) fn validate_image_buffer(&[u8]) -> Result<ImageBufferMetadata, ImageFileError>`（嗅探 → 边长 >2000 → 体积 >8 MiB）；`prepare_image_buffer` 改为调用 `validate_image_buffer` 后再 `encode_base64`，公开行为与错误文案完全不变。
- 修改 `core/src/session/mod.rs`：增加 `pub(crate) use image_file::validate_image_buffer;`。
- 新增 `core/src/tools/tool_images.rs`：
  - 公开 `ToolImageInput { media_type: ImageMediaType, data: String, width: u32, height: u32 }`（`Debug, Clone, PartialEq, Eq`）。
  - 公开 `ToolImageError { StorageNotConfigured, Image(ImageFileError), Attachment(AttachmentStoreError) }`：`Display` 输出逐字 `Tool image storage is not configured` / 底层错误文案；`Error::source` 暴露 `Image`/`Attachment` 原因；实现 `From<ImageFileError>` 与 `From<AttachmentStoreError>`。
  - 公开 `pub async fn store_tool_images(images: &[ToolImageInput], attachments: Option<&AttachmentStore>, session_directory: Option<&Path>) -> Result<Vec<UserInputImage>, ToolImageError>`：空切片先返回空 `Vec`；任一存储配置缺失返回 `StorageNotConfigured`；否则按顺序解码 `data` → `validate_image_buffer` 取真实字节嗅探的 `media_type/width/height` → `new_attachment_id()` 生成 32 位小写 hex ID → `AttachmentStore::put` 原始字节 → 产出 `UserInputImage { attachment_id, media_type, width, height, bytes, source_url: None }`；首个错误立即返回，不回滚先前已写文件。
  - 私有 `decode_base64` / `base64_value`：Node `Buffer.from(data, "base64")` 宽松语义（跳过空白与非法字符、`-`/`_` → 62/63、遇 `=` 停止、容忍缺失填充、丢弃尾部余位、`String::with_capacity(len/4*3)` 单次预分配）。
  - 私有 `new_attachment_id` / `mix64` + `static ATTACHMENT_ID_COUNTER: AtomicU64`：`nanos + pid + counter` 经 SplitMix64 混出 64+64 位输出 32 位小写 hex，无 uuid/rand 依赖。
  - 模块内 3 个单元测试：`decodes_base64_like_node_buffer`（29 组向量：标准、缺失/多余填充、空白换行、非法字符、URL-safe `-`/`_`、`=` 截断、非 ASCII、尾部余位）；`generates_unique_32_hex_attachment_ids`（1000 次均为 32 位小写 hex 且无重复）；`storage_not_configured_error_has_exact_message`。
- 修改 `core/src/tools/mod.rs`：增加 `pub mod tool_images;`，re-export `ToolImageError`、`ToolImageInput`、`store_tool_images`。
- 新增 `core/tests/tools_tool_images.rs`（7 个集成测试）：
  - `stores_png_as_attachment_and_returns_sniffed_metadata`：声明为 JPEG 99×99 的输入实为 1×1 PNG，输出真实嗅探 `image/png`/1/1/70 bytes、无 `sourceUrl`、ID 为 32 位小写 hex、`AttachmentStore::get` 读回 70 字节 PNG 签名、事件元数据 JSON 不含 Base64。
  - `stores_multiple_images_in_order_with_distinct_ids`：PNG/GIF/PNG 三张按输入顺序输出 `[70, 34, 70]` 字节、ID 互不相同、文件长度与元数据一致。
  - `empty_images_returns_empty_even_without_storage`：空数组即使 `attachments`/`session_directory` 都为 `None` 也返回空 `Vec`。
  - `requires_attachments_and_session_directory_for_non_empty_images`：非空图片缺任一配置（或都缺）均报 `StorageNotConfigured` 且文案逐字匹配、不创建目录。
  - `rejects_corrupt_and_oversized_images_without_writing`：`"!!!!"` 解码为空 → `Image(UnsupportedOrCorrupt)` 与原文案；2001×2001 PNG 头 → `Image(DimensionsTooLarge { 2001, 2001 })` 与原文案；均不创建会话目录。
  - `accepts_lenient_base64_with_whitespace_invalid_chars_and_missing_padding`：去掉 `==` 并插入换行与 `*` 的 PNG Base64 仍还原为 70 字节、有效 PNG。
  - `propagates_attachment_storage_errors`：`attachments` 被普通文件占用时返回 `Attachment(Io(_))` 且 `source()` 非空。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --quiet` 全绿；测试基线 **396 → 406**（单元 28→31，新增集成测试 7）。

**踩坑 / 已知差异**

- 首次运行 `cargo test --workspace --quiet` 时既有测试 `core/tests/llm_client.rs::client_and_per_call_retry_limits_compose` 在 Windows 回环连接上偶发 `Os { code: 10035, kind: WouldBlock }`；重跑即通过，随后完整 `fmt + clippy + test` 复跑全绿，与本次改动无关（未改 `llm` 模块）。
- `new_attachment_id()` 不含 UUID v4 的 version/variant 固定位，但长度/字符集/用途与 `randomUUID().replaceAll("-", "")` 一致；仓库与事件 schema 只要求非空安全字符串，`AttachmentStore` 仅接受 `[A-Za-z0-9_-]+`，不校验 UUID 版本，避免为格式位引入 `uuid`/`rand` 依赖。
- 抽出 `validate_image_buffer` 后 `store_tool_images` 不再做无用的重新 Base64 编码（原 TS 会为 `prepareImageBuffer` 的 `data` 字段分配再丢弃）；`prepare_image_buffer` 的输出测试与错误顺序未变。
- 宽松 Base64 仅用于 `store_tool_images`（对齐 TS `Buffer.from(data, "base64")`）；模型请求消息层的 `llm/messages` 标准 Base64 严格校验保持不变。

**下一步**：完成 `tools/tool_images` 实现与测试全绿后，进入 `tools/mod`（Tool trait / registry）与 `tools/builtin` 各内置工具的迁移。

---

## 2026-12-19 · 阶段 3：`tools/mod`（Tool trait / 注册表）（原 `harness/types.ts` ToolDefinition + `harness/pipeline.ts` 注册表 → `core/src/tools/mod.rs`）

**调研来源**

- 原实现（TS 没有独立 `tools/mod.ts`）：
  - `packages/core/src/tools/index.ts` 只是 re-export；`ToolDefinition` / `ToolResult` / `ToolContext` / `ToolImageInput` / `PipelineResult` 定义在 `packages/core/src/harness/types.ts`（50–110 行）。
  - `ToolDefinition { name, description, schema: ZodType, resource: "read"|"write"|"shell", parameters?: Record<string, unknown>, risk?: RiskAssessment, paths?(args), applyResolvedPaths?(args, paths), command?(args), isConcurrencySafe?(args), execute(args, context): Promise<ToolResult> }`。
  - `ToolResult { content, isError?, changedPaths?, paused?, images?: ToolImageInput[] }`；`ToolPipeline` 在构造时 `new Map(options.tools.map(tool => [tool.name, tool]))` 形成注册表（`packages/core/src/harness/pipeline.ts:73-76`）；`run` 依次：查表（未知报 `Unknown tool: ${name}`）→ 检查 `signal.aborted` → `tool.schema.safeParse(rawArgs)`（失败 reason `invalid-arguments`，消息用 Zod error.message）→ `PreToolUse` hook → `tool.paths?.(args)` 逐个 `resolveSandboxPath`（write 工具 `allowMissingLeaf`；read 工具带 spillDirectory 豁免）→ `tool.applyResolvedPaths?.(args, resolvedPaths)` → `tool.command?.(args)` → 决定 `risk`（固定 risk 优先，否则命令文本分级 / 文件写入 `FILE_TOOL_RISK`）→ denylist → `policy.access[tool.resource]` → 审批 → write 快照 → 以 `{ toolCallId, sessionId, projectRoot, roots, policy, signal, writeOutput, requestUserInput }` 调 `execute(executedArgs, context)`（抛错转 `{ content: errorText(error), isError: true }`）→ `PostToolUse` hook → OutputCollector → `storeToolImages` → `tool.result` 事件（含 `storedImages`）→ 返回 `{ ...result, content: collected.text, storedImages }`。
  - `packages/core/src/core.ts:2303-2310`：给模型的工具 schema 是 `{ name, description, parameters: tool.parameters ?? z.toJSONSchema(tool.schema) }`；`system-prompt.ts:162` 只用 `name` + `description` 首句；四个 LLM 适配器只消费 `name/description/parameters`（`ModelTool` 已在 Rust `llm/types.rs` 存在，`parameters: JsonObject`）。
  - `tools/builtin.ts` 按固定顺序返回工具数组：`read, glob, grep, edit, write, todo, createShellToolForPlatform(...), web_fetch, web_search, ...(lspManager ? lsp 工具 : []), ...(taskRunner !== undefined ? [task] : [])`；`core.ts` 再追加 memory / background / subagent 工具与 MCP 工具，顺序会影响给模型的工具列表与系统提示词。
  - 内置工具用到的 `ToolContext` 字段：`bash` 用 `signal/projectRoot/roots/writeOutput`；`background-task` / `subagent-task` 用 `signal/projectRoot/sessionId`；`lsp` 用 `roots/signal`；`web-fetch` 用 `signal`；`ask-user` 用 `requestUserInput/sessionId/toolCallId/signal`（`requestUserInput` 与问题类型尚未迁移，留到 `ask_user` 那一步）。**所有内置工具都没有读取 `context.policy`**；`policy` 只由管线用于执行前准入与审批。
  - `ToolContext` 会传给工具，但 `execute` 参数已在管线按 schema 解析/补默认值；工具内部用 `asToolArguments(args)` 收窄，`read`/`write`/`edit`/`glob`/`grep`/`lsp` 的 `applyResolvedPaths` 都是把 `paths[0]` 写回 `args.path`；`isConcurrencySafe` 仅 `read/glob/grep/lsp_*/web_fetch/web_search` 显式返回 `true`，其余缺省独占（`agent-loop.ts` 用 `tools.isConcurrencySafe(invocation) === true` 判定并行）。
- 主流 agent harness 调研（六家）：
  - **pi agent**：`packages/agent/src/types.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/agent/src/types.ts）+ `packages/ai/src/types.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/ai/src/types.ts）：`AgentTool<TParameters, TDetails> extends Tool { name, description, parameters /* JSON Schema */ }`，新增 `label`、`prepareArguments?`、`outputSchema?`、`execute(toolCallId, params, signal?, onUpdate?) => Promise<AgentToolResult>`、`replay?`、`executionMode?: "sequential" | "parallel"`；`AgentToolResult { content: (TextContent|ImageContent)[], details, structuredContent?, usage?, isError?, terminate? }`。模型可见的 JSON Schema `parameters` 与执行体分离；工具参数在进入 `execute` 前已按 schema 校验（`beforeToolCall` 注释明确 “after arguments have been validated”）；并发性是工具字段/选项，没有集中式 registry class，agent loop 直接按工具名匹配。Pi 默认 `executionMode = "parallel"`，单工具可用 `executionMode: "sequential"` 覆盖。
  - **Codex**：`codex-rs/core/src/tools/registry.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/registry.rs）：`ToolRegistry` 用 `IndexMap<ToolName, RegisteredTool>` 保持注册顺序；`CoreToolRuntime: ToolExecutor<ToolInvocation>`，注册表存 `Arc<dyn CoreToolRuntime>`；`register_trusted` 对重名 `error_or_panic("tool {name} already registered")`，`register_external` 对重名只告警并跳过（不覆盖）；提供 `supports_parallel_tool_calls(name)`、`tool_exposure(name)`、`entries()` 等按工具元数据查询；`immutable_spec() -> Option<&Arc<ToolSpec>>` 缓存模型侧规格；dispatch 时按 `ToolInvocation` 交给具体 runtime，工具输出/失败走结构化结果。
  - **Claude Code / Agent SDK**：官方文档（https://code.claude.com/docs/en/agent-sdk/custom-tools?tool=claude）：自定义工具由四部分组成：`name`（唯一标识）、`description`、`input schema`（TS 用 Zod，Python 用类型字典或完整 JSON Schema）、`handler(args)`；SDK 验证参数后把 validated args 传给 handler；handler 返回 `{ content: blocks[], structuredContent?, isError? }`（content block 支持 text/image/audio/resource/resource_link）；工具通过 `createSdkMcpServer({ name, version, tools })` 装入进程内 MCP server，模型侧以 `mcp__<server>__<tool>` 调用，权限/审批在 server 外层用 `tools` policy 或 `canUseTool` 处理。没有额外暴露内部 registry 实现，官方契约就是“名字+描述+schema+handler + 返回结构化 content/isError”。
  - **DeepSeek Harness**：官方 `@deepseek-ai/dsh-tools` npm 文档（https://www.npmjs.com/package/@deepseek-ai/dsh-tools）：`ctx.tools.register(definition) => dispose`；同一层内重名**抛错**；`ToolDefinition = ToolSchema + 必填 output { schema, render, presentationMeta? } + execute(args, exec)`；注册时校验 output 声明与 `timeoutMs`；`defineTool` 在执行前验证模型参数，缺失必填/类型错误/enum 非法/嵌套违规转 `ToolArgsError (INVALID_ARGS)` 走普通 error-result 路径，不进入 policy/body；原始 JSON Schema 工具自行校验输入；schema 自动进入系统提示词装配；`isConcurrencySafe(args)` 仅当**精确返回 `true`** 才允许并发，未声明/非法/抛错都保持独占；还有 pre-execute allow/deny/ask 闸门、同步 guard、post-execute、作用域分层（全局/agent，agent 层同名可遮蔽全局但不能同层重名）。
  - **ZCode**：源码导览（https://pyshine.com/ZCode-Z-Ai-Coding-Agent-Harness-Source-Tour/，对应仓库 `apps/zcode-cli/packages/core/src/tool/registry.ts`、`scheduler.ts`）：工具注册表按名字存工具，并携带丰富元数据 `readOnly`、`destructive`、`concurrentSafe`、`needsApproval`、超时、输出预算；调度器把模型返回的一批调用建依赖图、拓扑排序成并行波次，破坏性工具不并行、只读默认可并行（并发上限默认 10）；权限判断在调度管线内完成；给 provider 的契约带使用说明（usage instructions）。
  - **Grok Build**：`xai-grok-tools/src/lib.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/lib.rs）导出 `pub mod registry`、`types`、`implementations`、`tool_taxonomy` 等；`types/definition.rs` 只是模型 API 的 `FunctionTool / ToolDefinition / ToolType`（重新导出自 `xai_tool_types`），第三方声明（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/THIRD_PARTY_NOTICES.md）说明移植工具被 “adapted to this crate's `Tool` trait and runtime”；架构拆解文章（https://shivam2003.com/posts/grok-build-4-tool-layer，核对提交 `c68e39f...`）总结：`ToolDefinition` 属于模型可见侧（稳定 name、description、JSON 参数 schema），工具 = 模型 schema + 受权实现，过滤/权限拒绝/沙箱是不同控制，失败与拒绝要以结构化观测返回，并发需要调用身份、路径感知锁、有界输出与清理。
- 结论：六家都把**模型可见的工具规格（name/description/JSON Schema）**与**可执行工具实现**分开，并按唯一名字调度；参数在执行体前校验（Pi/Claude/DeepSeek 明确）；并发能力是工具声明或元数据，默认保守独占（DeepSeek 精确 `true` 才并行、ZCode 破坏性不并行；Pi 默认并行但可显式 sequential）；重名在注册期显式失败（DeepSeek 同层抛错、Codex trusted 重名报错/external 跳过）而不是静默覆盖。Moros TS 把 zod schema 和 execute 合在 `ToolDefinition` 里、注册表是 `Map` 且重名静默后者覆盖；Rust 版按主流拆成 `Tool` trait（`parameters()` 返回模型 JSON Schema，`parse_arguments()` 做校验/默认值，`execute()` 只做执行）和独立 `ToolRegistry`，保留 Moros 既有的路径/命令/并发元数据方法供后续 `harness/pipeline` 使用。

**五问结论**

- 是否做复杂了？没有。只做两件事：对象安全的 `Tool` trait（包含模型规格 + 参数解析 + 路径/命令/并发默认方法 + 异步 `execute`）和保持顺序的 `ToolRegistry`。不搬 `ToolPipeline`（审批/快照/hook/风险/OutputCollector 仍归后续 `harness/pipeline`），不引入 `zod`/`schemars`/`async-trait`，不把 `policy`、`risk`、`requestUserInput` 这些尚未迁移的 harness 概念提前塞进工具层。
- 有没有更好的实现方案？
  1. **对象安全 trait + 手写 boxed future**：`fn execute<'a>(&'a self, arguments: JsonObject, context: &'a ToolContext) -> ToolFuture<'a, Result<ToolResult, ToolError>>`，`ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>`。Rust 的 `async fn in trait` 不能直接用于 `dyn Tool`，但为它加 `async-trait` 依赖或像计划里设想的那样做 `Tool<Args>` + `DynTool` 适配层，都会增加样板；单层 `Arc<dyn Tool>` 直接注册（Codex 的 `Arc<dyn CoreToolRuntime>` 同思路）是当前 20 个左右工具规模下最小实现。
  2. **参数用 `JsonObject` 而非 `Value`**：模型工具调用参数本来就是 JSON 对象（`llm::CanonicalToolCall.arguments: JsonObject`、`ModelTool.parameters: JsonObject`）；`parse_arguments(&JsonObject) -> Result<JsonObject, String>` 默认 clone，内置工具需要补默认值/类型校验时覆写并用 serde 结构体解析；MCP/外部工具保持默认（只要求对象，字段约束交给远端，与 TS `z.record(z.string(), z.unknown())` 一致）。`String` 错误消息直接对齐管线 `invalid-arguments` 的 `parsed.error.message` 用法，不另造复杂校验错误树。
  3. **注册表用 `Vec<Arc<dyn Tool>>` 保持插入序**：工具数在几十个量级，线性 `iter().find` 的几次短字符串比较比 HashMap 分配/哈希更省内存和代码，且天然保持与 TS `Map`/builtin 数组一致的顺序（系统提示词和模型工具列表顺序不变）。`iter()` 暴露插入序，`get(name)` 查找，`len/is_empty`。重复注册显式返回 `DuplicateToolError`（对齐 DeepSeek/Codex，避免 TS 静默覆盖掩盖接线错误；MCP 对外名称已由前缀唯一化，正常构建不会撞名）。
  4. **上下文只放工具真正会读的字段**：`tool_call_id`、`session_id`、`project_root`、`roots: Option<Vec<PathBuf>>`（`effective_roots()` 缺省回退 `[project_root]`，对齐 TS `context.roots ?? [context.projectRoot]`）、`signal: Option<CancellationToken>`（`tokio-util` 的 `sync` 模块已随现有依赖可用，无需新依赖；语义等价 AbortSignal，可 `is_cancelled()`/`cancelled().await`）、`write_output: Option<WriteOutput>`（`WriteOutput::new` 包一个 `Fn(String) -> Future<Output = ()>` 的 async 回调并隐藏 boxed future）。`policy` 内置工具无人读取，留给后续 pipeline/harness；`risk` 固定风险字段留给 `harness/risk` 迁移时在 trait 上补默认 `None` 的方法（那时再给 MCP/web_fetch/background_* 覆写），当前不会造成任何行为缺口；`request_user_input` 留给 `ask_user` 那一步（届时再补问题类型与字段）。
- 能否用最小代码实现？可以。只改 `core/src/tools/mod.rs`（trait + 类型 + 注册表 + 模块内单测）并新增 `core/tests/tools_registry.rs` 集成测试；0 新依赖、0 Cargo 改动、0 配置/事件/磁盘契约变化。
- 性能是否最好？是当前规模下最合适的：`Arc<dyn Tool>` 注册/传递 O(1) 引用计数；`get` 线性扫描几十个短名字，无哈希表内存和哈希计算；不预分配/不缓存重复的 schema（`parameters()` 按需构造，调用频率是每轮一次，和 TS `z.toJSONSchema` 相同）；`parse_arguments` 默认仅 clone 一次（TS Zod safeParse 同样生成新对象），工具可覆写做零多余拷贝的 serde 解析；每次 `execute` 仅一次 boxed future 分配，相对文件/进程/网络 I/O 可忽略；`Send + Sync` 保证未来并行工具调用可直接 `tokio::spawn`。
- 主流 agent harness 是否一致？**核心模型一致，按 Moros 既有契约保留差异**：
  - 一致处：模型规格与执行体分离，模型只拿 `name/description/parameters`；唯一名字 + 注册表调度；参数在执行前校验（`parse_arguments` 对应 Pi/Claude/DeepSeek 的验证阶段）；结果统一为 `content` + `is_error` + 图片附件输入，异常可转错误结果；并发安全查询默认独占、按参数判定（对齐 DeepSeek 的 `isConcurrencySafe(args)` 精确 true 才并行，以及 ZCode 的安全元数据思路；Pi 默认 parallel 是不同选择，Moros 已有 agent-loop 测试以缺省独占为契约，保持不变更安全）；重名注册显式失败（DeepSeek/Codex）。
  - Moros 特有 / 差异：`paths(args)`、`applyResolvedPaths(args, paths)`、`command(args)` 是 Moros 管线用于路径沙箱、入参路径写回、命令风险分级的钩子，其他家把它放在各自 scheduler/permission 层或在 shell 工具内部处理；保留这些默认方法，后续 pipeline 才能 1:1 保持现有行为。模型 schema 在 TS 由 Zod 推导，本次 Rust 工具由各工具提供 `JsonObject`（Claude Python/DeepSeek 也允许原始 JSON Schema，不冲突）。DeepSeek 的不可变 dispatch token、output schema 校验/渲染、分层作用域 guard、ZCode 的依赖图调度、Codex 的 spec 缓存与 exposure 属于各自管线增强，等迁到对应 harness/loop 功能时再按需评估，不在 Tool trait 里预埋。`risk` 固定风险、`context.policy`、`requestUserInput` 明确延后，迁移对应功能时补，不改变本步契约。

**设计决策**

- `core/src/tools/mod.rs` 新增（模块内实现/类型；`builtin.rs`、`builtins/` 仍留空待后续）：
  - `ToolResource { Read, Write, Shell }`：`#[serde(rename_all = "lowercase")]`，序列化值 `"read"`/`"write"`/`"shell"`，`Copy`。
  - `ToolImageInput` 复用 `tool_images::ToolImageInput`；`ToolResult { content: String, is_error: bool, changed_paths: Vec<String>, paused: bool, images: Vec<ToolImageInput> }`（`Default` 即成功空结果），提供 `ToolResult::text(..)` 与 `ToolResult::error(..)` 便利构造；`changed_paths` 保持 `Vec<String>` 对齐 TS `string[]` 与后续 snapshot 记录。
  - `ToolError { message: String }`：`Display` 输出 message，实现 `Error`、`From<String>`、`From<&str>`、`From<std::io::Error>`；`ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>`。
  - `WriteOutput`：`new<F, Fut>(write: F)` 包 async 回调，`async fn write(chunk: impl Into<String>)`；`Clone`、手写 `Debug`。
  - `ToolContext { tool_call_id: Option<String>, session_id: String, project_root: PathBuf, roots: Option<Vec<PathBuf>>, signal: Option<CancellationToken>, write_output: Option<WriteOutput> }`（`Debug, Clone`）；`ToolContext::new(session_id, project_root)`；`effective_roots(&self) -> &[PathBuf]` 在 `roots=None` 时返回 `[project_root]`。
  - `trait Tool: Send + Sync`：
    - 必填：`name(&self) -> &str`、`description(&self) -> &str`、`parameters(&self) -> JsonObject`（模型可见 JSON Schema）、`resource(&self) -> ToolResource`、`execute<'a>(&'a self, arguments: JsonObject, context: &'a ToolContext) -> ToolFuture<'a, Result<ToolResult, ToolError>>`。
    - 默认：`parse_arguments(&self, arguments: &JsonObject) -> Result<JsonObject, String>` 返回 clone；`paths(&self, _: &JsonObject) -> Vec<String>` 空；`apply_resolved_paths(&self, args, _: &[String]) -> JsonObject` 返回 clone；`command(&self, _: &JsonObject) -> Option<String>` None；`is_concurrency_safe(&self, _: &JsonObject) -> bool` false。
  - `ToolRegistry { tools: Vec<Arc<dyn Tool>> }`：`new()`/`Default` 空表；`register(Arc<dyn Tool>) -> Result<(), DuplicateToolError>`（重名报错且不改变原表）；`get(&str) -> Option<&dyn Tool>`；`iter() -> impl Iterator<Item = &dyn Tool>`（插入序）；`len()`/`is_empty()`；手写 `Debug` 只打印工具名（利于断言）。
  - `DuplicateToolError { name: String }`：`Display` = `Tool already registered: {name}`。
  - `tools/mod.rs` re-export 上述公开项；`lib.rs` 无需改动（`pub mod tools` 已存在）。
- 单元测试（`tools/mod.rs` 内）覆盖：resource 序列化标签；`ToolResult` 默认/构造；`ToolError` 文案与 `From`；`ToolContext::new`/`effective_roots`/`WriteOutput` 异步回调；dummy tool 的 trait 默认值与覆写；注册表顺序/查找/重名/iter/len。
- 集成测试 `core/tests/tools_registry.rs` 覆盖：跨模块注册并执行（含 `Arc` 共享、`Send + Sync` 下 `tokio::spawn`、写入 `write_output` 回调）、重名拒绝、默认方法行为。
- 暂不实现（明确延后）：`fn risk()`（随 `harness/risk` + pipeline 迁移补）、`ToolContext.policy`（工具不读）、`request_user_input`（随 `ask_user` 补）、`tools/builtin.rs` / `tools/builtins/*` 具体内置工具。

**实现产出（2026-12-19 第三十九条完成）**

- 修改 `core/src/tools/mod.rs`（改后共 666 行：实现 291 行 + 单测 375 行）：
  - 公共类型：`ToolResource { Read, Write, Shell }`（`Copy` + serde lowercase，序列化为 `"read"`/`"write"`/`"shell"`）；`ToolResult { content, is_error, changed_paths, paused, images }`（`Default, PartialEq, Eq`，`text()`/`error()` 便利构造）；`ToolError { message }`（`Display`/`Error`/`From<String>`/`From<&str>`/`From<io::Error>`）。
  - 异步基础设施：`ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>`；`WriteOutput`（`Arc<dyn Fn(String) -> ToolFuture<'static, ()> + Send + Sync>`，`new<F, Fut>` 接受直接返回 async block 的闭包并内部 `Box::pin`，`async fn write(impl Into<String>)`，`Clone` + 手写 `Debug`）。
  - `ToolContext { tool_call_id: Option<String>, session_id: String, project_root: PathBuf, roots: Option<Vec<PathBuf>>, signal: Option<CancellationToken>, write_output: Option<WriteOutput> }`（`Debug, Clone`）；`ToolContext::new(session_id, project_root)`；`effective_roots()` 在 `roots=None` 时返回 `slice::from_ref(&project_root)`（零分配）。
  - `pub trait Tool: Send + Sync`：必填 `name/description/parameters() -> Map<String, Value>/resource/execute`；默认方法 `parse_arguments`（clone）、`paths`（空）、`apply_resolved_paths`（clone）、`command`（None）、`is_concurrency_safe`（false）。`execute<'a>(&'a self, arguments: Map<String, Value>, context: &'a ToolContext) -> ToolFuture<'a, Result<ToolResult, ToolError>>`。
  - `ToolRegistry { tools: Vec<Arc<dyn Tool>> }`：`new()`/`Default`、`register(Arc<dyn Tool>) -> Result<(), DuplicateToolError>`（先 `get` 查重，重名不改表）、`get(&str) -> Option<&dyn Tool>`、`iter()`（插入序）、`len()`/`is_empty()`；手写 `Debug` 按顺序打印工具名；`DuplicateToolError { name }` 的 `Display` 为 `Tool already registered: {name}`。
  - 模块内 11 个单元测试：resource serde 标签；`ToolResult` 默认与构造；`ToolError` 文案与三个 `From`；`ToolContext::new`/`effective_roots`；`WriteOutput` 异步转发 chunk；`MinimalTool` 默认元数据方法；`EchoTool` 覆写 `parse_arguments`（补默认值/缺字段报错）、`paths`、`apply_resolved_paths`、`command`、`is_concurrency_safe`；取消信号先于写输出返回 `cancelled`；流式输出 + 文本结果；注册表顺序/查找/`Debug`；重名错误且不覆盖原项。
- 新增 `core/tests/tools_registry.rs`（275 行，3 个集成测试，跨 crate 公开 API）：
  - `registry_dispatches_registered_tools_through_public_api`：注册 echo + bare，按插入序 `iter`；校验 `parse_arguments` 默认值、`paths`、`apply_resolved_paths`、`command`、`is_concurrency_safe`、`resource`、`parameters`；通过 `WriteOutput` 收到 `stream:hihi`；把 `Arc<ToolRegistry>` 与克隆的 `ToolContext` 移入 `tokio::spawn` 执行工具，验证 `Tool`/`ToolContext` 的 `Send + Sync` 与 future `Send`，首任务捕获的 chunk 保留后再追加 `stream:spawned`。
  - `duplicate_registration_is_rejected_without_overwriting`：重名返回 `DuplicateToolError { name: "echo" }`、文案逐字匹配、`len == 1`、原工具描述与 `is_concurrency_safe` 未被覆盖。
  - `bare_tool_uses_default_trait_methods`：只实现必填方法的工具验证 `parse_arguments`/`paths`/`apply_resolved_paths`/`command`/`is_concurrency_safe` 默认值与 `execute` 正常返回。
- 校验结果：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --quiet` 一次通过全绿；测试基线 **406 → 420**（单元 31→42，新增集成测试 3）。

**踩坑 / 已知差异**

- 没有新增依赖：手写 `Pin<Box<dyn Future + Send + 'a>>` 解决 `dyn Tool` 的异步方法对象安全；`CancellationToken` 来自已有的 `tokio-util`（`pub mod sync` 不受 feature 门控，当前 `features = ["rt"]` 可直接用），`ToolContext` 的 `Debug` 也依赖它已实现 `Debug`。
- 参数边界取 `Map<String, Value>`（不引入 `llm::JsonObject` 别名）以保持 `tools` 不依赖 `llm` 模块；`ModelTool.parameters` 同为 `Map<String, Value>`，后续 core 装配模型工具时可直接赋值无需转换。
- `ToolRegistry` 的 `Vec` 线性查找在几十个内置/MCP 工具规模下省掉哈希表内存与哈希开销，并保留插入序；如果未来工具数量达到几百个，再评估加 `HashMap<name, index>`，本次不提前复杂化。
- 重名策略从 TS `Map` 的“后者静默覆盖”改为显式 `DuplicateToolError`（对齐 DeepSeek 同层抛错与 Codex trusted 重名报错）；正常装配（内置 + 已前缀化 MCP 名称 + 条件追加工具）不会重名，因此不改变任何用户可见行为。
- 延后项：`risk()` 固定风险字段等 `harness/risk` 迁移时补（默认 `None`）；`ToolContext.policy` 所有内置工具都不读，等 `harness/pipeline` 接入时再评估是否需要；`request_user_input` 随 `ask_user` 工具一起补。当前 trait/注册表已能承载除这些字段外的全部 TS `ToolDefinition` 行为。
- 与 TS 的语义差异：TS `tool.schema.safeParse` 由 Zod 隐式做类型校验/默认值/未知键剥离，Rust 的 `parse_arguments` 默认仅接受对象并原样 clone，具体字段校验与默认值由各工具覆写实现（后续内置工具逐个按 TS schema 对齐报错文案与默认值，如 `read` 的 `offset=0`/`limit=1000`）。

**下一步**：完成 `tools/mod`（Tool trait / 注册表）实现并全绿后，进入 `tools/builtin`（内置工具装配顺序与 `BuiltinToolOptions`）及各内置工具逐个迁移。

---

## 2026-12-19 · 阶段 3：`tools/builtins/read`（read 工具）（原 `packages/core/src/tools/builtins/read.ts` → `core/src/tools/builtins/read.rs`）

> 说明：上一条把下一步写成 `tools/builtin`（内置工具装配），但 `builtin.ts` 的装配函数依赖全部具体工具类型；Rust 侧尚无任何内置工具，提前写装配只会是引用占位符的空壳。因此本步先迁第一个内置工具 `read`，待所需工具迁完后再做 `tools/builtin` 装配。

**调研来源**

- 原 TS 实现与基线：
  - `packages/core/src/tools/builtins/read.ts`（已通读）：工具名 `read`，资源 `read`，`paths(args) = [args.path]`，`applyResolvedPaths` 把 `resolvedPaths[0]` 写回 `path`，`isConcurrencySafe: () => true`。
  - Schema：`path: z.string().min(1)`；`offset: z.number().int().nonnegative().default(0)`；`limit: z.number().int().positive().max(20_000).default(1000)`。给模型的 JSON Schema 由 `z.toJSONSchema` 生成，实测（Node 22 + 仓库内 Zod）原文为：`{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"path":{"type":"string","minLength":1,"description":"Workspace-relative or absolute file path."},"offset":{"default":0,"description":"Zero-based line offset to start from; returned lines are prefixed with 1-based line numbers.","type":"integer","minimum":0,"maximum":9007199254740991},"limit":{"default":1000,"description":"Maximum number of lines to return; one call also stops at 16 KiB.","type":"integer","exclusiveMinimum":0,"maximum":20000}},"required":["path","offset","limit"],"additionalProperties":false}`；Zod 校验会剥掉未知键、按 `path, offset, limit` 顺序输出并补默认值；错误 `issue.message` 实测为 `Invalid input: expected string, received undefined`、`Too small: expected string to have >=1 characters`、`Too small: expected number to be >=0`、`Invalid input: expected int, received number`、`Too small: expected number to be >0`、`Too big: expected number to be <=20000`、`Invalid input: expected number, received string`、`Too big: expected int to be <=9007199254740991` 等。
  - 执行行为：`stat` 缺失（`isMissingPath` 仅 ENOENT）报 `Path does not exist: ${path}`；目录报 `Path is a directory; use glob or grep to list or search it`；`size === 0` 先返回 `(empty file)`；`size > 32 * 1024 * 1024` 报 `File is ${size} bytes, over the ${MAX_FILE_BYTES}-byte read limit; use grep to locate content`；按 `extname(path).toLowerCase()` 判断 `png/jpg/jpeg/webp/gif`，命中即 `readFile` 整个文件交给 `prepareImageBuffer`（内部按实际字节嗅探格式、校验 ≤2000 边长与 ≤8 MiB，并编码 Base64），返回 `content: "Image file (${image.mediaType}, ${info.size} bytes): ${basename(path)}"` 与 `images: [image]`；否则 `startsBinary` 读前 8192 字节找 NUL，命中返回 `Binary file (${size} bytes); inspect it with the shell`；其余走 `createReadStream(path, { encoding: "utf8" })` + `readline.createInterface({ crlfDelay: Infinity })` 流式逐行读取。
  - 行读取：每行计数 `total += 1`（1-based），首行（`total === 0` 时）去掉开头 `\uFEFF`；`total <= offset || stopped || selected.length >= limit` 时跳过（不占内存、不计字节）；选中行 `size = Buffer.byteLength(line, "utf8") + 12`，若 `bytes + size > READ_RESULT_MAX_BYTES (16 KiB)`：若 `selected.length === 0` 则 `truncateLine(line, 16384)`（`utf8BoundaryEnd(buffer, 16381)` + `"..."`）压入并置 `stopped = true`，否则直接 `stopped = true`；未超预算则累加 `bytes` 并压入。流读完后仍继续计数总行数。`offset >= total` 返回 `(no content: offset ${offset} is past the end of a ${total}-line file)`；正常输出每行 `String(offset+index+1).padStart(String(total).length, " ") + "\t" + line`；若 `end = min(offset + selected.length, total) < total` 追加 `\n\n[Showing lines ${offset+1}-${end} of ${total}. Use offset=${end} to continue.]`。
  - 原 TS 测试 `packages/core/tests/read-tool.test.ts`（3 个测试，已实跑 vitest 全过）：小文件带行号；3000 行大文件提前停止并给续读提示；40000 字符单行被截断、续读从下一行开始。
  - Node readline 实测（本机 Node 22）：`\n`、`\r\n`、`\r` 都是换行符；`a\r\r\nb` → `["a","","b"]`；末尾换行不多产生空行（`a\nb\n` → `["a","b"]`，`\n` → `[""]`，`a\n\n` → `["a",""]`）；首行 BOM 不自动去除（TS 自己 strip）；非法 UTF-8 按 U+FFFD 替换（`a\xffb` → `ab`，截断的 3 字节序列 `\xe2\x82` → 单个 ``）；原 TS 工具实测 `empty.txt` → `(empty file)`、`\n` → `1\t`、`bom.txt` → `1\talpha\n2\tbeta`、`bomonly.txt` → `1\t`、`\r` 换行与 `\r\n` 同样按行拆分、`nul.txt` → `Binary file (4 bytes); inspect it with the shell`。
- 主流 agent harness 调研（六家）：
  - **pi agent**：`packages/coding-agent/src/core/tools/read.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/read.ts）：`read` 返回带行号文本；`offset` 1-based 可选，`limit` 可选；默认按行数与字节双上限截断并给 `Use offset=...` 续读提示；首行就超过上限时返回明确的 bash/`sed` 降级提示而不是塞入巨行；流式 `selectLinesFromStream` 只保留选中行并继续计数总行数；图片经 MIME 识别和 `processImage`（缩放/转码）作为多模态内容返回；支持 `signal` 中止；工具说明中明确“read before editing”。
  - **Claude Code / Agent SDK**：官方工具参考（https://code.claude.com/docs/en/agent-sdk/custom-tools?tool=claude ，以及 Claude Code 工具文档）：`Read` 输出带行号；`offset`/`limit` 分页，空文件给系统提示，`offset` 越过末尾明确告知文件总行数；图片返回视觉内容并在尺寸/体积过大时缩放/重压缩，二进制/超限有明确限制；读取前先看元数据，避免一次性塞满上下文。
  - **Grok Build**：`crates/codegen/xai-grok-tools/src/implementations/opencode/read/mod.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/implementations/opencode/read/mod.rs）：`DEFAULT_READ_LIMIT = 2000`、`MAX_LINE_LENGTH = 2000`、`MAX_BYTES = 50 * 1024`；`offset >= 1` 校验；stat 缺失给相似路径建议，目录列条目，图片按 magic bytes 识别后走压缩链路（原始/截断字节不进上下文），PDF 也走视觉附件；文本逐行 `N: content`（1-based）；超限有明确续读提示；输出结构化 `ReadFileOutput::FileContent/FileReadError`；只读工具带 `is_read_only: true, tool_scope: Read` 能力元数据。
  - **DeepSeek Harness**：官方 `@deepseek-ai/dsh-tools` 文档（https://www.npmjs.com/package/@deepseek-ai/dsh-tools）：示例 `read_file` 工具参数 `path`（required）/`offset`/`limit`，由 `defineTool()` 在执行前校验并转成类型化 `args`；`execute(args, exec)` 读取时透传 `exec.signal`；返回值由 `output.schema` 规范化并 `render` 为文本；非法参数走普通 error-result 路径，不进入策略/执行阶段。
  - **Codex**：`codex-rs/core/src/tools/handlers/mod.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/mod.rs）当前内置处理器中文本读取不再有独立 `read_file` handler（走 shell / code-mode / 动态工具）；文件视觉入口是 `view_image`（`codex-rs/core/src/tools/handlers/view_image.rs`）：读真实字节判断图片，经过 `codex-rs/utils/image` 缩放/编码为 data URL，日志只记 `<image data URL omitted: N bytes>`；说明主流共识是“文本读取走流式/限额、图片走真实字节嗅探 + 缩放后再进上下文”。
  - **ZCode**：源码导览（https://pyshine.com/ZCode-Z-Ai-Coding-Agent-Harness-Source-Tour/，对应 `apps/zcode-cli/packages/core/src/tool/registry.ts`、`scheduler.ts`）：`read` 等只读工具 `readOnly: true`、`concurrentSafe` 默认可并行，并受输出预算约束；ACP 远程客户端契约（https://github.com/Leeeon233/acp-extension-zcode/blob/main/docs/remote-clients.md ）明确客户端按 `offset`/`limit` 做行窗口读取、窗口会被校验/收敛，不完整行之后的下一个 offset 不会直接跳过，读取失败作为提示而非硬中断。未能在限定时间内定位并精读 ZCode 内置 `read` 实现文件，这里仅采用已公开的源码导览与协议契约作佐证。
- 结论：主流 read 工具的共同不变量是“**元数据先判（空/目录/不存在/超限）→ 文本按行流式读取 + 行号 + offset/limit + 有界输出 + 续读提示**，图片走校验/缩放后的视觉附件，二进制先嗅探再提示”；各家在 offset 起始下标、单次行数/字节预算、首行超限和目录处理上不同。Moros 的现有契约（0-based offset、1000 行、16 KiB、图片扩展名触发 + 真实字节校验、目录报错）逻辑自洽且已被原测试和会话行为依赖，本次保持契约不变，只把实现质量对齐主流（流式、内存有界、精确换行/UTF-8/BOM 语义、先元数据后读取）。

**五问结论**

- 是否做复杂了？没有。仅新增一个内置工具文件，复用现有 `prepare_image_buffer`、`is_missing_path`、`utf8_boundary_end`、`READ_RESULT_MAX_BYTES`，不新增依赖、不引入正则/图像库，不顺手迁 `tools/builtin` 装配。`ReadTool` 为零大小结构体，执行时按文件类型分派（文本流式读 / 图片校验 / 二进制探测）。
- 有没有更好的实现方案？
  1. **流式逐行而不是整文件读入**：用 `tokio::fs::File` + 8 KiB 缓冲区扫描，自己实现与 Node `readline` 一致的 `\r` / `\n` / `\r\n` 分行状态机（含跨缓冲区 CRLF 的 `after_cr` 状态），文本文件全程不整读；选中行才做 UTF-8 lossy 解码与分配，未选中行只累计总行数（比 TS 每行都构造字符串更省内存/分配）；单行内容缓冲复用同一个 `Vec<u8>`。输出 `String::with_capacity(READ_RESULT_MAX_BYTES + 256)` 预分配。
  2. **非法 UTF-8 与原实现对齐**：使用 `String::from_utf8_lossy`（实测与 Node StringDecoder 在截断/非法序列上的 U+FFFD 替换结果一致）；只对选中的行解码，BOM 用字节前缀 `EF BB BF` 在首行剥离（等价 TS 解码后 `replace(/^\uFEFF/, "")`，因为首行解码前 3 字节就是 U+FEFF 的 UTF-8 编码）。
  3. **校验与 JSON Schema 逐字对齐 TS**：`parameters()` 返回与 `z.toJSONSchema(READ_SCHEMA)` 完全一致的对象（包括 `offset`/`limit` 因 `.default()` 进入 `required` 的 Zod 行为）；`parse_arguments` 手工校验并补默认值/剥离未知键，输出顺序固定 `path, offset, limit`；错误消息采用“字段: Zod issue.message”的可读格式（如 `offset: Too small: expected number to be >=0`），不引入 `schemars`/`zod`。
  4. **执行入口也做一次参数规范化**：`execute` 内部调用同一个 `parse_read_arguments`，默认值直接生效，避免直接调用方漏传 `offset`/`limit` 时行为与管线不一致；管线正常路径会已经 `parse_arguments` 过，重复解析 3 个字段成本可忽略。
  5. **保留现有产品语义**：`offset` 保持 0-based 契约（虽与 Pi/Claude/Grok 的 1-based 不同，但改动会破坏现有模型 schema/续读提示/历史行为）；图片保持扩展名触发并交给 `prepare_image_buffer` 用真实字节校验（不引入 magic-byte 全文件嗅探，避免所有文本读取为了识别图片而整读文件）；不迁 Grok 的目录列举/相似路径建议/PDF 视觉附件，Moros 现有目录错误和 glob/grep 分工保持不变。
- 能否用最小代码实现？可以。新增 `core/src/tools/builtins/mod.rs`（约 6 行）与 `core/src/tools/builtins/read.rs`（实现约 300 行：常量/schema/参数校验/流式行选择/文件分派）；`core/src/tools/mod.rs` 仅加 `pub mod builtins;` 与 `pub use builtins::ReadTool;`；新增 `core/tests/tools_read.rs` 集成测试；0 新依赖、0 Cargo 改动。
- 性能是否最好？当前约束下是：stat/大小/类型判定在任何文件内容读取前完成；空文件/目录/超限/缺失零内容读取；二进制探测最多 8192 字节（循环读满或 EOF，避免短读漏检）；文本流式 O(文件字节数) 扫描，峰值内存不随文件总大小增长（只与最长单行 + ≤16 KiB 输出 + 8 KiB 读缓冲有关，文件本身上限 32 MiB）；未选中行不解码不分配；输出 ≤16 KiB + 200 字节续读尾注，预分配避免扩容；图片才整读并走已有 Base64 校验链。
- 主流 agent harness 是否一致？核心逻辑一致：六家都先判元数据、按行号返回文本、用 offset/limit 与行/字节预算截断并给续读线索、图片作为视觉附件校验/压缩、二进制/超限显式提示。差异点均属产品参数选择而非逻辑错误：offset 基准（Pi/Claude/Grok Build 1-based，Moros 0-based）、预算（Pi/Grok 2000 行/50 KiB，Moros 1000 行/16 KiB）、首行超限策略（Pi 给 shell 降级提示，Grok 截断 2000 字符行，Moros 截断首行并给 `offset=1` 续读）、目录（Grok 列举，Moros 引导 glob/grep）、图片识别（Grok 按 magic bytes，Moros 扩展名触发 + `prepare_image_buffer` 真实字节嗅探校验）。按用户授权独立判断：这些差异不改变“先读、限额、可续读、图片校验”的正确逻辑，保持 Moros 现有契约更安全；本步按主流质量要求落地流式与严格边界语义。

**设计决策**

- `core/src/tools/builtins/mod.rs`：`pub mod read; pub use read::ReadTool;`。
- `core/src/tools/mod.rs`：新增 `pub mod builtins;` 与 `pub use builtins::ReadTool;`。
- `core/src/tools/builtins/read.rs`：
  - 常量：`MAX_FILE_BYTES = 32 * 1024 * 1024`、`LINE_PREFIX_BYTES = 12`、`BINARY_SAMPLE_BYTES = 8192`、`DEFAULT_LIMIT = 1000`、`MAX_LIMIT = 20_000`、`MAX_SAFE_INTEGER = 9_007_199_254_740_991`、TS 原样 `DESCRIPTION`。
  - `pub struct ReadTool;`（`Debug, Clone, Copy, Default`；`pub const fn new() -> Self`）实现 `Tool`：
    - `name() = "read"`、`description() = DESCRIPTION`、`resource() = ToolResource::Read`；
    - `parameters()` 返回与 Zod JSON Schema 完全一致的 `Map<String, Value>`；
    - `parse_arguments()` 校验并返回 `{path, offset, limit}`（默认 `0`/`1000`，unknown keys 丢弃；错误 `"{field}: {zod message}"`）；
    - `paths()` 返回 `[path]`；`apply_resolved_paths()` 把 `resolved_paths[0]` 写回 `path`；`is_concurrency_safe() = true`；
    - `execute()` 返回 boxed future：重新规范化参数 → `read_file(path, offset, limit)`。
  - `read_file` 分派顺序与 TS 一致：`metadata`（ENOENT→`Path does not exist: …`，其他 I/O 错误透传）→ 目录错误 → 空文件 `(empty file)` → 超过 32 MiB 错误 → 图片扩展名（`png/jpg/jpeg/webp/gif`，大小写不敏感）走 `fs::read` + `prepare_image_buffer`，输出 `Image file ({media_type}, {size} bytes): {basename}` 并附带 `ToolImageInput` → `starts_binary`（最多 8192 字节找 `0x00`）→ `Binary file ({size} bytes); inspect with the shell` → 流式文本读。
  - 流式文本：`LineSelection { offset, limit, total, lines, bytes, stopped }` + `push_line(raw: &[u8])` 复刻 TS 选择/预算/首行截断/总行数继续计数；`truncate_line(line, limit)` 用 `utf8_boundary_end(line.as_bytes(), limit - 3)` + `"..."`；`read_text_lines` 用 8 KiB 缓冲扫描，`after_cr` 处理 `\r\n` 跨块与孤立 `\r`；EOF 时仅在行缓冲非空时补最后一行（尾随换行不产生额外空行）。结果格式化：行号右对齐宽度 `total.to_string().len()` + `\t` + 行文本，按需追加 `\n\n[Showing lines {start}-{end} of {total}. Use offset={end} to continue.]`；`offset >= total` 返回 `(no content: offset {offset} is past the end of a {total}-line file)`。
  - 模块内单测（计划 5 个）：schema 与 Zod 原文一致；参数默认值/剥离未知键/字段顺序；参数错误表（缺失、空路径、类型、负数、非整数、超上限、offset 超安全整数）；`truncate_line` UTF-8 边界与短预算；参数解析消息辅助。
  - 集成测试 `core/tests/tools_read.rs`（计划 9 个）：元数据与路径钩子契约；小文件行号与分页/越过末尾；3000 行大文件预算截断续读；40000 字符单行截断与续读；CR/LF/CRLF/BOM/空行；空文件/二进制/NUL 8192 边界；图片附件（真实 PNG 字节、扩展名大小写、损坏图片、0 字节 `.png` 先走 empty file）；非法 UTF-8 替换字符；缺失/目录/超过 32 MiB 错误。
- 暂不实现：`tools/builtin.rs` 装配（待具体工具齐备）、`write`/`glob`/`grep` 等其余内置工具、harness 路径沙箱（`paths`/`apply_resolved_paths` 已就位但由后续 pipeline 调用）。

**实现产出（2026-12-19 第四十条完成）**

- 新增 `core/src/tools/builtins/mod.rs`（6 行）：`pub mod read; pub use read::ReadTool;`。
- 新增 `core/src/tools/builtins/read.rs`（实现约 360 行 + 单测约 125 行，共约 485 行）：
  - `ReadTool` 实现 `Tool`：`name = "read"`、TS 原文 `description`、`resource = Read`、`parameters()` 与 Zod 原文 JSON Schema 逐字段一致、`parse_arguments` 规范化并校验（默认 `offset=0`/`limit=1000`、剥离未知键、固定键顺序、`"{field}: {zod message}"` 报错）、`paths`/`apply_resolved_paths`/`is_concurrency_safe = true`、`execute` boxed future（内部重新解析参数后分派 `read_file`）。
  - `read_file` 按 TS 顺序分派：`metadata`（NotFound→`Path does not exist: {path}`，其他 I/O 错误透传）→ 目录错误 → `(empty file)` → 32 MiB 上限错误 → 图片扩展名（`png/jpg/jpeg/webp/gif` 大小写不敏感）走 `fs::read` + `prepare_image_buffer` 返回 `Image file ({media_type}, {size} bytes): {basename}` 与 `ToolImageInput` → `starts_binary`（最多 8192 字节找 NUL）→ `Binary file ({size} bytes); inspect it with the shell` → `read_text_lines`。
  - 流式文本：`LineSelection` 逐行处理（首行 `EF BB BF` BOM 剥离、`\r`/`\n`/`\r\n` 分词、`after_cr` 跨 8 KiB 块处理 CRLF、EOF 仅非空缓冲补末行、未选中行不解码、12 字节行号前缀预算、16 KiB 上限、首行超限 `truncate_line` 截断加 `...` 并置 `stopped`、继续累计总行数）；输出行号按 `total` 位数右对齐 + `\t` + 行文本，超出总行数提示与续读尾注与 TS 完全一致；`String::with_capacity(16384 + 256)` 预分配。
  - 模块内单测 5 个：Zod JSON Schema 逐字一致；参数默认值/剥离未知键/键顺序；12 组参数错误文案；`truncate_line` UTF-8 边界与 16384 预算；`LineSelection` 行数/预算/首行截断。
- 新增 `core/tests/tools_read.rs`（约 400 行，9 个集成测试）：
  1. `metadata_matches_ts_tool_contract`：name/description/resource/schema 全字段、`paths`/`apply_resolved_paths`/并发安全/默认解析/缺 path 报错。
  2. `reads_small_file_with_line_numbers_and_paging`：小文件行号、offset/limit、续读尾注、越界 no content。
  3. `limit_stops_large_file_with_continuation_hint`：3000 行大文件 16 KiB 预算提前停止、行号宽度 4 右对齐、footer 与输出字节上限。
  4. `single_long_line_is_truncated_and_continuation_starts_next_line`：40000 字符单行截断为 16381 字节 + `...`、续读 `offset=1` 取第二行。
  5. `handles_lf_crlf_cr_bom_and_blank_lines`：混合 `CRLF`/孤立 `CR` + 首行 BOM、`a\r\r\nb`、`\n`、`a\n\n`、纯 BOM 文件。
  6. `distinguishes_empty_binary_and_text_with_nul_after_sample`：空文件、前 4 字节 NUL 二进制、第 8191 字节 NUL（采样内）二进制、第 8192 字节 NUL（采样外）按文本读出。
  7. `returns_image_attachment_and_rejects_corrupt_image`：最小 PNG 头 `.PNG` 大写扩展名 → 图片文本 + `ToolImageInput(image/png, 1x1, Base64)`；损坏 `.jpg` → 真实嗅探错误文案；0 字节 `.png` → `(empty file)`。
  8. `decodes_invalid_utf8_with_replacement_characters_per_line`：`a\xffb`、`\xc3`、`\xe2\x82` 分行按 U+FFFD 替换。
  9. `reports_missing_directory_oversized_and_invalid_arguments`：缺失/目录/33554433 字节稀疏文件错误文案、直接 `execute` 传空 path 的校验错误。
- 修改 `core/src/tools/mod.rs`（+2 行）：声明 `pub mod builtins;` 并 `pub use builtins::ReadTool;`。
- 校验：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --quiet` 全绿；单元测试 42→47（+5），集成测试新增 9 个，总测试数 420→434。无 Cargo 依赖变化。
- 明确延后：`tools/builtin` 装配（等 glob/grep/edit/write 等具体工具就绪后按 TS 顺序装配）；`write`/`glob`/`grep` 等后续内置工具；`read` 的路径沙箱由后续 pipeline 调用 `paths`/`apply_resolved_paths` 实现；read 工具不处理取消信号（与 TS 当前实现一致，单文件 ≤32 MiB 流式扫描）。

**踩坑 / 已知差异**

- 3000 行测试首次断言漏算行号宽度：总行数 3000 时 `String(total).length = 4`，首行输出是 `"   1\t..."` 而不是 `"1\t..."`；已按 TS `padStart(numberWidth)` 行为修正断言。
- Node readline 在跨 chunk 的 `\r` + `\n` 需要合并成一个分隔符，`\r\r\n` 则是空行 + 分隔；Rust 用 `after_cr` 状态在下一字节到达时吞掉 `\n`，仅在必要时发出空行，和 Node v22 实测向量一致（`a\r\r\nb` → `a`、空行、`b`）。
- 非法 UTF-8 按“行内 `from_utf8_lossy`”处理：不完整序列在换行前被替换为一个 U+FFFD，和 Node 对 `\xc3`、`\xe2\x82` 的实测一致；因为换行/回车是 ASCII，按字节切行后再逐行 lossy 不会把多字节字符拆跨行。
- 参数校验不逐字复刻 Zod 的完整 pretty JSON 错误串，而是 `"{field}: {issue.message}"`，便于模型理解；JSON Schema 仍与 `z.toJSONSchema` 完全一致（含 `required: ["path","offset","limit"]` 这个 Zod 对带默认值字段的行为）。`1e16` 等超出安全整数的浮点输入按 Zod 语义报 `Too big: expected int to be <=9007199254740991`。
- 图片检测保持“扩展名触发 → `prepare_image_buffer` 真实字节嗅探/体积边长校验”：与 Grok 的无条件 magic bytes 识别相比，扩展名错误的文本不会被误当图片，也不会为每个普通文本文件额外读整文件嗅探；代价是无扩展名图片不会自动作为视觉附件（与原 Moros 行为一致）。
- `offset` 保持 0-based 契约以兼容现有 schema/续读提示；Pi/Claude/Grok 的 1-based 属于各家接口选择，未强行对齐以免破坏已有模型调用习惯。

**下一步**：进入下一个内置工具（优先 `glob` 或 `grep`：只读、可供后续 `builtin` 装配与 `read` 引导文案闭环；按同样流程先 GitHub 调研六家、写五问结论到本日志再实现与全绿校验）。

---

## 2026-12-19 · 阶段 3：`tools/builtins/glob`（glob 工具）（原 `packages/core/src/tools/builtins/glob.ts` → `core/src/tools/builtins/glob.rs`）

**调研来源**

- 原 TS 实现与行为基线（`packages/core/src/tools/builtins/glob.ts`，已通读，无专门单测文件）：
  - 工具名 `glob`，描述为 `"List files matching a glob pattern under a workspace path. Use it for discovery by file name or path; use grep for content search. Searches recursively, skips .git, .moros, node_modules, and dist, and does not follow symlinks."`；`resource: read`；`paths(args) = [args.path]`；`applyResolvedPaths` 写回 `path`；`isConcurrencySafe: () => true`。
  - Schema（Zod）：
    - `pattern: z.string().min(1).describe("Glob pattern, for example \`src/**/*.ts\`.")`
    - `path: z.string().default(".").describe("Directory or file to search from; defaults to the workspace root.")`
    - 实测 `z.toJSONSchema` 原文：`{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"pattern":{"type":"string","minLength":1,"description":"Glob pattern, for example `src/**/*.ts`."},"path":{"default":".","description":"Directory or file to search from; defaults to the workspace root.","type":"string"}},"required":["pattern","path"],"additionalProperties":false}`；Zod 解析会剥离未知键、按 `pattern, path` 顺序补默认 `path="."`；错误消息：缺 `pattern` → `Invalid input: expected string, received undefined`，空串 → `Too small: expected string to have >=1 characters`，`path` 非字符串 → `Invalid input: expected string, received number`。
  - 执行逻辑：
    1. `stat(root)`：`isMissingPath`（ENOENT）→ `Path does not exist: ${root}`；其他错误原样抛出。
    2. 目标是普通文件：`micromatch.isMatch(basename(root), pattern, { dot: true })`，匹配返回 `basename(root)`，否则 `No files match.`（不再 readdir，避免 ENOTDIR）。
    3. 目标是目录：`pending` 栈 DFS（`pending.pop()` 逆序、目录项入栈、文件当场匹配），忽略目录名集合固定 `[".git", ".moros", "node_modules", "dist"]`（任意层级都跳过），跳过符号链接；`readdir(directory, {withFileTypes:true})` 失败（权限/遍历中被删）只累计 `skippedDirectories` 并继续，不让整次查找失败；文件相对路径 `relative(root, path)` 转 `/` 分隔后与 pattern 匹配（`micromatch.isMatch(relativePath, pattern, { dot: true })`）。
    4. 结果上限 `MAX_MATCHES = 10_000`：循环条件 `matches.length < MAX_MATCHES`；到上限后 `matches.sort()` 字典序排序；输出 `matches.join("\n")`，若 `matches.length >= MAX_MATCHES` 追加 `[truncated at 10000 matches]`，有跳过目录追加 `[N directory skipped]` / `[N directories skipped]`；无匹配输出 `No files match.`，有跳过目录输出 `No files match. [N directory/directories skipped]`。
  - micromatch `{dot:true}` 实测向量（Node 22 + 仓库依赖）：`src/**/*.ts` 匹配 `src/a.ts` / `src/x/a.ts` / `src/x/y/a.ts` / `src/.hidden/a.ts`；`*.ts` 匹配根 `a.ts` 但不匹配 `sub/a.ts`；`src/**` 匹配 `src/a.ts`、`src/**/*` 匹配 `src/a.ts`；`**/*.ts` 匹配根 `a.ts`；`*.{ts,tsx}` 匹配 `.ts`/`.tsx`；`*` 匹配 `.eslintrc`；`**/*.yml` 匹配 `.github/a.yml`；`./src/**/*.ts` 匹配 `src/a.ts`；`a/**/b.ts` 匹配 `a/b.ts`；`?` 匹配单字符；`[0-9]` 匹配数字；`[^0-9]` 取反匹配非数字；`[!0-9]` 在 micromatch 中不取反（`!` 只是普通成员字符，`aXs` 不匹配，`a1s` 匹配）；大小写敏感。
- 主流 agent harness 调研（六家）：
  - **Grok Build**：`crates/codegen/xai-grok-tools/src/implementations/opencode/glob/mod.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/implementations/opencode/glob/mod.rs）：工具名 `glob`，通过外部 `rg --files --hidden --glob <pattern> --glob=!.git/*` 实现；只返回文件、不返回目录；stdout 上限 5 MB、结果上限 100、按 mtime 倒序；`total_count` 统计全部命中用于截断提示；支持隐藏文件、显式 pattern 外尊重 `.gitignore`；只读 `tool_scope: Read` 能力声明；`rg` 缺失/启动失败以文本返回错误，不 panic。
  - **pi agent**：`packages/coding-agent/src/core/tools/find.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/find.ts）：最新版工具名为 `find`，参数 `pattern`、可选 `path`（默认 cwd）、可选 `limit`（默认 1000）；相对搜索根输出路径；默认走 `fd`（无则尝试下载），也支持注入自定义 glob 操作；尊重 `.gitignore`、`--hidden` 包含隐藏文件；超过 limit 或 `DEFAULT_MAX_BYTES`（50KB）追加 `[... limit reached]` 提示；支持 AbortSignal 取消；另有设计文档显示早期 `glob` 工具 schema 类似（`pattern` / `cwd` / `includeHidden`）。
  - **Claude Code / Agent SDK**：官方工具参考（https://code.claude.com/docs/en/tools-reference 与 https://docs.anthropic.com/en/docs/claude-code/sdk/sdk-typescript ）：Glob 支持标准 glob 语法（`**/*.js`、`src/**/*.ts`、`*.{json,yaml}` 花括号），结果按 mtime 排序并设上限，触发上限返回截断标记 `truncated`，结果数据结构 `{ durationMs, numFiles, filenames, truncated }`；默认不尊重 `.gitignore`（与 Grep 不同）；在 macOS/Linux/WSL 上默认用 Bash 里的嵌入式 `bfs`/`find`，Windows 走内置 Glob 工具。
  - **DeepSeek Harness**：`@deepseek-ai/dsh-tool-fs-search` 文档（https://www.npmjs.com/package/@deepseek-ai/dsh-tool-fs-search ）与官方 `docs/tool-catalog.md`（https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/docs/tool-catalog.md ）：`glob` 参数 `pattern` + 可选 `path`（默认 session workspace）；底层 `rg --files --glob <pattern> --sort=modified --no-ignore --hidden` 加 VCS 元数据目录排除（`.git`/`.svn`/`.hg`/`.bzr`/`.jj`/`.sl`）；无 `/` 的 pattern 按 basename 任意深度匹配（`*` 匹配全树）；只返回文件路径；最多 100 条按 mtime 顺序，超出上限按部署策略采样或头部返回并提示/落盘完整排序列表；`isConcurrencySafe`/只读工具元数据，参数由 `defineTool` 执行前校验。
  - **Codex**：`codex-rs/core/src/tools/handlers/mod.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/mod.rs）：当前内置处理器列表中没有独立 `glob`/`find` 文件查找工具；文件发现走 `shell`/`unified_exec`（`rg`/`find` 等命令）或 `tool_search` 动态工具，内置只读视觉入口为 `view_image`。说明主流 harness 对“文件发现”并非都必须内置专用工具，但一旦内置普遍遵守只读、限额、跳过 VCS 目录、返回相对路径。
  - **ZCode**：GitHub 仓库结构/README（https://raw.githubusercontent.com/zai-org/ZCode/main/README.en.md ）确认 `apps/zcode-cli` 含 Agent CLI、runtime 与 tools；公开源码导览（https://pyshine.com/ZCode-Z-Ai-Coding-Agent-Harness-Source-Tour/ ）显示工具注册表带 `readOnly`、`concurrentSafe` 等元数据、只读搜索类工具可并行调度；ZCode 动态工作流公开说明（https://bingqiangzhou.github.io/posts/zcode-dynamic-workflow/ ）中 `files.glob` 同样是 harness 侧只读、记入 journal 的观察操作，上限 2000 个文件且**超限拒绝而非静默截断**。未能在限定时间内直接打开 ZCode 内置 `glob` 实现文件，这里采用公开源码结构与文档作佐证。
- 结论：六家共同点是“按 glob 递归找**文件**（不含目录）、跳过 VCS/构建目录、默认包含隐藏文件或不依赖 .gitignore、只读可并行、输出有数量上限并能告知截断”。差异是：①实现载体：Grok/DeepSeek 用 `rg`，Pi 用 `fd`，Moros 是纯 Rust 进程内遍历，无外部命令依赖；②排序：Grok/Claude/DeepSeek 按 mtime 倒序，Pi 按 fd 输出、Moros 按路径字典序；③上限：Claude/Grok/DeepSeek 100，Pi 1000，Moros 10_000，ZCode 2000 且超限拒绝；④pattern 锚定：DeepSeek/Pi 无斜杠 pattern 可匹配任意深度 basename，Moros 现有 micromatch 语义按搜索根相对路径锚定；⑤Moros 明确跳过 `.git`/`.moros`/`node_modules`/`dist` 且不跟随符号链接、目录读失败只计数跳过，这些是现有产品契约。

**五问结论**

- 是否做复杂了？没有。不引入外部命令（`rg`/`fd`）或新 crate，实现一个仅供工具契约使用的轻量 glob 编译器/匹配器（支持 `*`、`?`、`**`、`[abc]`/`[a-z]`/`[^...]`、`{a,b}` 与 `\` 转义，`dot: true` 语义），目录遍历用同步 `std::fs` 放进一次 `tokio::task::spawn_blocking`；复用 `is_missing_path`、`json_type_name`（从 read 私有实现提升到 `tools::tool_utils` 共用）。
- 有没有更好的实现方案？
  1. **不引入 `globset`/`micromatch`/正则**：`globset` 会带来 regex-automata 等一串依赖和一次性正则编译开销；手工编译器把 pattern 一次编译成 `Vec<SegmentPattern>`，路径按 `/` 分段后用 `**` 动态规划（`O(段数 × 路径深度)`）+ 段内经典星号回溯，无正则、无 ReDoS、无依赖。已用 Node 22 + micromatch `{dot:true}` 生成 25 组向量对照（见上），确保常见语义一致（包括 `[^...]` 取反而 `[!...]` 不取反的 micromatch 细节、`./` 前缀归一化、`src/**` 匹配 `src/a.ts`、`**/*.ts` 匹配根文件）。
  2. **目录遍历放 `spawn_blocking` 而不是逐项 `tokio::fs::read_dir().next_entry().await`**：Tokio 的 `next_entry` 会为每个目录项走一次阻塞池调度，文件多时开销明显；把整次同步遍历放进一次 `spawn_blocking`，遍历当前线程顺序读完目录并只把结果带回异步运行时，CPU/IO 在阻塞线程池完成、不阻塞 async worker，性能更接近 `fd`/`rg` 的纯同步遍历且代码更短。
  3. **相对路径随遍历栈传递**：待处理目录栈保存 `(绝对/原始 PathBuf, 相对路径 String)`，子文件/子目录直接拼接 `/` 分隔的相对路径，不再对每个命中调用 `strip_prefix/relative`，也避免 Windows 分隔符差异。
  4. **保留 Moros 契约并明确取舍**：保持字典序排序（可复现、测试稳定、无需对每个命中 stat）而不是 mtime 倒序；保持 `MAX_MATCHES = 10_000` 与 `[truncated at 10000 matches]`；保持 `*.ts` 只匹配搜索根下一层（与 micromatch 一致，不改为 DeepSeek/Pi 的 basename 任意深度）；保持忽略目录四件套与“不跟随符号链接”；保持单文件目标直接匹配 basename；目录读失败计 `skippedDirectories`。这些差异属于工具接口/产品参数选择，不改变“只读、递归、限额、清晰提示”的 harness 正确逻辑。
  5. **命中上限在目录项循环内即时 `break`**：TS 原实现只在外层 while 检查 `matches.length < MAX_MATCHES`，同一目录内可继续 push 突破 10000；Rust 在达到上限时立刻停，保证结果严格 ≤10000 且省内存，输出截断提示仍与 TS 一致。
- 能否用最小代码实现？可以。仅新增 `core/src/tools/builtins/glob.rs`（预计实现 ~380 行 + 单测 ~150 行）；`builtins/mod.rs` 增加一行 `pub mod glob; pub use glob::GlobTool;`；`tools/mod.rs` 增加 `pub use builtins::GlobTool;`；`tool_utils.rs` 新增 8 行共用 `json_type_name` 并让 read 复用它；0 新依赖、0 Cargo 改动。
- 性能是否最好？当前约束下是：一次同步遍历在一次 `spawn_blocking` 内完成，没有每目录项 async 调度；`stat(root)` 只做一次，单文件目标不 `read_dir`；忽略目录和符号链接在 `file_type`/名称阶段直接跳过，不进入子目录；不读取任何文件内容；pattern 只在开始时编译一次，brace 展开和 token 编译一次，匹配时无正则/无堆字符串（仅路径段 `Vec<char>` 小分配）；命中集合严格 ≤10_000 且在达标瞬间停止遍历；只对实际目录项做一次 lossy 名称转换和相对路径拼接；只对命中结果做一次排序和一次 join。
- 主流 agent harness 是否一致？核心逻辑一致：递归匹配文件、排除 VCS/依赖目录、隐藏文件可匹配（dot 语义）、跳过符号链接、只读且 `isConcurrencySafe=true`、结果限额与截断提示、路径格式化清晰；对目录/文件两类搜索根都支持。差异见上（mtime 排序、100/1000/2000/10000 上限、无斜杠 basename 语义、外部 `rg`/`fd` 载体、ZCode 超限拒绝）。独立判断：Moros 当前契约（确定性排序、10k 上限、锚定相对路径、纯 Rust 无外部依赖）对本项目更合适，保留；仅吸收主流好的实现质量点（一次编译 pattern、纯同步高效遍历、严格上限、清晰跳过/截断说明）。

**设计决策**

- `core/src/tools/tool_utils.rs`：新增 `pub(crate) fn json_type_name(value: &Value) -> &'static str`；`read.rs` 改为引用共用函数，不再各自私有复制。
- `core/src/tools/builtins/glob.rs`：
  - 常量：`IGNORED_DIRECTORIES = [".git", ".moros", "node_modules", "dist"]`、`MAX_MATCHES = 10_000`、TS 原文 `DESCRIPTION`。
  - `pub struct GlobTool;`（`Debug, Clone, Copy, Default`，`new()`）实现 `Tool`：
    - `name = "glob"`、`resource = Read`、`description = DESCRIPTION`；
    - `parameters()` 与 Zod JSON Schema 逐字一致；
    - `parse_arguments()` 输出 `{pattern, path}`（`path` 默认 `"."`，剥离未知键，报错 `"{field}: {zod message}"`）；
    - `paths` / `apply_resolved_paths` 与 read 同型；`is_concurrency_safe = true`；
    - `execute()` boxed future → 解析参数 → `find_files(PathBuf, pattern)` 通过 `spawn_blocking(find_files_blocking)`。
  - `GlobPattern`：`new(pattern)` 归一化前导 `./` → `expand_braces` 展开 `{a,b}` → 按 `/` 切段编译 `SegmentPattern::{Recursive, Tokens(Vec<Token>)}`；token 包含 `Star`、`AnyChar`、`Literal(char)`、`Class { negated, members }`；`Class` 仅 `^` 前缀取反（与 micromatch 对齐），`!` 当普通成员；支持 `a-z` 范围和 `\` 转义。
  - `GlobPattern::is_match(relative_path)`：按 `/` 分段，`match_segments` 用反向 DP 处理 `**` 零或多段，单段用 `segment_matches` 星号回溯匹配。
  - `find_files_blocking(root, pattern)`：`std::fs::metadata`（ENOENT→`Path does not exist: {root}`，其他 io 错误透传）；`is_file()` 时按 basename 匹配；目录栈 `(PathBuf, relative_dir)`，`std::fs::read_dir` 失败计 `skippedDirectories` 跳过，`entry.file_type()` 跳符号链接，名称在忽略目录集合跳过，目录入栈、文件相对路径匹配入 `matches`，命中达到 `MAX_MATCHES` 立即退出；最终 `matches.sort()`；无命中输出 `No files match.`（附加 `[N directory/directories skipped]`）；有命中输出 join 后按需追加 `[truncated at 10000 matches]` 和跳过目录说明；单文件命中输出 basename，否则 `No files match.`。
  - 模块内单测（计划 5 个）：schema 与 Zod 原文逐字一致；参数默认/剥离未知键/顺序/错误文案；匹配器向量集（覆盖 micromatch 实测向量：`**` 零多段、锚定根、`*.{ts,tsx}`、dotfile、`[0-9]`、`[^0-9]`、`[!0-9]`、`./` 前缀、`?`）；brace 展开与转义/非法字符类回退字面量；`GlobPattern::new` 编译路径。
  - 集成测试 `core/tests/tools_glob.rs`（计划 7 个）：元数据/路径钩子契约；递归匹配 `src/**/*.ts` 排序输出与 `*.ts` 仅根层；忽略目录（`.git`/`.moros`/`node_modules`/`dist`）和隐藏文件包含；符号链接跳过（Windows 用 `std::os::windows::fs::symlink_dir` 或仅 Unix 权限场景用 cfg 跳过）；单文件目标匹配与不匹配；空目录/无命中、不存在路径错误、目录读失败跳过说明（权限测试 cfg unix）；10k 上限截断说明（构造超 10000 个文件会较慢，视成本用单元测试 `Line`? 不，无法注入；可用直接单元测试/真实文件 10001 个小文件，Windows 创建耗时约数百 ms，可接受，注意清理）。
- 暂不实现：`grep`（需要正则引擎，单独一条评估是否引入 `regex` crate 或手写有限匹配）、`tools/builtin` 装配、目录 mtime 排序、修改 pattern 锚定语义。

**实现产出（2026-12-19 第四十一条完成）**

- 新增 `core/src/tools/builtins/glob.rs`（703 行：实现约 505 行 + 模块单测 5 个约 198 行）：
  - `GlobTool` 实现 `Tool`：`name = "glob"`、TS 原文 `description`、`resource = Read`、`parameters()` 与 Zod 原文 JSON Schema 逐字段一致、`parse_arguments`（默认 `path = "."`、剥离未知键、固定 `pattern, path` 顺序、`"{field}: {zod message}"` 报错）、`paths`/`apply_resolved_paths`/`is_concurrency_safe = true`、`execute` boxed future。
  - `find_files`：把 `PathBuf`/pattern 交给一次 `tokio::task::spawn_blocking(find_files_blocking)`；`find_files_blocking` 先 `std::fs::metadata`（ENOENT→`Path does not exist: {path}`、其他 io 错误透传）→ 单文件按 basename 匹配输出 basename 或 `No files match.` → 目录用 `(PathBuf, relative_dir)` 栈 DFS：`std::fs::read_dir` 失败计 `skippedDirectories`，忽略 `.git`/`.moros`/`node_modules`/`dist`（任意层级，文件/目录同名都跳过），`entry.file_type()` 跳过符号链接，目录入栈、文件按 `/` 相对路径匹配，命中达 `MAX_MATCHES = 10_000` 立即退出；最后字典序排序并输出 `[truncated at 10000 matches]` / `[N directory/directories skipped]` 尾注。
  - `GlobPattern` 纯 Rust 匹配器：归一化前导 `./`；`expand_braces` 递归展开 `{a,b}`（支持多组与嵌套）；按 `/` 切段，`**` 编为 `SegmentPattern::Recursive`（反向 DP 支持零或多段），其余段编为 token（`Star`/`AnyChar`/`Literal`/`Class`），`*` 连续合并，`\` 转义，`[...]` 支持字符/范围与 `^` 取反（与 micromatch 对齐：`!` 仅当作普通类成员）；单段匹配用经典星号回溯；未闭合 `[` 回退为字面量。
  - 模块内单测 5 个：Zod JSON Schema 逐字一致；参数默认值/剥离未知键/键顺序/5 组错误文案；28 组 micromatch 向量（含 `src/**/*.ts`、`src/**` 匹配 `src`、`*.ts` 锚定根、dotfile、`*.{ts,tsx}`、`./` 前缀、`a/**/b.ts`、`?`、`[0-9]`、`[^0-9]`、`[!0-9]`、大小写敏感）；brace 嵌套/多组/单元素不展开；字符类转义/非法类回退/`render_result` 截断与跳过目录提示（含单复数）。
- 修改 `core/src/tools/tool_utils.rs`：新增共用 `pub(crate) fn json_type_name`；`core/src/tools/builtins/read.rs` 删除私有副本改为引用共用函数。
- 修改 `core/src/tools/builtins/mod.rs`：新增 `pub mod glob; pub use glob::GlobTool;`。
- 修改 `core/src/tools/mod.rs`：导出 `pub use builtins::{GlobTool, ReadTool};`。
- 新增 `core/tests/tools_glob.rs`（252 行，Windows 下 5 个集成测试 + 1 个 `cfg(unix)` 权限跳过测试）：
  1. `metadata_matches_ts_tool_contract`：name/description/resource/schema 全字段、`paths`/`apply_resolved_paths`/并发安全/默认解析/缺 pattern、空 pattern、错误 path 类型文案。
  2. `finds_recursive_matches_sorted_and_root_anchored`：`src/**/*.ts` 递归含隐藏目录并排序、`*.ts` 仅根层、`**/*.ts`、`**/*.{ts,tsx}`、Unicode 文件名 `src/??.ts` 匹配 `src/汉字.ts`、无匹配 `No files match.`。
  3. `skips_ignored_directories_and_symlinks`：`.git`/`.moros`/`node_modules`/`dist` 下文件全部跳过、`src/.env` 被 `src/*` 纳入；Unix 下额外验证文件/目录符号链接不跟随。
  4. `single_file_target_matches_basename`：单文件 `*.ts` 命中 basename、`*.md` 无匹配、隐藏文件 `.env` 被 `*` 命中。
  5. `reports_missing_path_empty_directory_and_invalid_arguments`：不存在路径错误、空目录 `No files match.`、直接 `execute` 空 pattern 的校验错误。
  6. `reports_skipped_directories_when_read_dir_fails`（`cfg(unix)`）：权限 0o000 子目录计 1 个跳过并输出 `No files match. [1 directory skipped]`；root 环境下自动跳过避免误报。
- 校验：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --quiet` 全绿；单元测试 47→52（+5），集成测试新增 5 个（Windows；Unix 额外 +1 个 cfg 用例），总测试数 434→444（Unix 下为 445；此前误记为 439，漏算了新增的 5 个单测）。无 Cargo 依赖变化。

**踩坑 / 已知差异**

- `cargo clippy -D warnings` 首次拦截 `find_brace_alternatives` 的嵌套 `if`（`collapsible_if`），按建议合并为 `if chars[index] == '{' && let Some(..) = ...` 后通过。
- 原 TS `glob.ts` 无专门单测，因此用 Node 22 + 仓库内 `micromatch` 实测 25+ 组 `{ dot: true }` 向量固化到 Rust 单测，避免凭印象写 glob 语义；其中确认 micromatch 的 `[^...]` 才取反、`[!...]` 的 `!` 是普通类成员，因此 Rust `parse_class` 只把 `^` 当取反（与常见 shell glob 文档不同，但与 Moros 原实现一致）。
- 自研匹配器覆盖 `*`、`?`、`**`、`[...]`（字符/范围/`^` 取反）、`{a,b}`（多组/嵌套）、`\` 转义和 `./` 前缀；不实现 micromatch 的 extglob（`+(a|b)`、`!(...)` 等）、POSIX 字符类（`[[:alpha:]]`）和 negation patterns（`!foo`）；典型项目/模型常用模式全部覆盖，避免引入 `globset` + `regex-automata` 等依赖与编译/启动开销。若后续发现模型依赖 extglob 再按需求补。
- 命中上限在目录项循环内即时 `break`，因此严格 ≤10_000；TS 只在目录循环外检查上限，单目录内命中很多时可能略超 10_000，但最终输出都会追加 `[truncated at 10000 matches]`，对模型语义无差异且 Rust 更省内存。
- 目录遍历用一次 `spawn_blocking` 包裹同步 `std::fs`，没有使用 `tokio::fs::ReadDir::next_entry`（其每项一次阻塞池调度，大目录树会明显变慢）；`JoinError`（阻塞任务 panic）转为普通 `ToolError` 文本，不让 future 直接 panic 崩溃。
- 非 UTF-8 文件名用 `to_string_lossy()` 生成相对路径输出（与文本输出契约一致）；真实遍历仍用 `entry.path()`，不会因 lossy 路径访问错误。
- 单文件目标保持 TS 的 `basename(root)` 匹配语义；目录目标保持相对搜索根锚定（`*.ts` 只匹配搜索根第一层），未采用 DeepSeek/Pi 的“无斜杠 pattern 匹配任意深度 basename”，以免改变已被现有文档和模型提示依赖的行为。
- 排序保持路径字典序（确定性、无需 stat）；未采用 Grok/Claude/DeepSeek 的 mtime 倒序与 100 条上限、Pi 的 1000 条/50KB、ZCode 的超限拒绝；这是工具产品参数取舍，保持 Moros 契约与 10k 上限。

**下一步**：进入 `grep`（内容搜索工具，只读并发安全；需先调研六家的正则/字面量/glob 过滤/跳过二进制与大文件/行截断/上限策略，并评估 Rust 侧正则方案——优先调研本机/网络可引入的 `regex` crate 与避开 JavaScript 正则差异的方式，再写五问与设计到本日志后实现）。

---

## 2026-12-19 · 阶段 3：`tools/builtins/grep`（grep 工具）（原 `packages/core/src/tools/builtins/grep.ts` → `core/src/tools/builtins/grep.rs`）

**调研来源**

- 原 TS 实现（`packages/core/src/tools/builtins/grep.ts`，已通读；无专门单测文件）：
  - 名称 `grep`，描述 `"Search file contents for a literal string or regular expression. Use it for content search; use glob to find files by name. Returns path:line:text matches. Set literal=true to treat the pattern as plain text."`；`resource: read`；`paths(args) = [args.path]`；`applyResolvedPaths` 写回 `path`；`isConcurrencySafe: () => true`。
  - Schema（Zod）：
    - `pattern: z.string().max(512).describe("Literal text or regular expression to search for.")`
    - `path: z.string().default(".").describe("File or directory to search; defaults to the workspace root.")`
    - `glob: z.string().optional().describe("Optional glob filter for file names, for example \`*.ts\`.")`
    - `ignoreCase: z.boolean().default(false).describe("Perform a case-insensitive search.")`
    - `literal: z.boolean().default(false).describe("Treat the pattern as literal text instead of a regular expression.")`
    - `limit: z.number().int().positive().max(1000).default(100).describe("Maximum number of matching lines to return.")`
    - 实测 `z.toJSONSchema` 原文：`{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"pattern":{"type":"string","maxLength":512,"description":"Literal text or regular expression to search for."},"path":{"default":".","description":"File or directory to search; defaults to the workspace root.","type":"string"},"glob":{"description":"Optional glob filter for file names, for example `*.ts`.","type":"string"},"ignoreCase":{"default":false,"description":"Perform a case-insensitive search.","type":"boolean"},"literal":{"default":false,"description":"Treat the pattern as literal text instead of a regular expression.","type":"boolean"},"limit":{"default":100,"description":"Maximum number of matching lines to return.","type":"integer","exclusiveMinimum":0,"maximum":1000}},"required":["pattern","path","ignoreCase","literal","limit"],"additionalProperties":false}`。
    - Zod 解析：输出顺序 `pattern, path, [glob], ignoreCase, literal, limit`；`glob` 未传时不出现；空字符串 `pattern` 允许（`z.string().max` 无 min）；未知键剥离；错误示例：缺 `pattern` → `Invalid input: expected string, received undefined`；超 512 → `Too big: expected string to have <=512 characters`；`ignoreCase: "yes"` → `Invalid input: expected boolean, received string`；`limit: 0` → `Too small: expected number to be >0`；`limit: 1001` → `Too big: expected number to be <=1000`；`limit: 1.5` → `Invalid input: expected int, received number`。
  - 执行逻辑：
    1. 非 `literal` 时先用 `isUnsafeRegex` 拒绝嵌套量词：正则 `/\([^)]*[+*][^)]*\)[+*{]/` 或 `/(?:\.\*|\.\+){2,}/` 命中即抛 `"Regular expression has nested quantifiers and was rejected; simplify it or set literal=true"`。
    2. 构造 `new RegExp(pattern, ignoreCase ? "i" : "")`（`literal` 时为 `undefined`）；字面量模式预计算 `expected = ignoreCase ? pattern.toLocaleLowerCase("en-US") : pattern`。
    3. `stat(root)`：ENOENT → `Path does not exist: ${root}`；其他错误透传。`singleFile = targetStat.isFile() ? root : undefined`。
    4. 目录遍历：`pending` 栈 DFS + `readdir(directory, {withFileTypes:true})` 失败计 `skippedDirectories` 并继续；跳过 `.git`/`.moros`/`node_modules`/`dist`（任意层级，文件/目录同名都跳过）与符号链接；目录入栈（**目录不应用 glob 过滤**）；文件才应用 `glob` 过滤：`micromatch.isMatch(entry.name, glob, { dot: true })`（按文件 basename 匹配，不按相对路径；空字符串 `glob` 在 JS 中 falsy 等价于不启用过滤）；`stat(path)` 失败计 `skippedUnreadable`，`size > 32 MiB` 计 `skippedLarge`；`readFile(path)` 失败计 `skippedUnreadable`，实际字节数再检查一次 `> 32 MiB` 计 `skippedLarge`；前 8192 字节包含 NUL 计 `skippedBinary` 跳过。
    5. 单文件目标：合成一个 entry `{ name: basename(root), isFile: true }`，仍走同样的忽略目录名、glob 过滤、stat/read/二进制判断；标签固定为 `entry.name`（basename）；目录目标的标签为相对 `root` 的路径并把分隔符转 `/`。
    6. 文本：`data.toString("utf8").replace(/^\uFEFF/, "").split(/\r?\n/)`（仅 `\r?\n` 分行，孤立 `\r` 保留为内容；非法 UTF-8 替换为 U+FFFD；空文件产生一行空串）；逐行 `index` 从 1 起：
       - 行长超过 4000 时先截断：`fullLine.slice(0, 4000) + "…"`；
       - 匹配在截断后的行文本上进行：正则 `expression.test(line)` / 字面量按 `ignoreCase` 决定是否把行 `.toLocaleLowerCase("en-US")` 后 `.includes(expected)`；
       - 命中 push `${label}:${index}:${line}`；紧接着若 `matches.length >= limit` 置 `truncated = true` 并 break 出所有循环（因此恰好命中 limit 条也会带截断提示）。
    7. 输出：无命中时 `No matches.`；有任何跳过计数则拼接 ` [binary file(s)/oversized file(s)/unreadable file(s)/director(y|ies) skipped 逗号组合]`（每类格式固定，如 `[1 binary file(s), 2 directories skipped]`）。有命中时 `matches.join("\n")`，按需追加 `[truncated at ${limit} matching lines]` 与同格式跳过说明（各占一行）。
  - 关键点：TS 用 `new RegExp`（JavaScript 引擎，支持 lookaround/backref，但存在 ReDoS 风险所以加了 `isUnsafeRegex` 启发式拒绝）；主流 harness 的 grep（Pi/Grok/Claude/DeepSeek 等）底层全部用 ripgrep，即 **Rust regex 语法与线性时间引擎**；Moros 原有工具集合固定跳过四个目录、不解析 `.gitignore`。
- 主流 agent harness 调研（六家）：
  - **Grok Build**：`crates/codegen/xai-grok-tools/src/implementations/grok_build/grep/mod.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/implementations/grok_build/grep/mod.rs，已抓取前 4k 行 + 入口定义）：通过 `rg` 搜索，输入 `pattern`、可选 `path`、`glob`、`-B`/`-A`/`-C` 上下文、`-i` 大小写、`type`（rg 文件类型）、`head_limit`、`multiline`、内部 `output_mode`（默认 `content`，另有 `files_with_matches` / `count`）；默认 content 上限 200 行、硬上限 2000；文件/计数模式默认 500、硬上限 10000；每行默认最多 1000 字符；默认 20 秒超时（WSL 60 秒）；输出按文件分组、有界字节截断（默认 40KB）并提示“至少”数量；支持流式 `grep_match_chunk`；能力声明 `is_read_only: true`、`ToolScope::Read`；文档强调通常尊重 `.gitignore`、仅明确类型/glob 时过滤、完整正则语法、特殊字符需转义。
  - **pi agent**：`packages/coding-agent/src/core/tools/grep.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/grep.ts，已通读）：参数 `pattern`（regex 或 literal）、可选 `path`（文件或目录，默认 cwd）、`glob`、`ignoreCase`、`literal`、`context`、`limit`（默认 100）；通过 `rg --no-config --json --line-number --color=never --hidden` 执行，按需加 `--ignore-case`、`--fixed-strings`、`--glob`、`--context`；尊重 `.gitignore`、包含隐藏文件、不读宿主 `RIPGREP_CONFIG_PATH`；长行截断（`GREP_MAX_LINE_LENGTH`）并记录 `linesTruncated`；输出双预算：默认 100 条匹配或 50KB（先到者），命中上限/字节上限/行截断分别追加可操作提示（如 `${limit} matches limit reached. Use limit=${limit*2} for more, or refine pattern`）；支持 AbortSignal 取消、可插拔远程操作；无 glob 时 rg 语义按文件名任意深度匹配；返回 `path:line: text`（含空格）并支持上下文行。
  - **Claude Code / Agent SDK**：官方工具参考（https://code.claude.com/docs/en/tools-reference 与 https://docs.anthropic.com/en/docs/claude-code/sdk/sdk-typescript ）：Grep 三种输出模式 `files_with_matches`（默认）/`content`/`count`；`content` 带文件路径与行号，`offset` 超过最后匹配返回 `No entries at this offset` 而不是误报无匹配；支持 `glob` 与 `type`（如 `py`/`rust`）；默认单行匹配，`multiline: true` 支持跨行；尊重 `.gitignore`（直接传 gitignored 文件路径可搜）；`-A/-B/-C` 上下文、`--hidden`、`--max-columns 500`、`head_limit`/`offset` 分页、输出约 20k 字符上限；支持别名 `c/a/c/include/regex`；只读并发安全；在 macOS/Linux 默认也可通过 Bash 内嵌 `ugrep`/`rg` 完成搜索。
  - **DeepSeek Harness**：`@deepseek-ai/dsh-tool-fs-search` README（https://www.npmjs.com/package/@deepseek-ai/dsh-tool-fs-search ）：`grep` 参数 `pattern`（ripgrep 正则）、可选 `path`（文件或目录）、`include`（单个正向 glob，拒绝逗号列表/否定形式，允许 `*.{ts,tsx}` 花括号）；底层用随包分发的 `rg --json` 解析（避免冒号分割歧义），按文件分组输出 `Line N: <preview>`；默认内联上限 250 条匹配、每行预览 2000 字节（UTF-8 安全截断并标 `(line truncated)`）、原始 stdout 上限 20MB、超时 30s；结构化错误 `SEARCH_INVALID_PATTERN` / `SEARCH_FAILED` / `SEARCH_RAW_OUTPUT_OVERFLOW` / `SEARCH_ABORTED`，rg exit 1 视为成功空结果；不向模型暴露 `head_limit`/offset/大小写/输出模式，建议需要上下文时再用 `read`。
  - **Codex**：当前 `codex-rs/core/src/tools/handlers/mod.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/mod.rs ）无独立 grep 处理器，默认走 shell/`unified_exec` + `tool_search`；历史提交（`https://github.com/openai/codex/blob/9950b5e265dbf94ae8b605c8ceee714875637e9d/codex-rs/core/src/tools/handlers/grep_files.rs`，公开分析 https://wasnotwas.com/writing/grep-across-agents/ 摘录源码）中 grep 工具走 `rg --files-with-matches --sortr=modified --regexp <pattern> <path>`，只返回文件路径（不含行号/内容/上下文），按 mtime 倒序，默认上限 100、最大 2000，两阶段“先找文件再 read”。
  - **ZCode**：官方 README（https://raw.githubusercontent.com/zai-org/ZCode/main/README.en.md ）确认 `apps/zcode-cli` 含 Agent CLI、runtime 与 tools；公开源码导览（https://pyshine.com/ZCode-Z-Ai-Coding-Agent-Harness-Source-Tour/ ）显示只读工具带 `readOnly`/`concurrentSafe` 元数据、可并行调度；ZCode 动态工作流说明（https://bingqiangzhou.github.io/posts/zcode-dynamic-workflow/ ）中 `files.grep` 与 `files.glob` 同为 harness 侧只读 journal 观察，上限 `grep 2000 行或 256KB` 且超限拒绝而非静默截断。未能在限定时间内定位 ZCode 内置 `grep` 工具源码文件，这里采用仓库结构、源码导览与公开文档作佐证。
- 结论：六家都认可 grep 必须是只读、可并发、有上限且显式告知截断/跳过；底层正则引擎主流全部是 ripgrep（Rust `regex` 家族），主流多数返回匹配行并带路径/行号（Codex 仅文件路径、Claude 默认文件路径可切换 content），普遍支持 `glob` 过滤、`literal`/`-i` 类字面量/大小写控制、跳过二进制与超大文件，并且都不倾向于让 JavaScript 正则语义/回溯源进入工具层。Moros TS 版的 `path:line:text` 内容优先、默认 100 条、固定 4 个忽略目录（不解析 `.gitignore`）是现有契约，本次保持。

**五问结论**

- 是否做复杂了？没有。新增一个 `grep.rs`，复用上一轮 `glob.rs` 的 `GlobPattern`（把结构和 `new`/`is_match` 提升为 `pub(crate)`）作为 `glob` 文件名过滤器、复用 `json_type_name`、`is_missing_path`；唯一新增依赖是标准生态的 `regex` crate（`workspace.dependencies` 加 `regex = "1"`，`core` 引入），不启动 `rg`/`grep` 子进程、不处理下载二进制/退出码/stderr/json 事件解析，不上 `.gitignore` 解析器。
- 有没有更好的实现方案？
  1. **用 `regex` crate 取代 JS `RegExp`，并删除 `isUnsafeRegex` 嵌套量词拒绝**：`regex` 是有限自动机（Thompson NFA/DFA）线性时间匹配，任意正则对任意输入都保证无灾难性回溯，因此 JS 时代为防 ReDoS 加的 `(a+)+`、`(.*)(.*)` 启发式拒绝不再必要；`(a+)+` 这类在 TS 被拒的合法模式现在可安全执行。更重要的是 Grok/Pi/Claude/DeepSeek 底层 `rg` 的正则就是 Rust `regex` 语义，改用它反而与主流一致；不支持 JS 的 lookaround/backreference 时由 `regex::Error` 返回可读错误（`Invalid regular expression: ...`），`ignoreCase` 用 `RegexBuilder::case_insensitive`（Unicode simple case folding）。`literal=true` 不走正则，按 TS 用字面量包含（`ignoreCase` 时对 needle 和 line 用 Unicode `to_lowercase`）。
  2. **整次搜索用一次 `spawn_blocking` 同步执行**：与 glob 相同，目录遍历、stat、读文件、正则匹配全部在阻塞线程池完成；没有每文件 asyncify 或子进程启动成本，不占 async worker。`std::fs::metadata` 先判大小 >32MiB 再读，读后再次检查实际长度（复刻 TS 双检查）；`read` 失败计 unreadable；二进制只看前 8192 字节 NUL（复刻 TS）；跳过逻辑不拖垮整次搜索。
  3. **正则只编译一次，过滤/截断顺序保持最优**：先编译 regex（无效正则立刻失败，早于文件系统访问，与 TS 顺序一致）；目录遍历时先按忽略目录/符号链接/文件名 glob 过滤（`GlobPattern` 复用，空 `glob` 等价未设置）再 stat/read，减少无用 IO；命中数达到 `limit` 立刻从行循环返回并停止整个遍历，不继续搜索剩余目录/文件。
  4. **行切分与截断逐字对齐 TS 且避免分配**：按 `\n` 扫描，若换行前一个字节是 `\r` 则剥离（等价 `/\r?\n/`，孤立 `\r` 保留为内容）；空文本产生一行空串；UTF-8 lossy 解码并剥离开头一个 U+FEFF；行长 >4000 **字符**时用 `char_indices().nth(4000)` 切到字节边界并追加 `…`（未超长用 `Cow::Borrowed` 零分配），并在截断后的行上匹配（与 TS 一致；注：JS 按 UTF-16 码元计 4000，Rust 按 Unicode 标量计，含大量 emoji 的极端行截断点会略不同）。
  5. **保留 Moros 产品契约**：保持默认 100 条、最大 1000；保持 `path:line:text`（冒号无空格、目录目标相对路径、单文件 basename）；保持固定忽略 `.git`/`.moros`/`node_modules`/`dist` 与不跟随符号链接；保持跳过统计文案 `[N binary file(s), N oversized file(s), N unreadable file(s), N director(y|ies) skipped]`；不引入上下文行/多行模式/type 过滤/输出模式/files_with_matches 默认/offset 分页/mtime 排序/.gitignore 解析——这些是 Claude/Grok/Pi 等各自扩展的产品形态，Moros 契约是内容优先、固定四目录、最小参数集，与 Pi 默认 limit 100 一致。单文件目标包含忽略目录名检查与 glob basename 过滤也按 TS 保留。
- 能否用最小代码实现？可以。新增 `core/src/tools/builtins/grep.rs`（预计实现约 420 行 + 单测约 160 行）；`builtins/mod.rs` 与 `tools/mod.rs` 各加一行导出；`glob.rs` 中 `GlobPattern`/`new`/`is_match` 从私有改 `pub(crate)`（函数体不变）；根 `Cargo.toml` 加 `regex = "1"`，`core/Cargo.toml` 加 `regex.workspace = true`（Cargo.lock 更新，已确认 rsproxy 可下载 `regex 1.13.2` 离线缓存元数据/拉取可用）。
- 性能是否最好？当前约束下是：一次 `spawn_blocking` 完成同步 DFS 遍历 + stat + 读文件 + 正则匹配，无线程间异步调度或子进程 IPC；regex 编译一次、线性时间匹配；`glob` 过滤在 stat/read 之前；不匹配的文件不读内容；大文件不读；二进制跳过；命中达 `limit` 立即停止所有后续 IO；大小写敏感正则/字面量路径零额外分配，长行截断用 `Cow` 只在超 4000 字符时分配；输出规模受 `limit ≤ 1000` 与每行 ≤4001 字符约束；峰值内存 ≤ 当前文件上限 32MiB + 结果字符串。注：单线程同步遍历对超大仓库吞吐不如多线程 `rg`/并行 walker，但 Moros 只在固定忽略目录下搜索、不解析 `.gitignore` 且模型交互为单次工具调用，当前实现代码最少、内存可控、性能足够；未引入外部 `rg` 进程避免平台依赖与额外二进制分发。
- 主流 agent harness 是否一致？核心逻辑一致：只读并发、按行搜索、正则默认 + 字面量/忽略大小写/文件名 glob 过滤、跳过二进制/超大/不可读文件并给出说明、结果上限与截断提示、单文件与目录均支持、错误清晰。差异均为产品形态：输出 `path:line:text` 内容优先（Claude 默认仅文件列表但支持 content；Codex 仅文件列表；Pi/DeepSeek 返回内容行）；默认 100 条（Pi 100、Claude/Grok 有各自 head_limit、DeepSeek 250、Codex 100）；不含上下文/多行/type/输出模式/分页（Claude/Grok 较丰富）；不解析 `.gitignore`（Pi/Claude/DeepSeek 尊重；Grok 默认尊重；ZCode 动态工作流按显式路径；Moros 固定四忽略目录与原 TS 一致）；正则引擎改用 Rust `regex` 与 `rg` 主流一致且消除 ReDoS 和 JS `isUnsafeRegex` 限制。独立判断：保持 Moros 既有最小参数与固定忽略目录契约，不在本步扩张工具接口；采用 Rust `regex` 与单次同步搜索是对齐主流的实现质量升级。

**设计决策**

- `Cargo.toml`：`[workspace.dependencies]` 增加 `regex = "1"`；`core/Cargo.toml` 增加 `regex.workspace = true`。
- `core/src/tools/builtins/glob.rs`：`struct GlobPattern` → `pub(crate) struct GlobPattern`，`fn new`、`fn is_match` → `pub(crate)`，供 `grep.rs` 复用文件名 glob 过滤。
- `core/src/tools/builtins/grep.rs`：
  - 常量：`IGNORED_DIRECTORIES`（与 glob 相同四个）、`MAX_FILE_BYTES = 32 * 1024 * 1024`、`MAX_LINE_LENGTH = 4000`、`BINARY_SAMPLE_BYTES = 8192`、`DEFAULT_LIMIT = 100`、`MAX_LIMIT = 1000`、`MAX_PATTERN_LENGTH = 512`、TS 原文 `DESCRIPTION`。
  - `pub struct GrepTool;`（`Debug, Clone, Copy, Default`，`new()`）实现 `Tool`：name `"grep"`、description 原文、resource `Read`、`parameters()` 与 Zod JSON Schema 逐字一致、`parse_arguments`（默认 path `.`、ignoreCase/literal false、limit 100；`glob` 可选且未传不插入；pattern 允许空串但 UTF-16 长度 ≤512；输出顺序 `pattern, path, [glob], ignoreCase, literal, limit`；报错 `"{field}: {zod message}"`）、`paths`/`apply_resolved_paths`/`is_concurrency_safe = true`、`execute` boxed future 内部解析参数后 `search_files(PathBuf, String, Option<String>, bool, bool, usize)`（或传 `GrepArgs`）。
  - `LineMatcher`：`Regex(regex::Regex)` / `LiteralCaseSensitive(String)` / `LiteralIgnoreCase(String)`；构造时 `literal=false` → `RegexBuilder::new(pattern).case_insensitive(ignore_case).build()`，错误 `Invalid regular expression: {error}`；literal 时忽略大小写预先把 needle 转小写；匹配时 regex `is_match`、字面量 `contains`、忽略大小写 `line.to_lowercase().contains(needle)`。
  - `SearchState { matches, limit, truncated, skipped_binary, skipped_large, skipped_unreadable, skipped_directories }`：`search_file(path, label, matcher)` 按 TS 顺序 stat（失败→unreadable）→ size >32MiB（large）→ read（失败→unreadable）→ data.len() >32MiB（large）→ 前 8192 字节含 0（binary）→ `String::from_utf8_lossy` + 剥离首 U+FEFF → 逐行按 `/\r?\n/` 语义（空文本一行空串）→ `line_for_match` 长行截断（`Cow`）→ 匹配后 push `"{label}:{line_number}:{line}"`；命中达到 limit 置 `truncated = true` 并立即返回。
  - `search_files_blocking(root, args) -> Result<ToolResult, ToolError>`：先编译 `LineMatcher` 和可选的 `GlobPattern`（空 glob 视为 None）→ `fs::metadata(root)`（ENOENT→`Path does not exist: {root}`，其他 io 错误透传）→ 单文件：basename 若在忽略目录名集合则跳过，否则应用 glob 过滤器后 `search_file(root, basename)`；目录：`(PathBuf, relative_dir)` 栈 DFS，read_dir 失败计 skipped_directories 跳过，忽略目录/符号链接/非普通文件跳过，目录入栈不经过 glob 过滤，文件按 basename 过 glob 过滤后 `search_file(path, relative_path)`，命中达 limit 立刻退出全部循环；`render_result` 输出 `No matches.` 或 `matches.join("\n")` + 按需追加 `[truncated at {limit} matching lines]` 与 `[跳过统计 skipped]`（跳过项固定顺序 binary/large/unreadable/directories，directories 单复数 `directory`/`directories`；无跳过时无该行）。
  - 模块内单测（计划 6 个）：schema 与 Zod 原文一致；参数默认/可选 glob/未知键/错误文案表（缺 pattern、超长、bool 类型、limit 边界/浮点）；正则与字面量（含 ignoreCase、无效正则错误、`(a+)+` 可安全执行）；行切分（空文本、尾随换行、CRLF、孤立 CR、BOM、非法 UTF-8）；长行 4000 字符截断 + `…` 与 UTF-8 边界；跳过统计/截断提示渲染格式与单复数。
  - 集成测试 `core/tests/tools_grep.rs`（计划 7 个）：元数据/schema/路径钩子契约；目录递归搜索与 `path:line:text` 格式、glob basename 过滤、limit 截断提示；literal 与 ignoreCase 及空 pattern 匹配空行；忽略目录/符号链接/二进制/超大（稀疏 32MiB+1）/不可读（Unix cfg）与跳过提示；单文件目标 basename/glob/忽略名行为；行切分/长行截断/BOM/孤立 CR 兼容；缺失路径/无效正则/非法参数错误。
- 暂不实现：`tools/builtin` 装配（等待 write/edit/todo/shell 等）；`grep` 上下文行、多行、type 过滤、输出模式、offset 分页、`.gitignore` 解析（后续如有需要单独立项）；`write`/`edit` 等其余内置工具。

**实现产出（2026-12-19 第四十二条完成）**

- 依赖：根 `Cargo.toml` 的 `[workspace.dependencies]` 新增 `regex = "1"`；`core/Cargo.toml` 新增 `regex.workspace = true`。`Cargo.lock` 更新（新增 `regex v1.13.2`、`regex-automata v0.4.19`、`regex-syntax v0.8.12`、`aho-corasick v1.1.5`，均从 rsproxy 成功拉取）。
- `core/src/tools/builtins/glob.rs`：`GlobPattern`、`GlobPattern::new`、`GlobPattern::is_match` 可见性从私有改为 `pub(crate)`（逻辑未改），供 `grep` 复用文件名 glob 过滤。
- `core/src/tools/builtins/mod.rs` 与 `core/src/tools/mod.rs`：注册并导出 `grep` 模块与 `GrepTool`。
- 新增 `core/src/tools/builtins/grep.rs`（750 行，其中实现约 554 行 + 单测 5 个约 196 行）：
  - 常量与描述逐字对齐 TS：忽略目录四件套、32MiB 文件上限、4000 字符行上限、8192 字节二进制采样、默认 100 条/上限 1000、pattern 最长 512、描述原文。
  - `GrepTool` 实现 `Tool`：name/description/resource `Read`；`parameters()` 与 Zod JSON Schema 逐字一致；`parse_arguments` 解析默认值（path `.`、ignoreCase/literal false、limit 100、glob 未传则输出中省略）、剥离未知键、输出键顺序 `pattern, path, [glob], ignoreCase, literal, limit`、错误文案逐字复刻 Zod（含 UTF-16 长度校验 pattern 512、limit 整数范围/浮点/安全整数检查）；`paths` 仅在传了字符串 path 时返回该路径；`apply_resolved_paths` 写回首个解析路径；`is_concurrency_safe` 恒为 true；`execute` 在 `tokio::task::spawn_blocking` 中调用同步搜索。
  - `LineMatcher`：`literal=false` 用 `RegexBuilder::new(pattern).case_insensitive(ignore_case).build()`，编译失败返回 `Invalid regular expression: {error}`；`literal=true` 用包含匹配，`ignoreCase` 时对 needle 和行 `to_lowercase()` 后比较。**有意移除 TS 的 `isUnsafeRegex` 拒绝**（Rust `regex` 线性时间无回溯，`^(a+)+$` 等模式可安全执行）。
  - `SearchState::search_file`：按 TS 顺序 stat（失败计 unreadable）→ size >32MiB 计 large → read（失败计 unreadable）→ 实际长度 >32MiB 计 large → 前 8192 字节含 NUL 计 binary → UTF-8 lossy 解码并剥离开头一个 BOM → 按 `/\r?\n/` 语义逐行（空文本产生一行空串；孤立 `\r` 保留为内容；尾随换行产生末尾空行）→ 行长超 4000 字符先截断并加 `…`（`Cow`，未超长零分配）→ 在截断后的行上匹配 → push `"{label}:{line}:{text}"`，命中数达到 limit 立即置 `truncated=true` 并停止。
  - `search_files_blocking`：先编译 matcher 与 glob 过滤器（空字符串 glob 视为未设置）再 `fs::metadata(root)`（ENOENT → `Path does not exist: {path}`，其他 IO 错误透传）；单文件目标以 basename 为标签，同样检查忽略目录名与 basename glob 过滤；目录目标用 `(PathBuf, relative_dir)` 栈 DFS，`read_dir`/项错误计 skipped_directories，跳过忽略目录名/符号链接/非普通文件，目录入栈不应用 glob 过滤，文件过 `GlobPattern::is_match(basename)` 后才搜索，`relative_path` 用 `/` 连接；命中达 limit 立即退出遍历。
  - `render_result` / `skip_note`：无命中输出 `No matches.`（有跳过时拼接 ` [.. skipped]`）；有命中输出匹配行 join `\n`，再按需追加 `[truncated at {limit} matching lines]` 与跳过统计行；跳过顺序固定 binary → oversized → unreadable → directories，`directory/directories` 单复数，其余固定 `file(s)`。
  - 模块内 5 个单测：schema 与 Zod 原文一致；参数默认/可选 glob/未知键/13 组错误文案；matcher 正则/字面量/大小写/`^(a+)+$` 线性安全/非法正则/lookahead 拒绝与 literal 放行；长行截断 4000 字符（ASCII 与中文 UTF-8 边界、`Cow::Borrowed` 零拷贝）；结果及提示渲染（截断 + 四类跳过 + 单复数 + 空结果）。
- 新增 `core/tests/tools_grep.rs`（490 行，Windows 7 个集成测试 + 1 个 `cfg(unix)` 不可读文件测试）：元数据/schema/路径钩子/参数契约；目录递归搜索与 `*.ts`、`*.{ts,tsx}`、`*.md`、空 glob、单文件 limit 截断及恰等 limit 提示；literal/ignoreCase/空 pattern/安全嵌套量词/非法正则/lookahead 与 literal 放行；忽略四目录 + `.env` 保留 + NUL 二进制 + 稀疏 32MiB+1 大文件 + 符号链接（Unix）跳过与统计顺序；单文件 basename/glob 失配与命中/`dist`/`node_modules` 文件名跳过；CRLF/孤立 CR/无尾换行/BOM/非法 UTF-8/长行截断（匹配在截断后）/超 4000 字符处 needle 不命中；缺失路径/非法正则/execute 参数错误；Unix 下 chmod 000 文件计入 unreadable。
- 校验：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --quiet` 全绿；单元测试 52→57（+5），集成测试新增 7 个（Windows；Unix 额外 +1 个 cfg 用例），总测试数 444→456（Unix 下为 458）。此前第四十一条日志将总数误记为 439（漏算 5 个单测），已在第四十一条修正为 444。

**踩坑 / 已知差异**

- 依赖拉取：`regex` 及 3 个传递 crate 不在本地缓存，首次 `cargo check` 通过 rsproxy 成功下载并编译（无网络阻塞）；`cargo info regex` 查询需带 `--registry crates-io`（本机默认 registry 已替换为 rsproxy-sparse）。
- 正则语义与原 TS/JS 不同（有意对齐主流 rg/Rust regex）：Rust `regex` 线性时间，故删除 `isUnsafeRegex`；`(a+)+` 类原被拒模式现在可安全运行；JS 支持的 lookahead/lookbehind/backreference 在 Rust `regex` 中不支持，会返回 `Invalid regular expression: ...`（`literal=true` 仍可搜字面量）。`ignoreCase` 正则为 Unicode simple case folding，字面量为 Unicode `to_lowercase()`（对齐 JS `toLocaleLowerCase("en-US")` 的近似，不处理土耳其语等 locale 特例）。
- 行长截断单位：TS `fullLine.length` 按 UTF-16 码元计 4000；Rust 按 Unicode 标量（`char_indices().nth(4000)`）计，中文均为 1 个码元一致，emoji 等代理对字符会略有差异（Rust 实际可容纳更多显示字符）；截断后追加 U+2026 `…`，且匹配发生在截断后的行文本上（与 TS 一致）。
- `pattern` 长度校验用 `encode_utf16().count()` 复刻 JS `z.string().max(512)` 的 UTF-16 长度语义；`limit` 复刻 Zod 安全整数与 int 校验文案；空 pattern 合法并匹配所有行（含空行）。
- 行切分细节：严格按 `\r?\n`（只剥离 `\n` 前一个 `\r`），孤立 `\r` 保留在行内容中；空文件产生 1 行空串；尾随 `\n` 产生末尾空行；BOM 仅剥离文件开头一个 U+FEFF；无效 UTF-8 用 `String::from_utf8_lossy` 替换 U+FFFD（占用分配，与 Node Buffer.toString 语义一致）。
- 单文件目标也会检查 basename 是否属于忽略目录名集合以及是否匹配 `glob`（复刻 TS 对合成 entry 的同一套判断）；空字符串 `glob` 在 TS 为 falsy 等于不过滤，Rust 同样按未设置处理。
- 目录遍历顺序与 TS 一样依赖 `read_dir` 顺序（未额外排序），因此多文件命中输出顺序不保证；集成测试对多文件结果排序断言，单文件结果保持行号顺序。
- 能力边界：未实现 `.gitignore` 解析、上下文行、多行匹配、type 过滤、输出模式、offset 分页、并行遍历（保持第四十一条固定四忽略目录与最小参数契约；这些属于 Claude/Grok/Pi 等扩展形态，后续如需另立功能项）。

**下一步**：第四十二条完成。继续按依赖顺序进入下一个内置工具（先调研六家 `write`/`edit` 的覆盖/原子写入/读后写校验/并发与权限语义，按固定流程写五问与设计进本日志后再实现）。

---

## 2026-12-19 · 阶段 3：`tools/builtins/write`（write 工具）（原 `packages/core/src/tools/builtins/write.ts` → `core/src/tools/builtins/write.rs`）

**调研来源**

- 原 TS 实现 `packages/core/src/tools/builtins/write.ts`（48 行，已通读）：
  - 名称 `write`，描述 `"Create a new workspace file or overwrite an existing one with complete content. Prefer edit for small changes to an existing file, and read before overwriting."`；`resource: "write"`（工具声明未提供 `isConcurrencySafe`，沿用默认独占）；`paths(args) = [asToolArguments(args).path as string]`；`applyResolvedPaths` 写回 `path: paths[0]`。
  - Schema（Zod）：
    - `path: z.string().min(1).describe("Workspace file path to create or overwrite.")`
    - `content: z.string().describe("Complete file content; this replaces the existing file.")`
    - Node 22 实测 `z.toJSONSchema` 原文：`{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"path":{"type":"string","minLength":1,"description":"Workspace file path to create or overwrite."},"content":{"type":"string","description":"Complete file content; this replaces the existing file."}},"required":["path","content"],"additionalProperties":false}`。
    - Zod 校验实测：`{}` 依次报 path、content 缺失；`path:""` → `Too small: expected string to have >=1 characters`（同时 content 缺失也报，但按字段顺序先 path）；`content` 非字符串 → `content: Invalid input: expected string, received number`；`path:1` → `path: Invalid input: expected string, received number`；未传 `content` → `content: Invalid input: expected string, received undefined`；未知键被剥离，输出键顺序 `path, content`；空 `content` 合法。
  - 执行 `writeFileTool(args)`：
    1. 先 `stat(path)`（跟随符号链接），`isMissingPath`（仅 ENOENT）视为不存在继续；其他错误直接抛出。若 `info?.isDirectory()` → 抛 `Path is a directory; write targets a file`。
    2. `await atomicWriteFile(path, content)`：父目录递归创建（目标可能是不存在的叶子），同目录 `<path>.<uuid>.tmp` 以 `wx` 排他创建 → 写入 UTF-8 → `sync` → rename 覆盖；失败清理临时文件；Windows 上对 EPERM/EACCES/EBUSY 按 20ms×次数退避重试最多 5 次。
    3. 成功返回 `{ content: "Wrote ${basename(path)} (${content.length} characters).", changedPaths: [path] }`。注意 `content.length` 是 JavaScript UTF-16 码元数，不是字节数也不是 Unicode 标量数（含 emoji 时比 chars 多）；`basename` 为 Node `path.basename` 宿主平台语义。
  - 无专门 TS 单测文件（`packages/core/tests` 只有 `atomic-file.test.ts`、`read-tool.test.ts` 等）；行为由读写工具与 harness 管线共同使用。
- 主流 agent harness 调研（六家）：
  - **Grok Build（OpenCode 移植的 `write` 工具）**：`crates/codegen/xai-grok-tools/src/implementations/opencode/write/mod.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/implementations/opencode/write/mod.rs ，已通读）：`WriteInput { file_path: String, content: String }`（snake_case；文档要求绝对路径，运行时常按 cwd/display cwd 解析）；描述模板 `Create or overwrite a file.`、覆盖前建议先读、父目录自动创建；`ToolKind::Write`、`lock_path_param() = Some("file_path")` 走按路径加锁；`is_read_only=false`、`ToolScope::Write`；执行时先尽力读取旧内容（不存在记 `existed=false`），创建父目录，通过 `FileSystem` 资源写整文件；成功后发送 `FileWritten { absolute_path, content, previous_content, is_new_file }` 通知（供 UI diff/统计），输出 `Wrote file successfully to {path}.` 或 `The file {path} has been created.`，并把 old/new 作为 `SearchReplaceOutput::EditsApplied` 返回（含行增删统计）；单元测试覆盖新建、覆盖、父目录创建、空内容、相对路径解析、缺文件系统资源错误。
  - **pi agent**：`packages/coding-agent/src/core/tools/write.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/write.ts ）与 `file-mutation-queue.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/file-mutation-queue.ts ）：TypeBox schema `path`、`content`（均 string，无 min）；描述 `Write content to a file. Creates the file if it doesn't exist, overwrites if it does. Automatically creates parent directories.`；指引 “Use write only for new files or complete rewrites.”；按 `withFileMutationQueue(absolutePath)`（realpath/大小写归一 key，跨平台统一）串行同一目标的写操作、不同文件并行，避免并发写/编辑互相覆盖；先 `mkdir(dir, {recursive:true})` 再 `writeFile(utf8)`，在 await 前后检查 AbortSignal；成功输出 `Successfully wrote to {path}`；可通过 `WriteOperations` 注入远端文件系统（如 SSH），但默认直接本地写，不做原子 rename/fsync。
  - **Codex**：当前 `codex-rs/core/src/tools/handlers/mod.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/mod.rs ）确认无独立 `write` 工具；文件新建/修改统一走 `apply_patch`（freeform patch 工具，`apply_patch.rs`、`apply_patch_spec.rs`：https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/apply_patch.rs ），通过 `*** Add File`/`Update File`/`Delete File`/`Move to` hunk 完成，按 turn sandbox 权限与多环境路由校验，流式解析 patch 并产出 diff 事件；没有工具层“必须先 read 才能写”的拦截（由审批/沙箱与 patch 匹配失败处理）。
  - **Claude Code**：官方工具参考（https://code.claude.com/docs/en/tools-reference#write-tool-behavior ）：Write 创建新文件或用完整内容覆盖现有文件；会拒绝覆盖某些非 UTF-8 文件（如 Shift-JIS 文本）；是否要求先 read 取决于模型与文件（Opus 4.6/Haiku 4.5 及更早模型总是要求本会话读过才允许覆盖，新模型在读取无需额外授权时可覆盖；Jupyter notebook 或被 `PARTIAL view` 部分读取的文件始终要求读过；新文件不受此限；用 Bash 查看也可满足该要求）；局部修改用 Edit；权限规则上 Edit(...) 授权同时给 Write 同路径读/写权限，Read deny 同样阻止 Write；PreToolUse hook 输入包含 `file_path`、`content`（官方 hooks 示例与 SDK 类型）。
  - **ZCode**：官方 Hooks 文档（https://zcode.z.ai/en/docs/hooks 与中文版 https://zcode.z.ai/cn/docs/hooks ）明确模型调用 `Write` 工具时 `tool_input` 为 Claude Code 兼容的 `{ "file_path": "...", "content": "..." }`，PreToolUse hook 可 deny 或通过 `updatedInput` 整体替换输入并按工具参数 schema 重新校验；matcher 文档写明 `ApplyPatch` 会被 `Write`/`Edit` 匹配；官方 Hooks 示例即以 `.env` 写入拦截为例；Safety Confirmation 文档（https://zcode.z.ai/en/docs/safety-confirm ）说明写文件在 Ask/Plan 模式下需确认，Full access 可免逐次确认，文件变更展示摘要并支持 Undo。未在限定时间内定位 ZCode 内置 write 实现源码文件，上述参数名与权限/钩子行为来自其官方文档。
  - **DeepSeek Harness**：`@deepseek-ai/dsh-tool-fs` npm README（https://www.npmjs.com/package/@deepseek-ai/dsh-tool-fs ）与 `docs/tool-catalog.md`（https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/docs/tool-catalog.md ）：`write` schema `{ file_path, content }`，描述 `Create or fully replace a UTF-8 text file.`；guidance 提示覆盖已有文件前先 read、局部改动用 edit；默认部署预期加载 `@deepseek-ai/dsh-fs-policy`，在 `fs/write-intent` 事件门上要求“覆盖已有文件前必须已读且版本未变”（新建不需要），没有策略插件时裸 provider 无条件写；文件提供方 `writeText` 做原子 create/replace（按目标加锁），不设工具超时（仅通过 signal 取消）；成功返回 5 行 envelope（`<path>`、`<type>file</type>`、`<content>`、`Created file` / `Updated file`、`</content>`），规范结果附带 `{ path, operation: 'create'|'update', before, after }` 供 diff 卡片；写成功后发 `fs/observed`；写/edit 独占调度、read 可并发。
  - 小结：六家都把 write 定位为“整文件创建/覆盖、自动建父目录、写类资源/需审批或策略门控、非并发安全”，只是在传输格式与增强策略不同：Grok 通知与 diff 统计、Pi 文件级写队列、Codex 统一用 apply_patch、Claude 按模型/文件执行 read-before-write 并拒绝非 UTF-8、DeepSeek 可选策略门控 + 原子写 + before/after diff、ZCode hook/权限/undo。
- 结论：Moros 的 `write` 工具应保持 TS 薄契约：参数 `{path, content}`、`resource=write`、默认非并发安全、只拦截已存在目录、父目录自动创建、原子写替换、成功返回 `Wrote <basename> (<UTF-16 长度> characters).` 并带 `changedPaths`。读后写/审批/权限/hook/undo/diff 通知属于 harness 管线与后续策略层，不在单个工具内强行加锁或缓存（与 TS 架构及 Grok/Pi/DeepSeek 的工具层/策略层分离一致）；原子写复用已完成的 `support::atomic_file`。

**五问结论**

- 是否做复杂了？不复杂。工具本质只有三步：规范化参数（Zod 等价）→ 检查目标是否已是目录（缺失放行，其他 IO 错误透传）→ 调用共享 `atomic_write_file` 并拼成功消息。不新增原子写实现、不新增依赖、不引入文件级锁表/会话读取记录/权限判定（这些分别在各家的 runtime/policy/权限系统，Moros 的 TS write 工具也未承担；留在后续 harness/权限功能实现）。
- 有没有更好的实现方案？
  1. 复用 `crate::support::atomic_file::atomic_write_file`：同目录临时文件 + `create_new` + `write_all` + `sync_all` + Windows rename 退避重试，和 TS `atomicWriteFile` 行为一致，且已有独立测试；比普通 `fs::write` 更抗崩溃、半截文件与并发覆盖。父目录由它递归创建。
  2. 用 `tokio::fs::metadata` 做前置检查（跟随符号链接，对应 Node `stat`），仅 `is_missing_path`（NotFound/ENOENT）视为可创建；`is_dir()` 返回 TS 原文 `Path is a directory; write targets a file`；其他 IO 错误原样 `ToolError`；不调用 `spawn_blocking`（只有一次异步 metadata + 异步原子写，无需阻塞线程池）。
  3. 参数入口 `execute` 用 `Map::remove` 取走 `path`/`content` 所有权，避免把可能很大的 `content` 再拷贝一份；`parse_arguments` 仍克隆规范化成 `{path, content}` 供管线；统一一个 `WriteArgs` 解析函数（传入 owned map），错误文案逐字对齐 Zod（`path: Too small...`、`path/content: Invalid input: expected string, received {type|undefined}`），校验顺序 path → content，未知键剥离，空 content 合法。
  4. 成功消息里的字符数按 `content.encode_utf16().count()` 计算，复刻 JS `content.length`（UTF-16 码元；emoji/代理对计 2）；basename 用 `Path::components().next_back()` 对齐 Node `path.basename` 的常见情形（普通尾段、`.`/`..`、根路径）。
  5. 工具层不强制 read-before-write：主流中 Grok/Pi/Codex 均不在 write 工具本体强制，Claude 由会话读取记录与模型规则控制，DeepSeek 由可选的 policy 事件门控制，ZCode 由权限模式/hook 控制；Moros 原 TS write 只靠描述提示 “read before overwriting”，保持同样分层，后续在 harness/policy 层实现时再统一。
- 能否用最小代码实现？可以。新增 `core/src/tools/builtins/write.rs`（预计实现约 150 行 + 单测约 100 行），`builtins/mod.rs` 与 `tools/mod.rs` 各加一行导出，无新 Cargo 依赖；没有对 `support::atomic_file` 做任何改动。
- 性能是否最好？写一次文件只有：1 次 `metadata` + 1 次 `create_dir_all` + 1 次排他创建 + 1 次 `write_all`（直接借用 content 字节）+ 1 次 `sync_all` + 1 次 rename；无中间 `String` 克隆（execute 路径零额外内容拷贝）、无正则/JSON 二次序列化、无额外线程/锁；只读前检查 1 次 stat，无重复 stat；错误路径不创建临时文件（目录拦截发生在 atomic_write 之前）。`encode_utf16().count()` 为 O(n) 但与写文件 IO 相比可忽略；句柄在 rename 前显式 drop，兼容 Windows。
- 主流 agent harness 是否一致？核心一致：整文件创建/覆盖、自动建父目录、写类资源（`resource: write`）、默认独占不并发安全、成功返回路径/摘要、目录/IO 错误清晰。差异是各家增强形态：
  - 参数命名：Moros/Pi/Grok 用 `path`（Grok 实际为 `file_path`）与 `content`；Claude/DeepSeek/ZCode 用 `file_path` + `content`。Moros 保持既有 `path` 契约与前后端接口，不改为 snake_case 字段。
  - 原子写：Moros TS 与 Rust 都原子（temp+fsync+rename），DeepSeek 也原子；Pi 直接 `writeFile`（但按文件队列串行）；Grok 经 FileSystem 资源写（是否原子由 provider 决定）；Claude/Codex 由各自实现/补丁应用决定。
  - 读后写：Moros 不在 write 本体强制（仅描述提示）；Claude 按模型/文件、DeepSeek 可配策略强制；Grok/Pi/Codex 也不在工具本体强制。保持 Moros 现有分层，不新增会话状态。
  - 非 UTF-8 拒绝（Claude）、hook/审批（ZCode/Claude/Codex）、FileWritten/diff 通知（Grok/DeepSeek）、写队列（Pi）：属于各 harness 的管线/通知/策略能力，Moros 后续按计划在对应模块迁，不在本步混入。
  - 独立判断：保留 Moros 原有 `path`/`content` 与消息格式契约；复用已有原子写和统一异步 fs 是正确实现，无需为对齐而改参数名或加入非本工具职责的策略层。

**设计决策**

- `core/src/tools/builtins/write.rs`：
  - 常量 `DESCRIPTION`（TS 原文）、`PATH_TOO_SMALL = "path: Too small: expected string to have >=1 characters"`。
  - `pub struct WriteTool;`（`Debug, Clone, Copy, Default`，`new()`）实现 `Tool`：name `"write"`、description 原文、resource `ToolResource::Write`、`parameters()` 与 Zod JSON Schema 逐字一致（`$schema`、type object、properties path/content 顺序、required `[path, content]`、additionalProperties false）、`parse_arguments` 用 `parse_owned_write_arguments(arguments.clone())` 后按 `path, content` 顺序重建 Map、`paths` 取字符串 path（无则空）、`apply_resolved_paths` 写回首个路径、`is_concurrency_safe` 保持默认 `false`、`execute` 对 owned Map 调用 `parse_owned_write_arguments`（零内容拷贝）后 `write_file`.
  - `WriteArgs { path: String, content: String }`；`parse_owned_write_arguments(mut arguments: Map<String, Value>) -> Result<WriteArgs, String>`：`path` 先校验（缺失/非字符串/空串），`content` 后校验（缺失/非字符串），错误文案对齐 Zod；忽略未知键。
  - `write_file(args: WriteArgs) -> Result<ToolResult, ToolError>`：`tokio::fs::metadata` 检查，NotFound 放行，`is_dir()` 返回 `Path is a directory; write targets a file`，其他错误 `Err(error.into())`；调用 `atomic_write_file(Path::new(&args.path), args.content.as_bytes()).await?`；成功 `ToolResult::text(format!("Wrote {} ({} characters).", basename(path), args.content.encode_utf16().count()))` 并设置 `changed_paths = vec![args.path]`。
  - `basename(path: &Path) -> String`：取 `path.components().next_back()`：Normal → lossy 文件名，ParentDir → `..`，CurDir → `.`，其余（Root/Prefix）→ 空串。
  - 模块内单测（3 个）：schema 与 Zod 原文一致；参数解析默认（无默认值）/未知键剥离/所有错误文案（缺 path、空 path、path 类型、缺 content、content 类型/null）；basename 行为（普通名、尾部分隔符、父目录、根、`.`）。
- `core/src/tools/builtins/mod.rs`：`pub mod write;`、`pub use write::WriteTool;`。
- `core/src/tools/mod.rs`：`pub use builtins::{GlobTool, GrepTool, ReadTool, WriteTool};`。
- 集成测试 `core/tests/tools_write.rs`（计划 5 个）：元数据/schema/路径钩子/parse_arguments 契约；新建嵌套文件（父目录自动创建、按字节校验内容、UTF-16 字符数含 emoji、`changed_paths`、无临时文件残留）；覆盖已有文件与空内容、保留完整替换；目标已存在目录报错且不修改目录/不落临时文件；execute 直接参数错误（缺 content、空 path、类型错误、缺失文件不产生副作用）。
- 暂不实现：read-before-write 策略/会话文件版本跟踪、写文件并发队列、Grok 式 `FileWritten` 通知与 diff 统计、权限/hook/undo、非 UTF-8 拒绝（这些属于后续 harness/policy/权限/会话层）；`tools/builtin` 装配（继续留给 `edit` 等内置工具完成后统一做）。

**实现产出（2026-12-19 第四十三条完成）**

- 新增 `core/src/tools/builtins/write.rs`（270 行：实现 170 行 + 3 个模块内单测 100 行）：
  - `WriteTool` 完整实现 `Tool`：`name = "write"`、TS 原文描述、`ToolResource::Write`、`parameters()` 与 Node 22 + Zod 输出的 JSON Schema 逐字一致、`parse_arguments` 规范化并剥离未知键、`paths` 取 `path`、`apply_resolved_paths` 写回首路径、`is_concurrency_safe` 默认 `false`、`execute` 用 owned Map 解析（不额外拷贝 `content`）。
  - `parse_owned_write_arguments`：先 `path` 后 `content` 的顺序校验，逐字复刻 Zod 错误文案（缺失/类型错误/空串）；空 `content` 合法。
  - `write_file`：`tokio::fs::metadata` 检查目标，`is_missing_path` 放行，已有目录报 `Path is a directory; write targets a file`，其他 IO 错误透传；复用 `support::atomic_file::atomic_write_file` 原子写入并自动创建父目录；成功消息按 `encode_utf16().count()` 计算 UTF-16 码元数，`basename` 对齐 Node 常见路径语义，`changed_paths` 返回原始 `path`。
  - 模块内单测 3 个：schema 逐字比对、参数解析/错误文案全表、basename 常见情形。
- 新增 `core/tests/tools_write.rs`（180 行，5 个集成测试）：
  - `metadata_matches_ts_tool_contract`：name/description/resource/schema/paths/apply_resolved_paths/非并发安全/parse_arguments。
  - `creates_nested_file_reporting_utf16_length_and_changed_path`：自动创建父目录、`hello\n😀` 计 8 个 UTF-16 码元、字节级落盘一致、`changed_paths`、无 `.tmp` 残留。
  - `overwrites_existing_file_and_allows_empty_content`：覆盖已有长内容、空内容合法、消息字符数与目录无临时文件。
  - `rejects_existing_directory_target_without_side_effects`：目录目标报 TS 原文错误，目录内文件不变、目录外无临时文件。
  - `reports_invalid_arguments_and_does_not_touch_disk`：缺 `content`、空 `path`、非法 `content`/`path` 类型错误逐字一致，失败不创建文件。
- 更新 `core/src/tools/builtins/mod.rs`、`core/src/tools/mod.rs` 导出 `WriteTool`。
- 校验结果：`cargo fmt --all` 无改动、`cargo clippy --workspace --all-targets -- -D warnings` 无警告、`cargo test --workspace --quiet` 全部通过；测试总数 456 → **464**（Windows；核心 lib 单测 57 → 60，新增集成测试 5；Unix 下因 grep 的 cfg(unix) 用例为 466）。无新增依赖，未改动 `support::atomic_file`。

**踩坑 / 已知差异**

- Node `path.basename` 与 Rust `Path::components()` 对尾部分隔符、`.`/`..` 的归一化在主流路径上一致；测试覆盖普通名、尾斜杠、`a/..`、`.`、根路径、中文名。极端路径（如带尾随空格/多分隔符混合）在各平台上的 Node 归一化细节未逐一穷举。
- `content` 字符数刻意用 UTF-16 码元（`encode_utf16().count()`）而非 Unicode 标量或字节数，保证含 emoji（代理对）时与 JS `content.length` 一致（如 `hello\n😀` 报 8 而非 7）。
- `parse_arguments` 为契约兼容仍克隆整个参数 Map（与其他工具一致）；真正执行路径 `execute` 直接拿走 owned Map 中的 `path`/`content`，避免对大文件内容二次拷贝。
- 工具层按 TS 契约不强制 read-before-write、不做非 UTF-8 拒绝、不发送文件变更通知/不做并发文件锁；这些属于 Moros 后续 harness/policy/事件/权限层，已在本条设计决策中说明原因（六家主流实现的分层位置也不同）。

**下一步**：第四十三条完成。继续下一个内置工具 `edit`（原 `packages/core/src/tools/builtins/edit.ts` → `core/src/tools/builtins/edit.rs`）：先调研六家精确编辑/批量替换/唯一性/CRLF 归一/空 oldText/重叠区间/缺失文件/目录/原子写语义，写五问与设计到本日志后再实现。

---

## 2026-12-19 · 阶段 3：`tools/builtins/edit`（精确编辑工具）（原 `packages/core/src/tools/builtins/edit.ts` → `core/src/tools/builtins/edit.rs`）

**调研来源**

- 原 TS 实现 `packages/core/src/tools/builtins/edit.ts`（94 行，已通读）：
  - 名称 `edit`，描述 `"Apply exact, unique text replacements to an existing workspace file. Read the file first; oldText must match the current content exactly, including whitespace. Use write only for new files or full rewrites."`；`resource: "write"`（未声明 `isConcurrencySafe`，默认独占）；`paths(args) = [path]`；`applyResolvedPaths` 写回 `path: paths[0]`。
  - Schema（Zod）：`path: z.string().min(1).describe("Workspace file to edit.")`；`edits: z.array(z.object({ oldText: z.string().describe("Exact text to replace; must occur exactly once in the original file, including whitespace."), newText: z.string().describe("Replacement text.") })).min(1).describe("Non-overlapping replacements applied to the original file.")`。
  - Node 22 实测 `z.toJSONSchema(EDIT_SCHEMA)` 原文：
    `{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"path":{"type":"string","minLength":1,"description":"Workspace file to edit."},"edits":{"minItems":1,"type":"array","items":{"type":"object","properties":{"oldText":{"type":"string","description":"Exact text to replace; must occur exactly once in the original file, including whitespace."},"newText":{"type":"string","description":"Replacement text."}},"required":["oldText","newText"],"additionalProperties":false},"description":"Non-overlapping replacements applied to the original file."}},"required":["path","edits"],"additionalProperties":false}`。
  - Zod 校验实测：路径/数组缺失与类型错误文案同其他工具（`Invalid input: expected array, received object`、`Too small: expected array to have >=1 items` 等）；数组元素非对象报 `Invalid input: expected object, received null/number/array/string`；元素字段缺失/类型错分别报 `edits[0].oldText`/`edits[0].newText` 对应 `expected string, received undefined/number`；未知键（顶层与 edits 元素内）均被剥离；输出键顺序 `path, edits`，元素键顺序 `oldText, newText`；空 `oldText`/空 `newText` 通过 schema，空 `oldText` 在执行阶段才报错。
  - 执行 `applyEdits(args)`：
    1. `readFile(path, "utf8")`（Node UTF-8 解码，非法字节替换为 U+FFFD）；捕获 `isMissingPath`（ENOENT）→ `Error("File does not exist: {path}")`；捕获 `isDirectoryError`（EISDIR）→ `Error("Path is a directory; edit targets a file")`；其他错误原样抛出。
    2. EOL：原文含 `\r\n` 时 `eol = "\r\n"`，否则 `"\n"`；`normalized = original.replace(/\r\n/g, "\n")`。注意只要有 CRLF，写回时把 updated 中所有 `\n` 替换为 `\r\n`（混合行尾会统一成 CRLF，与 Grok search_replace 一致）；仅 `\r\n` 被归一，孤立 `\r` 不动。
    3. 逐条 edit 按输入顺序处理：`oldText`、`newText` 各自把 `\r\n` 归一为 `\n`；`oldText` 为空 → `Edit targets cannot be empty`；`start = normalized.indexOf(oldText)`；`preview = oldText.replace(/\n/g, "\\n").slice(0, 80)`；`start < 0` → `Edit target not found: {preview}`；`countOccurrences(normalized, oldText)` 非重叠计数（`indexOf(needle, index + needle.length)`），`> 1` → `Edit target occurs {occurrences} times; include more surrounding context: {preview}`；记录 `{ start, end: start + oldText.length, replacement: newText }`。
    4. 所有 edit 都相对同一份原始归一文本定位（不增量），按 `start` 升序稳定排序；相邻区间 `ranges[i].start < ranges[i-1].end` → `Edit ranges must not overlap`（相邻首尾相接 `==` 允许）。允许 `newText === oldText`（无变更也写回并成功），不禁止替换后内容不变。
    5. 逆序 splice 生成 updated；若 `eol` 为 CRLF 则 `updated.replace(/\n/g, "\r\n")`；`await atomicWriteFile(path, updated)`；返回 `{ content: "Updated ${basename(path)} (${edits.length} replacement(s)).", changedPaths: [path] }`。
  - 无专门 TS 单测文件。
- 主流 agent harness 调研（六家）：
  - **Grok Build（OpenCode 命名空间 `edit`，并另有 grok_build `search_replace`）**：`crates/codegen/xai-grok-tools/src/implementations/opencode/edit/mod.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/implementations/opencode/edit/mod.rs ）与 `implementations/grok_build/search_replace/mod.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/implementations/grok_build/search_replace/mod.rs ）：单条编辑参数 `file_path`、`old_string`、`new_string`、`replace_all`（camelCase 序列化 `filePath/oldString/newString/replaceAll`，按路径加锁 `lock_path_param`）；目录报 `File path is a directory`；`old_string == new_string` 报 “Old string and new string are the same”；`old_string` 为空是创建新文件模式（目标已存在且非空报 `FileAlreadyExists`）；否则替换：CRLF 文件先归一为 LF 匹配、写回恢复全 CRLF（`search_replace` 测试覆盖混合行尾统一为 CRLF）；精确未命中时可尝试 Unicode 排版字符 confusables 规范化回退；多处匹配且 `replace_all=false` 报 MultipleMatchesFound；成功后发 `FileWritten` 通知并输出 diff / `SearchReplaceOutput`；有 `skip_read_before_edit` 配置（默认 false，策略层控制），并提示用 read 输出时不要带行号前缀。
  - **pi agent**：`packages/coding-agent/src/core/tools/edit.ts` 与 `edit-diff.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/edit.ts 、https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/edit-diff.ts ）：批量 `path` + `edits: [{oldText, newText}]`（另兼容旧单条 `oldText/newText` 和 JSON 字符串形式工具输入）；所有 edit 相对原始归一内容定位，必须非空、唯一、非重叠；strip BOM 后匹配（写回带 BOM）；`normalizeToLF` 把 `\r\n` 和孤立 `\r` 都归一为 `\n`；精确失败时尝试模糊匹配（NFKC、去行尾空白、智能引号/破折号/特殊空格转 ASCII）；写回按原行保留未触及行的行尾（替换文本继承起始行行尾）；替换后无变化（`baseContent === newContent`）报 “No changes made”；同一文件通过 `withFileMutationQueues` 排队，不同文件并行；返回统一 diff/patch 和首变更行；输出 `Successfully replaced N block(s) in {path}.`。
  - **Codex**：无独立 `edit`，文件修改统一经 `apply_patch`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/apply_patch_spec.rs 、`apply_patch.rs`）：Add/Update/Delete/Move + hunk 上下文匹配，整体 patch 验证、沙箱/审批与流式 diff；没有单文件 `oldText/newText` 批量编辑接口。
  - **Claude Code**：官方 Tools reference（https://code.claude.com/docs/en/tools-reference#edit-tool-behavior ）：`Edit` 是精确字符串替换（`old_string` / `new_string`，可选 `replace_all: true`）；要求 exact 匹配（空白/缩进差一个字符即失败）、默认必须唯一、多处时加更长上下文或 `replace_all`；read-before-edit 按模型/文件会话策略控制（Opus 4.6/Haiku 4.5 及更早强制先读，新模型在读取无需授权等条件下可跳过；PARTIAL view 不算已读；Bash `cat/grep` 等单文件查看也可满足）；文件被外部改动后只要能按当前内容精确唯一匹配仍可编辑并提示；`Edit(...)` allow 规则同时授予同路径 read 权限，`Read` deny 同时阻止 Edit/Write；部分非 UTF-8 文件拒绝写入。
  - **ZCode**：官方 Hooks 文档（https://zcode.z.ai/en/docs/hooks ）显示工具事件包含 `Write`/`Edit`，matcher 文档说明 `ApplyPatch` 由 `Write` 和 `Edit` 匹配，PreToolUse 可 deny/ask/allow 或通过 `updatedInput` 整体替换按 schema 重新校验；文件修改在 Ask/Plan 模式需确认、Full access 省确认、支持文件变更摘要与 Undo（https://zcode.z.ai/en/docs/safety-confirm ）；未定位到开源内置 edit 实现源码，参数与 Claude Code 兼容，精确编辑/唯一性与权限/回滚分层与 Claude 一致。
  - **DeepSeek Harness**：`docs/tool-catalog.md`（https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/docs/tool-catalog.md ）与文件系统参考（https://deepseek-harness.github.io/deepseek-harness/reference/subsystems/filesystem ）：内置 `edit` 参数 `file_path`、`old_string`、`new_string`、`replace_all`（默认 false；false 时 old_string 必须唯一）；`FsEditRequest` 规定 oldString 非空字面量、在 LF 归一后精确匹配、空 newString 表示删除、replaceAll 替换全部；提供方 `editText` 在单个变更临界区内完成版本守卫（先验版本，陈旧报 `FS_STALE_VERSION`）、匹配、行尾处理、原子替换，成功返回版本与 LF 归一的 `before`/`after` 供前端 diff 卡片；可选 `dsh-fs-observation-policy` 要求目标已被 read 观察且版本未变（未见报 `FS_NOT_OBSERVED`，缺失/陈旧报 `FS_STALE_VERSION`），默认组合未启用时可无条件编辑；无工具超时，仅 `AbortSignal` 取消；写/edit 互斥、read 可并发；另提供 `apply_patch` 与 `str_replace_editor`。
  - 小结：六家共性是“字面精确、默认唯一、整文件原子落盘、保留或明确处理行尾”，差异在单条 vs 批量：Moros/pi 一次多条，Grok/Claude/DeepSeek 单条+replace_all，Codex hunk 补丁；Pi 额外 strip BOM/模糊回退/行级保留行尾/拒绝对内容无变化的编辑，Grok 额外 confusable 回退与创建模式，Claude/DeepSeek 把 read-before-edit 与审批/版本守卫放在策略层。
- 结论：Moros `edit` 保持 TS 契约：批量 `edits[]` 相对原始内容定位、精确匹配、唯一性、非重叠、CRLF 统一归一/恢复、空 oldText 报错、目录/缺失文件专用诊断、复用 `atomic_write_file`、返回 `Updated <basename> (<N> replacement(s)).` 与 `changedPaths`。不引入 Pi 的模糊匹配/BOM 剥离/旧参数兼容（会改变 Moros 严格精确契约与错误行为），不引入 replace_all（批量 edits 已可表达），不把 read-before-edit/版本守卫塞进工具本体。

**五问结论**

- 是否做复杂了？不复杂。核心管线是：校验参数 → 读文件（UTF-8 lossy 对齐 Node）→ 归一 CRLF 为 LF → 对每条 oldText 做精确查找/非重叠计数/构造区间 → 按 start 排序并检查相邻重叠 → 一次线性扫描拼出更新文本 → 恢复 CRLF → 原子写 → 返回摘要。没有新依赖、没有正则、没有会话状态。
- 有没有更好的实现方案？
  1. 复写文件：复用 `support::atomic_file::atomic_write_file`（同目录临时文件 + `create_new` + `write_all` + `sync_all` + rename 重试），与 TS `atomicWriteFile` 一致。
  2. 行尾性能：LF 文件不分配归一字符串（`Cow::Borrowed`），仅含 `\r\n` 时才 `replace` 成 LF；每条 edit 的 `oldText/newText` 也用 `Cow` 按需归一。
  3. 替换拼接：TS 逆序逐次 `slice + replacement + slice` 会多次复制整文件；Rust 先按 `start` 排序并验证非重叠，再预分配容量一次扫描拼接（`String::with_capacity(normalized.len() - removed + inserted)`），结果等价且时间 O(n)、分配更少。区间偏移用 UTF-8 字节下标（`str::find` / `match_indices` 返回的边界），与 JS UTF-16 下标在匹配/替换结果上等价。
  4. 读文件用 `tokio::fs::read` + `String::from_utf8_lossy` 复刻 Node `readFile("utf8")` 对非法字节替换 U+FFFD 的行为（避免 `read_to_string` 对非 UTF-8 直接报错）。缺失→`File does not exist: {path}`；目录判断使用 `is_directory_error`（Linux EISDIR），并在读错误冷路径上用一次 `metadata().is_dir()` 兜底，覆盖 Windows 打开目录返回 PermissionDenied 的情况（不增加成功路径的额外 stat）。
  5. 共享 `basename`：把 `write.rs` 的 `basename` 提到 `tools/tool_utils.rs` 作为 `pub(crate)` 复用，避免两个工具各维护一份 Node `path.basename` 语义；不改写 write 行为（其既有单测继续覆盖）。
  6. 错误预览：`oldText` 中 `\n` 替换为字面 `\n`（两个字符）后截取前 80 个 UTF-16 码元，对齐 JS `.slice(0, 80)`；非 BMP 字符若恰跨 80 边界则不拆代理对（与 JS 可能产生孤立高代理项不同，显示结果更安全，记入已知差异）。
- 能否用最小代码实现？可以。新增 `core/src/tools/builtins/edit.rs`（预计实现约 230 行 + 单测约 120 行），`tool_utils.rs` 增加共享 `basename`（约 12 行）并让 `write.rs` 改用它，`builtins/mod.rs` / `tools/mod.rs` 各加导出一行；新增集成测试 `core/tests/tools_edit.rs`；无新 Cargo 依赖。
- 性能是否最好？成功路径：1 次 `tokio::fs::read` + 归一（LF 文件零拷贝）+ 每条 edit 一次 `find`/`match_indices` 扫描（O(E·N)，与 TS 相同；edits 通常 1–5 条，用 Aho-Corasick 属于过度优化）+ 排序（O(E log E)）+ 一次预分配构造 + 1 次原子写（`write_all`/`sync_all`/rename）；无 `spawn_blocking`、无正则、无额外临时 `String` 拼接循环；冷错误路径才做目录 stat 兜底。大文件只做必要分配（CRLF 归一/最终输出/读取字节各一份）。
- 主流 agent harness 是否一致？核心逻辑一致：字面精确匹配、默认要求唯一、非重叠、结果原子落盘、处理 CRLF 与 LF oldText 匹配。差异与取舍：
  - 批量 vs 单条：Moros 与 pi 用 `edits[]` 批量（Moros 字段 `oldText/newText` 与 pi 相同），Grok/Claude/DeepSeek 用单条 `old_string/new_string` + `replace_all`，Codex 用 `apply_patch`。保持 Moros 批量契约，不额外加 `replace_all` 或创建模式（创建归 `write`）。
  - 行尾：Moros TS 与 Grok 类似——含 CRLF 的文件先按 LF 匹配，写回时全文件恢复 CRLF（混合行尾被统一成 CRLF）；Pi 只改触及行并保留未触及行的原始行尾且把孤立 `\r` 也归一；DeepSeek 存储层 LF 归一化 + 原子替换并返回 before/after。Moros 按 TS 现有语义逐字实现，避免改变既有契约。
  - 模糊匹配/confusable 回退：仅 Pi/Grok 有；Moros TS 与 Claude 都是严格精确匹配，本工具保持严格精确（错误信息直接给预览让模型纠正）。
  - BOM：Pi 匹配前剥离 BOM、写回时恢复；Moros TS 不剥 BOM（BOM 保留在原文前缀里，编辑后续文本正常匹配；oldText 若显式包含首行文本也能在 BOM 后匹配）。按 TS 行为保留。
  - 无变化编辑：Pi 拒绝 `No changes made`；Moros TS 允许 `newText == oldText` 并成功写回；保持 TS 契约。
  - read-before-edit/版本守卫/hook/undo/diff 展示/写队列：Claude、DeepSeek、ZCode、Grok、Pi 分别在策略层/钩子/事件/文件队列处理；Moros 工具层不做，留给后续 harness/policy/事件功能。

**设计决策**

- `core/src/tools/builtins/edit.rs`：
  - 常量 `DESCRIPTION`（TS 原文三段拼接）；`pub struct EditTool;`（`Debug, Clone, Copy, Default`、`new()`）实现 `Tool`：name `"edit"`、description 原文、`resource = ToolResource::Write`、`parameters()` 与 Zod JSON Schema 逐字（含键顺序）一致、`parse_arguments` 用 `parse_edit_arguments` 校验后按 `path, edits` 顺序重建（元素仅 `oldText, newText`）、`paths` 取字符串 `path`、`apply_resolved_paths` 写回首个路径、`is_concurrency_safe` 默认 `false`、`execute` 解析后调用 `apply_edits`。
  - `EditArgs { path: String, edits: Vec<TextEdit> }`、`TextEdit { old_text: String, new_text: String }`。
  - `parse_edit_arguments(&Map) -> Result<EditArgs, String>`：校验顺序 `path`（缺失/非字符串/空串）→ `edits`（缺失/非数组/空数组）→ 逐元素（非对象 → `edits[{i}]: Invalid input: expected object, received {type}`；`oldText` → `edits[{i}].oldText: ...`；`newText` → `edits[{i}].newText: ...`；字段顺序 oldText → newText，未知键剥离）。错误文案对齐 Zod，嵌套路径采用 `edits[0].oldText:` 格式（对应 Zod issue path，Rust 侧按现有“字段: 原因”风格扁平化）。
  - `apply_edits(args: EditArgs) -> Result<ToolResult, ToolError>`：
    1. `tokio::fs::read(path)`；错误映射：`is_missing_path` → `File does not exist: {args.path}`；`is_directory_error` 或冷路径 `tokio::fs::metadata(path).await.is_ok_and(|m| m.is_dir())` → `Path is a directory; edit targets a file`；其他 `Err(error.into())`。
    2. `String::from_utf8_lossy(&bytes)`；`crlf = original.contains("\r\n")`；`normalized = if crlf { Cow::Owned(original.replace("\r\n", "\n")) } else { Cow::Borrowed(&original) }`。
    3. 逐条 edit（保持输入顺序）：`normalize_newlines`（仅把 `\r\n` → `\n`）处理 oldText/newText；empty → `Edit targets cannot be empty`；`find` 未命中 → `Edit target not found: {preview}`；`match_indices(...).count()`（非重叠）>1 → `Edit target occurs {n} times; include more surrounding context: {preview}`；保存 `ReplacementRange { start, end: start + old_text.len(), replacement: new_text.into_owned() }`。
    4. `ranges.sort_by_key(|r| r.start)`（稳定），`windows(2)` 检查 `next.start < prev.end` → `Edit ranges must not overlap`。
    5. `apply_ranges` 预分配一次扫描重建（`normalized.len() - removed + inserted`，拼接未触及片段与新文本）；`if crlf { updated = updated.replace('\n', "\r\n") }`；`atomic_write_file(path, updated.as_bytes()).await?`。
    6. 返回 `ToolResult::text(format!("Updated {} ({} replacement(s)).", basename(path), args.edits.len()))`，`changed_paths = vec![args.path]`。
  - 辅助函数：`normalize_newlines(&str) -> Cow<str>`（无 CRLF 借用）；`preview_target(&str) -> String`（`\n` → 字面 `\\n` 后按 UTF-16 码元截前 80，char 边界安全）；`apply_ranges(&str, &[ReplacementRange]) -> String`。
  - 模块内单测（计划 3 个）：schema 序列化与 Zod 原文逐字一致；parse_arguments 未知键剥离、输出键顺序、全量错误文案表（含嵌套元素）；`preview_target` 换行转义/80 字符截断/多字节安全（也可顺带覆盖 normalize_newlines）。
- `core/src/tools/tool_utils.rs`：新增 `pub(crate) fn basename(path: &Path) -> String`（从 `write.rs` 迁移，语义不变）；`write.rs` 改从 `tool_utils` 导入，移除本地副本与 `Component` import。
- `core/src/tools/builtins/mod.rs`：`pub mod edit;`、`pub use edit::EditTool;`。
- `core/src/tools/mod.rs`：导出 `EditTool`。
- 集成测试 `core/tests/tools_edit.rs`（计划 6 个）：
  1. `metadata_matches_ts_tool_contract`：name/description/resource/schema 逐字（序列化比对）/paths/apply_resolved_paths/非并发安全/parse_arguments 规范化与错误。
  2. `applies_multiple_edits_against_original_file`：乱序多条编辑相对原文定位、结果正确、`Updated <basename> (2 replacement(s)).`、`changed_paths`、无 `.tmp` 残留；包含相邻区间（首尾相接）允许。
  3. `matches_lf_edits_against_crlf_file_and_restores_crlf`：CRLF 文件中 LF oldText 匹配、newText 含 LF/CRLF 均归一、写回全 CRLF、未触及行保留、消息与 `changed_paths`。
  4. `reports_missing_file_and_directory_targets`：缺失文件与已存在目录（Windows 兜底）返回精确 TS 文案。
  5. `rejects_invalid_edits_without_modifying_file`：空 oldText、未找到（含换行转义预览与 80 字符截断）、多次出现、区间重叠；逐一断言精确错误且原文件内容未变、无临时文件；覆盖“前一条合法、后一条失败”不产生部分写入。
  6. `reports_invalid_arguments_without_touching_disk`：execute 直接传缺 edits、空 edits、元素非对象、缺 oldText/newText、类型错误等，断言精确错误且文件未变。
- 暂不实现：read-before-edit/版本守卫、文件级写队列、模糊匹配/Unicode 归一化回退、BOM 剥离、replace_all/创建模式、无变化拒绝、diff/patch 明细、FileWritten 通知、hook/审批/undo；这些留待后续 harness/policy 层或另立功能项。

**实现产出（2026-12-19 第四十四条完成）**

- 新增 `core/src/tools/builtins/edit.rs`（448 行：实现 338 行 + 3 个模块内单测 110 行）：
  - `EditTool` 完整实现 `Tool`：`name = "edit"`、TS 原文描述、`ToolResource::Write`、`parameters()` 与 Node 22 + Zod 输出 JSON Schema 逐字且键顺序一致、`parse_arguments` 校验并规范化（顶层与元素未知键剥离，键顺序 `path, edits` / `oldText, newText`）、`paths` 取 `path`、`apply_resolved_paths` 写回首路径、`is_concurrency_safe` 默认 `false`、`execute` 解析后 `apply_edits`。
  - `parse_edit_arguments`：按 `path` → `edits` → 逐元素 `oldText` → `newText` 顺序校验；错误文案对齐 Zod（缺失/类型错误/`path` 空串/`edits` 空数组/元素非对象/元素字段错误），嵌套字段扁平为 `edits[0].oldText: ...` 风格；空 `oldText`/`newText` 通过 schema 留给执行阶段。
  - `apply_edits`：`tokio::fs::read` + `String::from_utf8_lossy`（复刻 Node UTF-8 解码替换 U+FFFD）；缺失文件 `File does not exist: {path}`；目录（`is_directory_error` 或冷路径 `metadata().is_dir()` 兜底，覆盖 Windows PermissionDenied）→ `Path is a directory; edit targets a file`；其他 IO 错误透传。LF 文件用 `Cow::Borrowed` 零拷贝归一，CRLF 文件归一为 LF 匹配，逐条 edit 相对同一归一原文定位，非重叠 `match_indices` 计数判唯一，空 oldText 报 `Edit targets cannot be empty`，预览 `\n` 转义后按 UTF-16 码元截 80 且不拆代理对；排序后相邻 `start < prev.end` 报 `Edit ranges must not overlap`；`apply_ranges` 预分配一次扫描拼接（替代 TS 逆序多次 slice），CRLF 文件写回前全量恢复 `\r\n`；复用 `support::atomic_file::atomic_write_file` 原子写入；返回 `Updated <basename> (<edits.len()> replacement(s)).` 与 `changed_paths = [path]`。
  - 模块内单测 3 个：schema 序列化逐字比对；参数规范化/错误文案全表（含嵌套路径、`edits` 缺失/非数组/空数组、元素类型错误、字段顺序）；`preview_target`（换行转义、80 字符截断、emoji 代理对边界）与 `normalize_newlines`（CRLF 归一、孤立 CR 保留、无 CRLF 借用）。
- 共享重构：`core/src/tools/tool_utils.rs` 新增 `pub(crate) fn basename(path: &Path) -> String`（从 `write.rs` 迁移，行为不变）；`write.rs` 改为导入 `tool_utils::basename`，删除本地副本与 `Component` import。
- 新增 `core/tests/tools_edit.rs`（269 行，6 个集成测试）：
  - `metadata_matches_ts_tool_contract`：name/description/resource/schema 逐字串比对/paths/apply_resolved_paths/非并发安全/parse_arguments 规范化与错误。
  - `applies_multiple_edits_against_original_file_and_allows_touching_ranges`：乱序多条（含中文字符串，验证 UTF-8 字节偏移）相对原文定位并正确输出、`Updated sample.txt (3 replacement(s)).`、`changed_paths`；相邻首尾相接区间允许；无临时文件残留。
  - `matches_lf_edits_against_crlf_file_and_restores_crlf`：CRLF 文件中 LF oldText 匹配、newText 含 CRLF/LF 归一、写回恢复全 CRLF（`ONE\r\nTWO\r\nline3\r\n`）、消息与 `changed_paths`。
  - `reports_missing_file_and_directory_targets`：缺失文件精确文案；已存在目录精确文案且目录无副作用（Windows 走 metadata 兜底验证通过）。
  - `rejects_invalid_edits_without_modifying_file`：空 oldText、未找到（含 CRLF/换行转义预览与 80 字符截断）、3 次重复、区间重叠、前一条合法后一条失败不产生部分写入；每例断言原文件内容不变、无临时文件。
  - `reports_invalid_arguments_without_touching_file`：execute 直接传缺 path、空 edits、元素 null、缺 newText、oldText 类型错误、空 path，断言精确错误且文件未改动。
- 更新 `core/src/tools/builtins/mod.rs`、`core/src/tools/mod.rs` 导出 `EditTool`。
- 校验结果：`cargo fmt --all` 通过；`cargo clippy --workspace --all-targets -- -D warnings` 无警告；`cargo test --workspace --quiet` 全绿。测试总数 464 → **473**（Windows；核心 lib 单测 60 → 63，新增集成测试 6；Unix 下因 grep 的 cfg(unix) 用例为 475）。第一次全量测试中既有 `llm_client::complete_sends_request_streams_text_and_reasoning` 在 Windows 出现一次非确定性 `WouldBlock (10035)` 失败，未改动该模块，立即重跑全量全绿；后续若复现再单独排查。无新增依赖，未改动 `support::atomic_file`。

**踩坑 / 已知差异**

- 参数错误格式：TS 管线返回 ZodError 的 `.message`（JSON issues 数组）；Rust 按既有工具风格扁平化为单个可读错误字符串，嵌套路径用 `edits[0].oldText: Invalid input: ...`（对应 Zod issue path）。
- 预览截断：JS `.slice(0, 80)` 按 UTF-16 码元计数，理论上可能在非 BMP 字符中间截出孤立代理项；Rust 实现停在 char 边界之前（不会拆 emoji），ASCII/BMP 文本逐字一致，极端代理对跨 80 边界时 Rust 少一个完整字符。
- 行尾语义严格对齐 TS：只要有 `\r\n` 就全归一为 LF 匹配，写回时把结果中所有 `\n` 转回 `\r\n`（混合行尾文件因此统一成 CRLF）；孤立 `\r` 不归一。没有采用 pi 的逐行保留原始行尾与孤立 CR 归一。
- 非法 UTF-8：Node `readFile("utf8")` 用 U+FFFD 替换非法字节后按字符串编辑并在写回时保存替换字符；Rust `String::from_utf8_lossy` 行为一致（不因非法 UTF-8 直接失败）。
- 严格精确匹配、不剥 BOM、不拒绝 `newText == oldText` 的“无变化”编辑（照 TS 成功写回）、不做 replace_all/创建模式/模糊回退；这些与 pi/Grok 的扩展能力不同，但符合 Moros TS 契约与 Claude 精确匹配语义。
- 目录识别在 Windows 上 `read` 返回的不是 `IsADirectory`，通过冷错误路径 `metadata().is_dir()` 兜底映射为 TS 文案（成功路径不增加 stat）。
- 只读/写工具共享的 `basename` 已移入 `tool_utils`，`write.rs` 仅改导入来源，行为与既有测试不变。

**下一步**：第四十四条完成。继续下一个内置工具 `todo`（原 `packages/core/src/tools/builtins/todo.ts` → `core/src/tools/builtins/todo.rs`）：先调研六家 todo/todowrite 工具的参数、状态机、事件/输出、并发与校验语义，写五问与设计到本日志后实现。

---

## 2026-12-19 · 阶段 3：`tools/builtins/todo`（任务清单工具）（原 `packages/core/src/tools/builtins/todo.ts` → `core/src/tools/builtins/todo.rs`）

**调研来源**

- 原 TS 实现 `packages/core/src/tools/builtins/todo.ts`（50 行，已通读）：
  - 名称 `todo`，描述 `"Record and update the user-visible task list for multi-step work (3+ distinct steps). Skip it for trivial single-step or purely conversational requests. Send the complete list on every call — it replaces the previous list. Add one todo per concrete step before you start, keep exactly one item in_progress while working, and mark each completed as soon as it is done. Do not call it just to repeat an unchanged list, and do not restate the list in your reply — the harness already displays it. Use it for progress tracking, not for notes or results."`；`resource: "read"`（不碰文件/不跑命令，只更新界面任务卡，免审批免沙箱）；未声明 `paths`/`applyResolvedPaths`/`command`/`isConcurrencySafe`（沿用默认独占/排序屏障，避免同批多个 todo 调用乱序）。
  - Schema（Zod）：
    - `todos: z.array(z.object({ content: z.string().min(1).describe("Task description shown to the user."), status: z.enum(["pending", "in_progress", "completed", "failed"]).describe("One of pending, in_progress, completed, or failed."), explanation: z.string().optional().describe("Optional short note for this task.") })).describe("The full task list; each call replaces the previous list.")`（数组无 min，空数组合法，用于清空列表；`content` 不 trim，仅要求 UTF-16 长度 >=1）。
    - `explanation: z.string().optional().describe("Optional note shown with the task list.")`。
  - Node 22 实测 `z.toJSONSchema(TODO_SCHEMA)` 原文：
    `{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"todos":{"type":"array","items":{"type":"object","properties":{"content":{"type":"string","minLength":1,"description":"Task description shown to the user."},"status":{"type":"string","enum":["pending","in_progress","completed","failed"],"description":"One of pending, in_progress, completed, or failed."},"explanation":{"description":"Optional short note for this task.","type":"string"}},"required":["content","status"],"additionalProperties":false},"description":"The full task list; each call replaces the previous list."},"explanation":{"description":"Optional note shown with the task list.","type":"string"}},"required":["todos"],"additionalProperties":false}`。
  - Zod 校验实测：`{}` → `todos: Invalid input: expected array, received undefined`；`todos` 非数组 → `expected array, received {type}`；空数组合法；元素非对象 → `todos[0]: Invalid input: expected object, received null/number/...`；`content` 缺失 → `todos[0].content: Invalid input: expected string, received undefined`；`content` 空串 → `todos[0].content: Too small: expected string to have >=1 characters`；`status` 缺失、字符串不在枚举或非字符串（含 number）→ 一律 `todos[0].status: Invalid option: expected one of "pending"|"in_progress"|"completed"|"failed"`；`explanation` 传入 null/number → `todos[0].explanation: Invalid input: expected string, received null/number`（可选但不可为 null）；顶层 `explanation` 同理报 `explanation: Invalid input: expected string, received ...`；未知键（顶层与元素内）被剥离；输出键顺序：顶层 `todos` 后 `explanation`（若存在），元素 `content`、`status`、`explanation`（若存在）；字段校验顺序按 `content → status → explanation` 逐元素，之后顶层 `explanation`。
  - 执行 `updateTodos(args)`：`count = todos.length`；返回 `{ content: "Task list updated (${count} task${count === 1 ? "" : "s"})." }`。无文件、无命令、无内存状态、无 `changedPaths`；任务列表由工具调用参数表达，`packages/terminal/src/tui/app/widget/todo-card.ts` 的 `todoCardFromArgs` 从每次 `todo` 调用参数重建卡片（当前列表即会话最后一次调用参数，续聊与回填靠会话事件重放），`packages/core/src/loop/agent-loop.ts` 也从最后一次 `tool.call(todo)` 参数提取未完成项做停滞提醒（间隔 8 步、maxChars 4096，走系统提示通道）。`todo-card` 会把 `content.trim()` 为空视作非法而不渲染任务卡（这是界面层防御，schema 本身只校验长度 >=1）。
- 主流 agent harness 调研（六家）：
  - **Grok Build（OpenCode 命名空间 `todowrite` + grok_build todo 基础设施）**：`crates/codegen/xai-grok-tools/src/implementations/opencode/todowrite/mod.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/implementations/opencode/todowrite/mod.rs ）：工具名 `todowrite`，`ToolKind::Plan`、写权限 scope 为 Read；输入 `todos: [{ content, status, priority }]`（status 字符串默认 `pending/in_progress/completed/cancelled`，priority `high/medium/low`；无调用方 ID）；整表替换：每次调用清空 `State<TodoState>` 并按数组顺序用位置作为 id 写入共享资源，输出 `TodosUpdated { summary_for_prompt, todos, state }`；空列表输出 `No tasks currently tracked.`；描述详细包含何时用/不用、状态含义、一次一个 in_progress、任务拆解建议；未显式限制仅一个 in_progress（写在提示词指导），未知 status 静默兜底 Pending（宽松解析）。
  - **pi agent**：核心工具列表（`packages/coding-agent/src/core/tools/index.ts`，https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/index.ts ）仅含 `read/bash/powershell/edit/write/grep/find/ls`，**没有内置 todo 工具**；任务跟踪由扩展机制或调用方自行提供，无 schema 可对齐。
  - **Codex**：使用 `update_plan` 工具（`codex-rs/core/src/tools/handlers/plan_spec.rs` 与 `plan.rs`，https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/plan_spec.rs 、https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/plan.rs ）：参数 `plan: [{ step, status }]`（必填 `step`、`status`；status 枚举 `pending | in_progress | completed`；`additionalProperties: false`）+ 可选 `explanation`；描述要求 “At most one step can be in_progress at a time.”；Plan 模式下拒绝调用（“update_plan is a TODO/checklist tool and is not allowed in Plan mode”）；执行发送 `EventMsg::PlanUpdate(args)` 事件供 UI 展示，工具输出固定 `Plan updated`；属于内置 control tool，不做文件/命令副作用，也没有内容非空/去重/状态机运行时校验（数组可为空，校验主要靠 schema 与提示词）。
  - **Claude Code**：官方 Tools reference 与 Agent SDK todo tracking（https://code.claude.com/docs/en/tools-reference#task-tool-availability 、https://code.claude.com/docs/en/agent-sdk/todo-tracking ）：任务跟踪工具包括 `TodoWrite` 与 `TaskCreate/TaskGet/TaskUpdate/TaskList`；部分模型默认提供 Task 四件套，设置 `CLAUDE_CODE_ENABLE_TASKS=0` 时改用 `TodoWrite`；生命周期为 pending → in_progress → completed（不再需要时 TaskUpdate 设 deleted）；复杂多步（3+ 动作）、用户给多任务、长操作或用户明确要求时使用，极短/单步可跳过；UI 通过结构化 tool_use 输入渲染进度。资料未给出 TodoWrite 完整逐字 schema（本次仅抓到生命周期与可用性），理念与 Moros 一致：整表由模型调用参数表达、状态枚举、多步任务跟踪而非笔记。
  - **ZCode**：官方文档 `Goal mode`（https://zcode.z.ai/en/docs/goal ）与 `ADE Tools`（https://zcode.z.ai/en/docs/ADE-tools ）提到 Agent 在长任务中会更新 to-dos、按迭代在摘要面板展示 checklist 进度与当前待办，任务列表/摘要与执行模式（Ask/Plan/Full access）绑定；官方文档站与 GitHub 未定位到内置 todo 工具的公开源码与精确 schema，ZCode 官方 Hooks 文档也未列出 todo 专属事件；无法逐字对齐，仅确认其产品定位同为“用户可见任务清单 + 权限/模式控制”，工具本身不碰文件。
  - **DeepSeek Harness**：`@deepseek-ai/dsh-tool-todo`（`docs/tool-catalog.md` 与 `packages/todo/tool-todo/src/index.ts`，https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/docs/tool-catalog.md 、https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/packages/todo/tool-todo/src/index.ts ）：工具名 `todo_write`，session-owned state；schema `todos: [{ content, status: pending|in_progress|completed }]`（additionalProperties false，必填 todos/content/status，无 explanation）；`allowParallelInProgress` 为必填部署配置：true 时描述允许多个 in_progress，false 时描述要求恰好一个且调用中若 `in_progress` 数 >1 则拒绝（`at most one task may be in_progress (got N)`）；执行时 trim content，空串报 `todos[i].content must be a non-empty string`、重复 content 报 duplicate 错误（未要求 content trim 后去重是额外策略）；向 owning agent session 追加 `todo/write` 快照事件（replay 以最后一次为准，`turn/start` 清空投影，turn/end 保留展示），没有 owning session 的非 agent 调用报错；返回 `{ todos, counts: { pending, inProgress, completed } }`，渲染文本 `Updated todo list: X pending, Y in progress, Z completed.`；可选 `reminder` 插件做停滞提醒；`presentCall` 生成通用卡片；不碰文件、无超时。
  - 小结：核心共识是“整表替换、用户可见的任务清单、不碰文件/命令、状态枚举（主流 pending/in_progress/completed，Moros/Grok 额外支持 failed/cancelled 表示失败/取消）、模型每次传完整列表、UI 从事件/参数重放最新列表”。差异：Grok/Codex 在工具内维护状态并输出事件；DeepSeek 写 session 投影并强制 trim/去重/可选单 active；Claude 有 TodoWrite 与 Task 四件套两套体系；Pi 不内置 todo；ZCode 细节未公开。Moros TS 是更薄的“只校验并返回计数摘要”工具，任务卡与停滞提醒由调用参数/事件层完成（最后写入即当前列表）。
- 结论：Moros `todo` 保持 TS 薄契约：`todos` 全量替换数组（允许空数组清列表）、`content` 非空字符串、`status` 四态（含 `failed`）、可选 `item.explanation` 与顶层 `explanation`、`resource=read`、默认非并发安全（排序屏障）、成功后仅返回 `Task list updated (N task[s]).`。不把状态持久化、`todo/write` 事件或 UI 卡片塞进工具本体（Moros 由 `tool.call` 参数重放与后续 UI/循环层实现，保持纯函数/无状态）；不引入 Grok 的 priority/宽松状态兜底、Codex 的 plan 模式禁用、DeepSeek 的 trim/去重/active 计数硬校验（与 Moros TS 契约和 UI 层 trim 防御不同，避免改变既有可接受输入范围）。

**五问结论**

- 是否做复杂了？不复杂。工具本身只有两件事：按 Zod 等价规则校验并规范化参数；统计 `todos.len()` 拼一句成功文案。没有文件 IO、没有命令、没有状态、没有异步等待，也没有新增依赖。
- 有没有更好的实现方案？
  1. 参数解析使用 owned `Map` 逐层 `remove` 取走值（`parse_todo_arguments(arguments: Map)`）：execute 路径零内容拷贝，避免把任务列表字符串再 clone 一遍；`parse_arguments` 通过 clone 一份输入调用同一解析器再按 Zod 输出顺序重建 Map，保持与 write/edit 相同的单一校验源。
  2. 状态用私有 `TodoStatus` 四态枚举承载，`parse_arguments` 转回规范字符串；避免字符串重复匹配和非法状态进入数据结构。`explanation` 用 `Option<String>`，缺失保持缺失、空字符串保留（对齐 Zod optional 语义：`""` 合法，`null` 报类型错）。
  3. 校验顺序与错误文案逐字对齐 Zod：`todos` → 逐元素 `content` → `status` → `explanation` → 顶层 `explanation`；枚举错误统一输出 Zod 的 `Invalid option: expected one of "pending"|"in_progress"|"completed"|"failed"`；嵌套路径用 `todos[0].content:` 等扁平风格（与 edit 一致）。
  4. execute 仅 `parse_todo_arguments(arguments).map_err(ToolError::new)` 后取 `todos.len()` 生成单复数文案 `Task list updated (N task/tasks).`，无任何 I/O；无需 `ToolContext`、无需 `spawn_blocking`/异步锁。
- 能否用最小代码实现？可以。新增 `core/src/tools/builtins/todo.rs`（预计实现约 190 行 + 单测约 130 行），`builtins/mod.rs` 与 `tools/mod.rs` 各加一行导出；无新 Cargo 依赖，不修改 `tool_utils`/`support`。
- 性能是否最好？最坏只是 O(N) 单次遍历校验 N 条任务并移动字符串所有权（execute 零额外拷贝；`parse_arguments` 一次 clone 为契约所需规范化）；无正则、无重复扫描、无 I/O、无锁、无异步调度；成功返回仅做整数与静态字符串格式化。对于纯 UI 任务清单工具已是最小开销。
- 主流 agent harness 是否一致？核心一致：整表替换、用户可见任务列表、不碰文件/命令、状态枚举、每次传完整列表、UI 以最新一次调用/事件为准。差异与取舍：
  - 字段与状态：Moros/pi（无 todo）/Claude 使用 `content/status`；Grok/DeepSeek 也使用 `content/status`，Grok 额外 `priority` + `cancelled`，Codex 用 `plan[{step,status}]` + 顶层 `explanation`。Moros 保留 `content/status/explanation`、四态 `pending/in_progress/completed/failed`、顶层 `explanation`，不新增 priority/step 字段。
  - 空数组：Moros/Codex/Grok/DeepSeek 均允许空数组（Moros 用于清空列表）；Claude TodoWrite 通常也整表替换。保留允许空数组，不加 minItems。
  - 状态数量约束：Codex 提示最多一个 in_progress；Grok 提示一次一个；DeepSeek 可配置强制单 active 并硬拒绝多个；Moros 只在描述/系统提示词要求“保持恰好一个 in_progress”，schema 不做强制（与 TS 契约及 Grok/Codex 一致）。不新增 `allowParallelInProgress` 配置。
  - 运行时内容校验：DeepSeek trim + 禁空 + 去重；Moros TS 仅 `minLength=1`（空白字符串在 schema 层合法，UI `todoCardFromArgs` 在渲染时用 trim 判断并回退为普通工具行）；保持 Moros TS 契约，不在工具里 trim/去重/改状态顺序。
  - 持久化与事件：Grok 写 Resources、Codex 发 `EventMsg::PlanUpdate`、DeepSeek 追加 `todo/write` 投影；Moros TS 工具无状态，UI 任务卡从 `todo` 调用参数重放、agent loop 的未完成项提醒也从 `tool.call(todo)` 参数提取；Rust 工具保持纯函数，不提前引入状态/事件（待在 UI/循环层迁移时实现）。
  - 并发：Moros TS 未声明 `isConcurrencySafe`，默认独占形成排序屏障；保持 `is_concurrency_safe=false`，确保同批多个 todo 调用按顺序落事件、最后一次为准。
  - 工具可用性/权限：Claude 按模型切换 TodoWrite / Task 四件套；ZCode 绑定 Goal/执行模式；Moros 保持单一 `todo` 工具与 `resource=read`（免审批免沙箱），工具面装配与权限仍由后续 harness 层决定。

**设计决策**

- `core/src/tools/builtins/todo.rs`：
  - 常量 `DESCRIPTION`（TS 原文含 em dash）；`pub struct TodoTool;`（`Debug, Clone, Copy, Default`、`new()`）实现 `Tool`：
    - `name = "todo"`、description 原文、`resource = ToolResource::Read`。
    - `parameters()` 与 Zod JSON Schema 逐字且键顺序一致（顶层 `todos`、`explanation`；元素 `content`、`status`、`explanation`；可选项的 `description` 在 `type` 前，`required = ["todos"]`，顶层和元素 `additionalProperties = false`）。
    - `parse_arguments`: `parse_todo_arguments(arguments.clone())?` 后重建规范化 Map（`todos` 元素仅 `content`、`status`、可选 `explanation`；顶层可选 `explanation`；键顺序与 Zod 输出一致）。
    - `paths`、`apply_resolved_paths`、`command`、`is_concurrency_safe` 均保持 `Tool` 默认（无路径、clone 透传、无 command、非并发安全 = false）。
    - `execute`: `parse_todo_arguments(arguments).map_err(ToolError::new)?`，`count = parsed.todos.len()`，返回 `ToolResult::text(format!("Task list updated ({count} task{}).", if count == 1 { "" } else { "s" }))`。
  - `TodoArgs { todos: Vec<TodoItem>, explanation: Option<String> }`、`TodoItem { content: String, status: TodoStatus, explanation: Option<String> }`、`TodoStatus { Pending, InProgress, Completed, Failed }`（`as_str()`）。
  - `parse_todo_arguments(mut arguments: Map<String, Value>) -> Result<TodoArgs, String>`：
    1. `todos = arguments.remove("todos")`：`None` → `todos: Invalid input: expected array, received undefined`；非 `Array` → `todos: Invalid input: expected array, received {type}`；空数组合法。
    2. 遍历 `Value::Array(items)`（`into_iter` 所有权）：
       - 非对象 → `todos[{i}]: Invalid input: expected object, received {type}`；
       - `content`：`Some(String)` 非空通过；空串 → `todos[{i}].content: Too small: expected string to have >=1 characters`；`Some(非字符串)` → `todos[{i}].content: Invalid input: expected string, received {type}`；`None` → `... received undefined`；
       - `status`：`Some(String)` 命中四态之一；其余（含缺失、未知字符串、非字符串/ null）→ `todos[{i}].status: Invalid option: expected one of "pending"|"in_progress"|"completed"|"failed"`；
       - `explanation`：`remove` 后 `Some(String)` → `Some`；`Some(其他)` → `todos[{i}].explanation: Invalid input: expected string, received {type}`；`None` → `None`；
       - 其余未知键随 Map drop 丢弃。
    3. 顶层 `explanation = arguments.remove("explanation")`：`Some(String)` → `Some`；`Some(其他)` → `explanation: Invalid input: expected string, received {type}`；`None` → `None`；其余顶层未知键丢弃。
  - 模块内单测（3 个）：schema 序列化逐字比对；参数规范化（空数组、全状态、省略/保留 explanation、未知键剥离、键顺序）；错误文案全表（缺/错类型 todos、元素非对象、缺/空/错类型 content、缺/错/非字符串 status 统一 Invalid option、item/top-level explanation null/类型错误、多错误按 content → status → explanation → 顶层顺序返回首个）。
- `core/src/tools/builtins/mod.rs`：`pub mod todo;`、`pub use todo::TodoTool;`。
- `core/src/tools/mod.rs`：导出 `TodoTool`。
- 集成测试 `core/tests/tools_todo.rs`（计划 3 个）：
  1. `metadata_matches_ts_tool_contract`：name/description/resource/schema 逐字串比对/paths 为空/默认 apply_resolved_paths 透传/非并发安全/parse_arguments 规范化与错误。
  2. `execute_reports_task_count_with_correct_pluralization`：空数组 → `Task list updated (0 tasks).`；1 条（含 explanation）→ `(1 task).`；2 条（涵盖 pending/in_progress/completed/failed、顶层 explanation）→ `(2 tasks).`；断言 `is_error=false`、`changed_paths` 为空、`paused=false`、`images` 为空；验证不读写磁盘（只用 ToolContext，不影响任何文件）。
  3. `execute_rejects_invalid_arguments_with_zod_messages`：直接 execute 传缺 todos、todos 非数组、元素 null、content 空/类型错、status 非法/缺失/数字、explanation null/类型错，断言精确 `ToolError.message`。
- 暂不实现：todo 状态持久化/`todo/write` 事件/会话投影、UI 任务卡渲染与折叠/耗时、agent-loop 未完成项停滞提醒、Goal/Plan 模式禁用、trim/去重/单 active 硬校验、priority/activeForm 字段、TodoWrite/Task 双体系；这些属于后续 UI/循环/harness 层或另立功能项。

**实现产出（2026-12-19 第四十五条完成）**

- 新增 `core/src/tools/builtins/todo.rs`（375 行：实现 235 行 + 3 个模块内单测 140 行）：
  - `TodoTool` 完整实现 `Tool`：`name = "todo"`、TS 原文描述（含 em dash）、`ToolResource::Read`、`parameters()` 与 Node 22 + Zod 输出的 JSON Schema 逐字且键顺序一致（含可选 `explanation` 的 `description` 在 `type` 前、元素 `additionalProperties=false`、`required=["todos"]` 等）；`parse_arguments` 规范化并剥离未知键（顶层与元素内），键顺序与 Zod 输出一致；`paths` 为空、`apply_resolved_paths` 透传、`is_concurrency_safe` 默认 `false`（排序屏障，避免同批 todo 调用乱序）；`execute` 校验参数后仅按 `todos.len()` 返回 `Task list updated (N task[s]).`，无任何 I/O 或共享状态。
  - `parse_todo_arguments(mut Map)`：owned 逐层 `remove` 取值（execute 路径零字符串拷贝，`parse_arguments` 一次 clone 供规范化）；`todos` 缺失/非数组 → 对应 Zod 文案；空数组合法；元素非对象 → `todos[i]: Invalid input: expected object, received ...`；`content` 缺失/非字符串/空串按 Zod 文案；`status` 用私有四态枚举 `TodoStatus` 承载，缺失/未知字符串/非字符串统一报 `todos[i].status: Invalid option: expected one of "pending"|"in_progress"|"completed"|"failed"`；元素 `explanation` 与顶层 `explanation` 可选但非 null，类型错按 Zod 报错；校验顺序严格 `todos` → 每元素 `content` → `status` → `explanation` → 顶层 `explanation`。
  - 模块内单测 3 个：schema 序列化逐字比对；参数规范化（未知键剥离、空列表、四种状态、optional explanation 存在/缺失/空串、输出键顺序）；错误文案全表及字段顺序（含多错误同时存在时返回首个）。
- 新增 `core/tests/tools_todo.rs`（147 行，3 个集成测试）：
  - `metadata_matches_ts_tool_contract`：name/description/resource/schema 逐字串比对、paths 为空、默认 apply_resolved_paths 透传、非并发安全、parse_arguments 规范化与缺 todos 错误。
  - `execute_reports_task_count_with_correct_pluralization`：空数组 `(0 tasks)`、单条（带 explanation）`(1 task)`、四条（四状态齐全 + 顶层 explanation）`(4 tasks)`；断言 `is_error=false`、`changed_paths` 为空、`paused=false`、`images` 为空。
  - `execute_rejects_invalid_arguments_with_zod_messages`：直接 execute 传缺 todos、todos 非数组、元素 null、content 空/类型错、status 缺失/非法/数字、item explanation null、顶层 explanation 类型错，断言精确 `ToolError.message`。
- 更新 `core/src/tools/builtins/mod.rs`、`core/src/tools/mod.rs` 导出 `TodoTool`。
- 校验结果：`cargo fmt --all` 通过；`cargo clippy --workspace --all-targets -- -D warnings` 无警告；`cargo test --workspace --quiet` 一次全绿。测试总数 473 → **479**（Windows；核心 lib 单测 63 → 66，新增集成测试 3；Unix 下因 grep 的 cfg(unix) 用例为 481）。无新增依赖，未改动 `support`/`tool_utils`。

**踩坑 / 已知差异**

- Zod 的 `z.enum` 对缺失字段、非字符串（number/null 等）和未知字符串统一报 `Invalid option: expected one of ...`（而不是 `Invalid input: expected string, received undefined`）；Rust 解析器按实测结果统一输出该文案，没有按类型分裂。
- `explanation` 是 `.optional()` 但不接受 `null`（Zod optional string 对 null 报 `expected string, received null`）；Rust 同样仅缺省时视为 `None`，显式 `null` 报错；空字符串 `""` 合法并保留，不做 trim（TS 的 `todo-card.ts` 会在渲染时把 trim 后为空的内容视作非法并回退成普通工具行，这属于 UI 层，不在工具 schema 中）。
- 参数错误扁平格式与 edit 一致：嵌套字段用 `todos[0].content:` 前缀，只返回首个错误（Zod 会返回完整 issues 数组的 `.message`）。
- 工具保持无状态/纯函数：不写 `todo/write` 事件、不存内存状态、不做 UI 任务卡解析；TS 架构里当前任务列表来自会话最后一次 `todo` 调用的参数重放，agent-loop 的停滞提醒也从 `tool.call(todo)` 参数读取未完成项，后续迁移 UI/循环层时按该契约接入即可。
- 与 Grok/DeepSeek 的行为差异（有意保留 TS 契约）：不支持 `priority`、不把未知 status 兜底为 pending、不 trim/去重 content、不硬性限制最多一个 `in_progress`、不新增 `allowParallelInProgress` 配置；`content` 只校验非空（UTF-16 长度 >=1，Rust `!is_empty()` 等价）。
- 并发声明保持默认 `false`：虽然工具无副作用，但 TS 未声明 `isConcurrencySafe`，并发执行同批 todo 调用会改变“最后一次调用即当前列表”的语义，因此继续作为排序屏障独占执行。

**下一步**：第四十五条完成。继续下一个内置工具：平台 Shell 工具（原 `packages/core/src/tools/builtins/bash.ts` 及平台适配；Rust 侧预计新增 `core/src/tools/builtins/bash.rs` 或按现有命名对齐平台 shell）。先调研六家 bash/shell 工具的参数、超时/后台/截断/编码/环境/cwd/安全边界（对齐第五问），写五问与设计到本日志后再实现。

---

## 2026-12-19 · 阶段 3：`tools/builtins/bash`（平台 Shell 工具）（原 `packages/core/src/tools/builtins/bash.ts` → `core/src/tools/builtins/bash.rs`）

**调研来源**

- 原 TS 实现 `packages/core/src/tools/builtins/bash.ts`（198 行，已通读）：
  - 导出 `createShellTool(kind: "bash" | "powershell", options)`、`createShellToolForPlatform(options)`、`createShellArguments(shellPath, command, platform)`；`BashToolOptions { shellPath?, platform?, env?, timeoutMs?, now? }`。
  - 工具语义：`name = kind`；描述按 PowerShell/Bash 仅换首词（`Run a PowerShell/Bash command from the workspace root. Use it for git, builds, tests, package managers, and other CLI work; use read, glob, or grep to inspect files and edit or write to change them. Commands require approval and are audited, and run with your user permissions.`）；`resource: "shell"`；`command(args) => asToolArguments(args).command as string`；未声明 `paths`/`applyResolvedPaths`/`isConcurrencySafe`（默认无路径、独占）。
  - Schema（Zod）：`command: z.string().min(1).describe("Command to execute; the workspace root is the working directory.")`；`timeout: z.number().positive().max(86_400).optional().describe("Optional timeout in seconds; defaults to 120.")`；`MAX_OUTPUT_BYTES = 16 * 1024 * 1024`。
  - Node 22 实测 `z.toJSONSchema(BASH_SCHEMA)` 原文：`{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"command":{"type":"string","minLength":1,"description":"Command to execute; the workspace root is the working directory."},"timeout":{"description":"Optional timeout in seconds; defaults to 120.","type":"number","exclusiveMinimum":0,"maximum":86400}},"required":["command"],"additionalProperties":false}`。
  - Node 22 + Zod 错误实测：缺 `command`/非字符串 → `command: Invalid input: expected string, received undefined/number`；空串 → `command: Too small: expected string to have >=1 characters`；`timeout: 0`/`-1` → `timeout: Too small: expected number to be >0`；`86400.5` → `timeout: Too big: expected number to be <=86400`；`0.5` 合法；`"5"`/`null` → `timeout: Invalid input: expected number, received string/null`；未知键剥离；输出键顺序 `command, timeout?`，`timeout: 1` 仍序列化为 `1`（整数不变成浮点）。
  - Shell 解析：`platform = options.platform ?? process.platform`，`env = options.env ?? process.env`，`configured = options.shellPath ?? env.MOROS_SHELL`；`createShellTool(kind)` 仅在 `configured` 与 `kind` 同类型时采用它，否则 `defaultShellFor(kind, platform, env)`；`createShellToolForPlatform` 在 `configured` 存在时由 `configured` 决定工具类型，否则 Windows 用 `powershell`、其他平台用 `bash`。`shellKind`：路径文件名匹配 `/(?:^|[\\/])(?:pwsh|powershell)(?:\.exe)?$/i` → `powershell`，其余一律 `bash`（cmd 也归 bash 类型）。`defaultShellFor`：powershell → Windows `powershell.exe` / 其他 `pwsh`；bash → Windows `bash` / 其他 `env.SHELL ?? "/bin/sh"`。
  - 参数构造 `createShellArguments`：Windows + PowerShell → `["-NoLogo","-NoProfile","-NonInteractive","-Command","[Console]::OutputEncoding = [Text.Encoding]::UTF8; {command}"]`（修 Windows PowerShell 5.1 管道按 OEM 代码页输出中文乱码，审批卡仍显示原命令）；Windows + cmd 文件名 → `["/d","/s","/c",command]`；Windows 其他 → `["--noprofile","-lc",command]`；非 Windows → `["-lc",command]`。
  - 执行 `executeCommand`：先检查 `context.signal?.aborted` → `AbortError("Shell execution aborted")`；`roots = context.roots ?? [projectRoot]`，调用 `resolveSandboxPath(roots, projectRoot, { allowMissingLeaf: true })` 校验主根仍在工作区根内；再 `access(projectRoot, F_OK)`；超时 `args.timeout === undefined ? (options.timeoutMs ?? 120_000) : args.timeout * 1000`；`spawn(shellPath, shellArgs, { cwd: projectRoot, env: options.env ?? process.env, stdio: ["ignore","pipe","pipe"], windowsHide: true, detached: platform !== "win32" })`。
  - 输出/终止：stdout/stderr 合流经同一个 `StringDecoder("utf8")`（跨 chunk 保留半个 UTF-8 字符）；总输出按字节计数，超过 16 MiB 的部分丢弃并置 `outputTruncated`，结果尾部追加 ` output-truncated`；有 `context.writeOutput` 时先暂停两条流，把 `writeOutput(decoded)` 串到 `pendingWrite` 队列，成功后再恢复（保证顺序且不并发写）；写回调 reject 记 `outputError` 并终止进程树；超时置 `timedOut=true` 并 `terminateProcessTree`；`AbortSignal` 触发同样终止；`terminateProcessTree`：Windows `taskkill /pid <pid> /T /F`（spawn 失败回退 `child.kill()`），POSIX 先 `process.kill(-pid, SIGKILL)` 进程组、失败再杀子进程；`waitForChild` 等 `close`（进程退出且 stdio 关闭，`code ?? 1`）；结束后 `await pendingWrite`、若 `outputError` 抛出、若 `signal.aborted` 抛 `AbortError`、`decoder.end()` 的尾块也写入 `writeOutput`；返回 `{ content: "${timedOut ? "timeout" : "exit=" + exitCode} duration=${durationMs}ms${truncated ? " output-truncated" : ""}", isError: timedOut || exitCode !== 0 }`。
- 主流 agent harness 调研（六家）：
  - **Grok Build（OpenCode `bash` 工具）**：`crates/codegen/xai-grok-tools/src/implementations/opencode/bash/mod.rs`（https://raw.githubusercontent.com/xai-org/grok-build/master/crates/codegen/xai-grok-tools/src/implementations/opencode/bash/mod.rs ，已通读）：`BashInput { command, timeout: Option<u64>（毫秒）, workdir?, description }`；每次调用在全新 shell 里执行（工作目录/环境变量不持久化）；默认超时 120 秒、最大 600 秒（clamp）；委托共享 `TerminalBackend` 管理进程/输出流/后台任务/输出文件落盘截断；只读/写/搜文件优先专用工具，shell 用于 git/npm/docker 等终端操作；有执行完成/失败/超时通知（供 UI）。
  - **pi agent**：`packages/coding-agent/src/core/tools/bash.ts` 与 `packages/coding-agent/src/utils/shell.ts`（https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/core/tools/bash.ts 、https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/src/utils/shell.ts ，均已读）：schema `{ command: string, timeout?: number 秒 }`（无默认超时，超时上限 2_147_483_647ms）；每次独立进程，stdout/stderr 合流；`detached: platform !== "win32"`、`windowsHide: true`；中止/超时用 `killProcessTree(pid)` 杀进程组（macOS 先 SIGSTOP 再 SIGKILL 降低竞态）；超时后抛 `timeout:<seconds>`（保留 shell 已退出但后台进程仍占用管道的事实），被信号杀按 `128 + signal` 退出码（无则 1）；输出截断为尾部 2000 行/50KB 并落盘完整输出路径；另有 PowerShell 工具与自定义 shell 解析（Windows 优先 Git Bash / `where` / `pwsh.exe`，Git Bash 大于 8KB 命令改走环境变量传输避免 Cygwin 截断）；输出经 `OutputAccumulator` 记录并可节流刷新 UI。
  - **Codex**：`codex-rs/core/src/tools/handlers/shell_spec.rs`（https://raw.githubusercontent.com/openai/codex/main/codex-rs/core/src/tools/handlers/shell_spec.rs ，已读）：当前 `exec_command` 统一执行工具，参数 `cmd`、`workdir?`、`shell?`、`login?`、`tty?`、`yield_time_ms?`（默认 10000ms，Windows 有效范围 10000–30000ms）、`max_output_tokens?`（默认 10000）、可选 `environment_id` 与审批参数（`sandbox_permissions: use_default | with_additional_permissions | require_escalated`、`justification`、`prefix_rule`、`additional_permissions`）；返回 chunk_id / wall_time_seconds / exit_code / session_id / original_token_count / output；未在 yield 时间结束的进程保留 session，由 `write_stdin` 续写/轮询；另有 Windows 专用安全指引（不要跨 shell 组合删除路径、递归删除前验证绝对路径）。总体是“PTY/统一 exec 会话 + 审批/sandbox 策略 + 输出 token 预算”，不再是每次等完的简单命令。
  - **Claude Code**：官方 Tools reference（https://code.claude.com/docs/en/tools-reference#bash-tool-behavior ）：Bash/PowerShell 每条命令独立进程，环境变量不持久，`cd` 仅在特定条件下延续；默认超时 2 分钟、请求上限默认 10 分钟（`BASH_DEFAULT_TIMEOUT_MS` / `BASH_MAX_TIMEOUT_MS` 可调）；输出实时写入工作文件，超过 5GB 杀进程，返回时内联读取约 30,000 字符（失败约 10,000），超出给出会话目录文件路径 + 2,000 字符预览；大输出/失败有不同 head-tail 策略；支持 `run_in_background: true` 后台任务与后台时间上限（30 分钟默认、2 小时最大），前台超时可自动转后台（`sleep` 开头除外）；`grep/rg/find/diff/test` 等退出码 1 视作正常；权限/沙箱/hooks 由外层控制。
  - **ZCode**：官方 Safety Confirmation / Hooks / Agents 文档（https://zcode.z.ai/en/docs/safety-confirm 、https://zcode.z.ai/en/docs/hooks 、https://zcode.z.ai/en/docs/agents ）：命令、文件变更、网络调用在执行前进入任务 UI/审批，提供 Ask before changes（默认确认文件改动与命令）、Autonomous（仅风险操作询问）、Full access（确认风险后免逐次确认）与 Plan 模式；PreToolUse/PostToolUse/PermissionRequest 等 hooks 可 allow/deny/ask 并通过 `updatedInput` 按 schema 重新校验替换输入，hooks 支持 Process（argv 直启）与 Shell 命令（可选 shell/后台）两种 runner，超时默认 60 秒；官方文档站与 GitHub 未定位到公开的内置 Bash 工具实现源码或精确 schema（本节参数/权限结论来自官方文档，非源码）；从文档看其把命令执行作为高风险动作交给权限模式与 hooks 管控，并展示/审计命令。
  - **DeepSeek Harness**：`docs/tool-catalog.md`（https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/docs/tool-catalog.md ）：`@deepseek-ai/dsh-tool-bash` 的 `bash` 工具“每条命令在全新 bash 进程执行并返回 stdout/stderr，用 workdir 代替 cd”；schema `{ description（必填，5–10 词，UI 展示，字段顺序在 command 前）, command（必填）, timeoutMs?（执行器应用默认与上限；到期后转后台 job 而不是杀死）, workdir?, run_in_background? }`；另有 `pwsh` 工具（Windows PowerShell，语义镜像 bash）与持久化 `bash`/`pwsh` 变体（PTY 保留状态）；长输出截断尾部并报告完整输出文件路径；命令可能运行在文件 sandbox 下，被拒绝输出 `[sandbox: file access denied under <mode> mode]` 并提示不要换路重试；支持 `sandbox_permissions`（workspace-write / danger-full-access + justification）与 `DSH_*` 环境变量。
  - 小结：六家共性——都是“每次调用独立 shell 进程 / 工作目录为会话工作区 / 捕获 stdout+stderr / 有超时与进程树终止 / 输出超限截断并保留可回读路径 / 命令作为高风险动作需审批或 sandbox/hook 门控”。差异在增强形态：Grok/Pi/Claude/DeepSeek 更厚（后台 job、PTY/session、持久 shell、尾部截断+落盘、输出节流 UI、PTY 交互、权限配置参数、平台多 shell 自动探测与 Git Bash 环境变量传输）；Codex 以统一 exec 会话 + token 预算 + 审批参数为核心；Claude 将输出流式写工作文件并支持自动转后台；ZCode 重点在权限模式/hooks 与命令审计。Moros TS 是最薄的一层：只负责平台 shell 解析、固定工作目录、超时/中止杀进程树、16MiB 输出上限、UTF-8 流式解码与写回 `writeOutput`，审批/审计/输出落盘/后台任务分别交给后续 pipeline/OutputCollector/background_task 工具。
- 结论：Moros 平台 Shell 工具保持 TS 薄契约，同时吸收主流正确做法：每次全新 shell、cwd=projectRoot、Windows 默认 PowerShell / 其他默认 Bash（`MOROS_SHELL` 或显式 `shellPath` 覆盖并决定工具类型）、默认 120 秒超时且参数为秒（>0、<=86400）、非零退出或超时置 `isError`、超时/中止杀整棵进程树、stdout/stderr 合流串行流式写 `writeOutput`、16MiB 上限与 ` output-truncated` 标记、Windows PowerShell 输出编码 UTF-8、PowerShell/cmd/Git-Bash 参数分支。不引入 PTY、持久 shell、后台 job、输出落盘路径、`workdir`/`run_in_background`/`description` 参数、终端大小等扩展（这些在主流属于独立工具/执行器或后续阶段；Moros TS 对应能力由后续 background_task/OutputCollector/pipeline 承担）；也不改 `createShellArguments` 为 Pi 的 Windows Git Bash 环境变量传输（保持 TS 参数契约与默认 PowerShell 行为，记入已知差异，后续若需支持超长 Git Bash 命令可单独评估）。

**五问结论**

- 是否做复杂了？不复杂。核心就是：Zod 等价参数校验与 shell 解析 → 校验 projectRoot 仍在 roots 沙箱内并存在 → `tokio::process` 启动 shell → 两个读任务把 stdout/stderr 分块送入通道 → 主循环做 16MiB 限额、流式 UTF-8 解码、串行写 `write_output`、等待退出、超时与取消时杀进程树 → 收尾 flush 并返回一行状态。没有新增依赖，没有自造 PTY/持久会话/后台 job/输出落盘；只增加一个小型流式 UTF-8 解码器、一个限额计数器和跨平台进程树终止函数（均为私有）。
- 有没有更好的实现方案？
  1. 并发读 stdout/stderr，但由主循环单点按到达顺序处理并写入同一个 `write_output`：等价 TS 的“同一个 StringDecoder + pendingWrite 串行队列”，避免两条流并发调用 `write_output` 造成乱序/重入；同时不需要在 select 分支里嵌套 await 写回调。
  2. 写回调放进独立 writer 任务，用无界 `mpsc::unbounded_channel<String>` 承接已解码块：主循环永不因慢 UI/collector 阻塞，超时和取消仍能按时触发；内存上界由 16MiB 输出上限兜底（超限即丢且不再解码）；结束统一 `drop(tx) + await(writer)` 保证所有块写完再返回（对应 TS `await pendingWrite`）。没有 `write_output` 时完全跳过解码与 writer 任务，零多余分配。
  3. 流式 UTF-8 解码器自己写约 40 行：`std::str::from_utf8` 逐块判断，完整块直接拷贝，遇到 `error_len() == None`（块尾半个字符）把尾部 ≤3 字节留到下一块；非法字节按 Rust `from_utf8_lossy` 语义各输出 U+FFFD（Node 实测 `FF FF` 也是两个 ``），结束时对遗留不完整序列输出一个 ``（与 Node `StringDecoder.end()` 实测一致）。不新增 encoding 依赖。
  4. 进程树终止按宿主 OS 编译分支：Windows 用 `taskkill /PID <pid> /T /F`（`CREATE_NO_WINDOW` 避免弹黑窗），spawn 失败回退子进程 `start_kill`；Unix 用子进程独立进程组（`process_group(0)`）后 `kill(-pid, SIGKILL)`，失败再 `kill(pid, SIGKILL)` 并兜底 `start_kill`。子进程由 waiter 任务 `child.wait()` 并把结果经 oneshot 送回，主循环用 `tokio::select!` 同时处理输出块/退出/超时/取消，避免借用冲突。
  5. 沙箱校验只做本工具需要的 `projectRoot` 校验（原 TS 调用 `resolveSandboxPath(roots, projectRoot, allowMissingLeaf)`）：按 roots 逐个做绝对化、Windows UNC/跨盘符与受保护段（`.git`/`.moros`）预检，再 `tokio::fs::canonicalize` 检查符号链接后仍位于 root 内，错误文案沿用 TS 原文；完整 `harness/path-sandbox` 模块留给阶段 3/阶段 4 迁移，不在此处展开全量路径 API。
  6. 输出限额按字节计数（与 TS buffer 长度一致），不按字符；超限后直接丢弃剩余块并停止解码；`output_truncated` 只在溢出时出现，恰好 16MiB 不标记。
  7. Windows 启动加 `CREATE_NO_WINDOW`（对应 Node `windowsHide: true`）；Unix 仅在 `platform != "win32"` 时 `process_group(0)`（对应 TS `detached`）。
- 能否用最小代码实现？可以。新增 `core/src/tools/builtins/bash.rs`（预计实现约 450 行 + 模块内单测约 150 行），`builtins/mod.rs` 与 `tools/mod.rs` 各加导出；新增集成测试 `core/tests/tools_bash.rs`；无新 Cargo 依赖（`tokio` 已带 `process`/`io-util`/`time`/`macros`/`sync`、`tokio-util` 已有 `CancellationToken`）。
- 性能是否最好？启动一次 shell 进程；两条管道各一个 64KB 缓冲的异步读任务；合法 UTF-8 块一次 `to_owned` 交给 writer，无正则、无 JSON 二次解析；主循环不在 I/O 上阻塞，超时/取消尽快生效；达到 16MiB 后丢弃后续块且不再解码；没有 `write_output` 时零解码零克隆；`createShellArguments` 手写文件名后缀判断（不编译正则）；shell 路径与参数解析只在构造工具时做一次。
- 主流 agent harness 是否一致？核心一致：每次独立 shell 进程、cwd=工作区根、stdout/stderr 合流、超时/取消杀进程树、非零退出/超时报告失败、输出超限有截断标记、命令文本暴露给 `command` 钩子供风险分级/审批。差异与取舍（独立判断）：
  - 平台与参数命名：Moros 保持 TS 的 `bash`/`powershell` 二选一工具名、`{command, timeout(秒)}`、无 `description`/`workdir`/`run_in_background`；Grok/DeepSeek 有 `description`/`workdir`/毫秒超时，Codex 用 `cmd`+`workdir`+`yield_time_ms`，Pi 秒超时无默认值。Moros 的秒与默认 120 秒接近 Grok/Claude，且审批卡/UI 已有独立命令字段，不为对齐改工具契约。
  - 超时后行为：Claude/DeepSeek 超时转后台继续跑（Codex 用 yield session 语义），Pi/Grok/Moros 超时终止；Moros 保持“超时即杀进程树并返回 `timeout ...`”，后台长任务由后续专用 background_task 工具承担，避免一个工具两套生命周期。
  - 输出：Moros 工具内 16MiB 上限 + 流式写 `writeOutput`（由后续 OutputCollector 负责落盘/回读/截断）；Pi/Claude/DeepSeek 在工具/执行器内直接尾截断并写完整输出文件；Grok 经 TerminalBackend 输出文件。Moros 保持管线分层，不在本工具落盘。
  - 进程树终止：对齐 Pi（macOS 先 SIGSTOP 的细节只影响极端竞态，暂不引入额外平台分支；Moros 先整组 SIGKILL，失败再单进程，再兜底 `start_kill`）与 Grok 的终端后端思路；Windows 用 `taskkill /T /F` 对齐 TS/Pi。
  - 编码：Windows PowerShell 前置 `[Console]::OutputEncoding = UTF8` 是 Moros/pi 都需要的实际修复（Windows PowerShell 5.1 管道默认 OEM 代码页），保留；Pi 的 Git Bash 环境变量传输用于规避 >8KB 命令行截断，但会改变 `createShellArguments` 公开契约且 Moros 默认走 PowerShell，本步不改，记录为已知差异。
  - 后台/PTY/持久状态：Codex/Claude/DeepSeek 提供会话/后台能力，Pi/Grok 也支持后台任务；Moros TS 明确每次独立进程且工具只管前台命令，后续 `background-task` 工具单独迁移时再对齐。
  - 安全/审批：Moros 工具只做 projectRoot 根内校验并声明 `resource=shell` + `command`，审批/deny list/audit 由后续 harness pipeline 与 risk 模块负责（与 TS 分层一致，Grok/Claude/ZCode 的沙箱或 hooks 在更外层）。

**设计决策**

- `core/src/tools/builtins/bash.rs`：
  - 常量：`DEFAULT_TIMEOUT_MS = 120_000`、`MAX_OUTPUT_BYTES = 16 * 1024 * 1024`、`BASH_DESCRIPTION`、`POWERSHELL_DESCRIPTION`；`MAX_TIMEOUT_SECONDS = 86_400.0`。
  - `pub enum ShellKind { Bash, PowerShell }`（`Debug, Clone, Copy, PartialEq, Eq`，`as_str()` 返回 `"bash"`/`"powershell"`）；`pub struct ShellToolOptions { shell_path: Option<String>, platform: Option<String>, env: Option<HashMap<String, String>>, timeout_ms: Option<u64> }`（`Debug, Clone, Default`）。
  - `pub struct ShellTool`（`Debug, Clone`）字段：`kind`, `shell_path`, `platform`, `env`, `timeout_ms`；`ShellTool::new(kind, options)`（按 TS `createShellTool` 规则解析 shellPath）、`ShellTool::for_platform(options)`（按 `configured = shell_path ?? env.MOROS_SHELL` 是否存在决定 kind，否则 Windows→PowerShell、其他→Bash，再调 `new`）、`impl Default` 调 `for_platform(Default::default())`。
  - 公开自由函数 `pub fn create_shell_arguments(shell_path: &str, command: &str, platform: &str) -> Vec<String>`，逐字实现 PowerShell（含 UTF-8 编码前缀）/cmd/Windows 其他/Unix 四分支；私有 `is_powershell`/`is_cmd`（按文件名忽略 ASCII 大小写匹配，替代正则）、`shell_kind`、`default_shell_for`、`default_platform`、`env_value`。
  - `impl Tool for ShellTool`：`name = kind.as_str()`、`description` 按 kind、`parameters()` 与 Zod JSON Schema 逐字且键顺序一致（timeout 的 `description` 在 `type` 前）、`resource = ToolResource::Shell`、`command(args)` 取字符串 `command` 克隆返回、`parse_arguments` 校验并规范化（只保留 `command` 与可选 `timeout`，保留原数字值以免 `1` 变 `1.0`）、默认 `paths` 空 / `apply_resolved_paths` 透传 / `is_concurrency_safe = false`、`execute` 用 owned Map 解析后执行。
  - 参数解析 `parse_shell_arguments(mut Map) -> Result<ShellArgs, String>`：`command`（缺失/非字符串/空串）→ `timeout`（可选；非 number 类型错；`<= 0` Too small；`> 86400` Too big），错误文案逐字对齐 Zod 实测；`ShellArgs { command: String, timeout_seconds: Option<f64>, timeout_value: Option<Value> }`。
  - 输出处理：`struct OutputBudget { consumed: usize, truncated: bool }`，`accept<'a>(&mut self, chunk: &'a [u8]) -> &'a [u8]` 实现 16MiB 限额；`#[derive(Default)] struct Utf8StreamDecoder { pending: Vec<u8> }` 的 `write(&[u8]) -> String` / `end() -> String`（流式解码，未完整尾字节保留，结束时输出 U+FFFD）。
  - 执行流程 `execute_command`：
    1. 参数解析（owned）；若 `context.signal` 已取消 → `ToolError("Shell execution aborted")`。
    2. `validate_project_root(context).await`：roots 逐个 `validate_against_root`（绝对化 → Windows UNC/跨盘符预检 → 词法包含 + `.git`/`.moros` 保护 → canonicalize 双重包含/保护），错误文案 `No workspace roots configured` / `UNC paths and cross-drive paths are not allowed` / `Path escapes the project root` / `Access to protected project metadata is not allowed`；随后 `tokio::fs::metadata(&context.project_root).await?`（对应 `access(F_OK)`）。
    3. 计算超时 `Duration`：参数 `timeout` 秒（`Duration::from_secs_f64`）否则 `options.timeout_ms ?? 120_000` ms；生成 shell args；构建 `tokio::process::Command`（`stdin(null)`/`stdout(piped)`/`stderr(piped)`、`current_dir(project_root)`、Windows `creation_flags(CREATE_NO_WINDOW)`、Unix 且 platform != win32 时 `process_group(0)`、`env` Some 时 `env_clear()+envs`，None 继承）。
    4. `spawn()`；取 stdout/stderr 与 pid；两个 `pump_reader` 任务（64KB buffer）向 `mpsc::channel(32)` 送 `Vec<u8>`；waiter 任务在 `child.wait()` 与 fallback kill oneshot 间 select，把 `io::Result<ExitStatus>` 经 oneshot 送回；`terminate_process_tree(pid, &mut kill_tx)` 私有多平台函数（Windows `taskkill /PID <pid> /T /F` + `CREATE_NO_WINDOW`，经 `.status()` 等其退出避免僵尸进程；Unix 因 crate 禁止 unsafe，改调外部 `kill -s KILL -- -<pid>` 杀进程组，失败再 `kill -s KILL -- <pid>`，仍失败或 spawn 失败则 fallback `start_kill`）。
    5. 若有 `context.write_output`：clone 回调，启动 writer 任务（`while let Some(chunk) = rx.recv().await { write_output.write(chunk).await; }`），主循环把非空解码块 `send` 给它；否则不启动 writer、不解码。
    6. 主循环 `tokio::select!` 处理：`rx.recv()`（accept 限额 → 解码 → 送 writer；`None` 标 `output_closed`）、`exit_rx`、`sleep_until(deadline)`（`timed_out = true` + 杀树）、`signal.cancelled()`（`aborted = true` + 杀树）；直到 `exit_status.is_some() && output_closed`。
    7. 收尾：若 loop 返回 `aborted` 或 token 已取消，不写 final chunk，drop writer tx 并等待 writer 排空后返回 `Err("Shell execution aborted")`；否则 `decoder.end()` 非空则送 writer，drop tx、`await` writer 句柄；取 `exit_status`（wait 错误则 `Err`）、`exit_code = status.code().unwrap_or(1)`、`duration_ms = started_at.elapsed().as_millis()`、`status = timed_out ? "timeout" : format!("exit={exit_code}")`、内容追加可选 ` output-truncated`；返回 `ToolResult { content, is_error: timed_out || exit_code != 0, ..Default }`。
  - 模块内单测（计划 4 个）：schema 与 Zod 原文逐字一致 + `create_shell_arguments` 四平台分支/文件名大小写/pwsh/ cmd/win32 其他/Unix；参数规范化（默认、未知键、数字保留、全量错误文案与顺序）；shell 解析（`MOROS_SHELL`/`shellPath`/类型不匹配回退/默认值/pwsh 探测）；`Utf8StreamDecoder`（跨块中文、非法字节、尾块 flush）与 `OutputBudget`（恰好上限、部分接收、超限丢弃）。
- `core/src/tools/builtins/mod.rs`：新增 `pub mod bash;`、`pub use bash::{ShellKind, ShellTool, ShellToolOptions, create_shell_arguments};`（或仅导出 `ShellKind`/`ShellTool`/`ShellToolOptions`，`create_shell_arguments` 从模块可取；按现有风格在 `builtins` 导出类型，`tools` 导出 `ShellTool` 与 `ShellKind`/`ShellToolOptions` 方便后续装配）。
- 集成测试 `core/tests/tools_bash.rs`（计划 8 个左右）：元数据/契约（name/description/resource/schema/command/parse_arguments/非并发安全）；stdout+stderr+中文+工作目录（marker 文件）+ duration 格式；非零退出 `exit=3` + `is_error`；超时 `timeout` + `is_error` 且快速返回；取消（预先取消 + 运行中取消）返回 `Shell execution aborted`；自定义环境变量传给子进程；沙箱校验（根外 `Path escapes the project root`、`.git` 受保护、缺失目录报错、多根命中第二根可执行）；缺失 shell 与非法参数在 spawn 前报错。
- 暂不实现：PTY/持久 shell、后台 job/`run_in_background`、`workdir`/`description` 参数、输出落盘回读路径与 UI 输出节流（后续 OutputCollector/background_task/pipeline）、Git Bash 环境变量传输、`options.now` 注入时钟（测试断言 duration 格式即可）；这些均记录在五问与差异中。

**实现产出（2026-12-19 第四十六条完成）**

- 新增 `core/src/tools/builtins/bash.rs`（1010 行：实现 764 行 + 4 个模块内单测 246 行）：
  - 导出 `ShellKind { Bash, PowerShell }`、`ShellToolOptions { shell_path, platform, env, timeout_ms }`、`ShellTool`、`create_shell_arguments(shell_path, command, platform)`；`ShellTool::new(kind, options)` 按 TS `createShellTool` 规则解析 shellPath（`shell_path ?? env.MOROS_SHELL` 仅同类型采用，否则按平台默认：Windows PowerShell `powershell.exe` / 其他 `pwsh`，Bash Windows `bash` / 其他 `env.SHELL ?? /bin/sh`）；`ShellTool::for_platform(options)` 由配置路径决定工具类型或按平台默认，`Default` 走当前平台；`is_powershell`/`is_cmd` 用文件名忽略 ASCII 大小写匹配（不引入正则）。
  - `impl Tool for ShellTool`：`name` 为 `bash`/`powershell`、描述为 TS 原文（仅首词区分）、`resource = ToolResource::Shell`、`parameters()` 与 Zod JSON Schema 逐字且键顺序一致（timeout 的 `description` 在 `type` 前，`additionalProperties=false`）、`command(args)` 返回字符串命令、`parse_arguments` 规范化并剥离未知键（保留 timeout 原始 JSON 数字，`1` 不变 `1.0`）、默认无路径/透传解析路径/非并发安全、`execute` owned Map 解析后执行。
  - `parse_shell_arguments`：错误文案逐字对齐 Zod 实测（command 缺失/类型/空串，timeout 非数字类型、`<=0` Too small、`>86400` Too big）；支持小数秒（测试用 0.3 秒）。
  - 执行：初始/校验后/收尾前检查 `CancellationToken`，取消返回 `Shell execution aborted`；`validate_project_root` 逐 root 校验（绝对化、Windows UNC/跨盘符、词法包含与 `.git`/`.moros` 保护、canonicalize 双重校验），随后 `tokio::fs::metadata` 对应 TS `access(F_OK)`；`tokio::process::Command` 启动 shell（`stdin=null`、`stdout/stderr=piped`、cwd=project_root、Windows `CREATE_NO_WINDOW`、Unix 且非 win32 时 `process_group(0)`、options.env 存在时 `env_clear+envs`、否则继承）；创建 shell 参数时按 PowerShell（含 `[Console]::OutputEncoding = [Text.Encoding]::UTF8;` 前缀）/cmd/Windows 其他/Unix 四分支。
  - 流式与并发：两个 64KB `pump_reader` 任务把 stdout/stderr 合流送入 `mpsc::channel(32)`；主循环 `tokio::select!` 同时处理输出块、退出结果、`sleep_until` 超时与取消 token；超时/取消调用 `terminate_process_tree` 杀进程树（Windows taskkill `/T /F` + `CREATE_NO_WINDOW` 并等待退出；Unix 外部 `kill -s KILL -- -<pid>` 杀进程组，失败再杀单进程，兜底 waiter 任务 `start_kill`）；退出由 waiter 任务 `child.wait()` 经 oneshot 送回。
  - 输出：`OutputBudget` 按总字节 16MiB 限额（恰好 16MiB 不标截断，超出丢弃并置截断标记，结果追加 ` output-truncated`）；`Utf8StreamDecoder` 流式解码（跨块保留不完整 UTF-8 尾字节，非法字节输出 U+FFFD，结束 flush 尾块，行为用 Node `StringDecoder` 实测对照）；有 `context.write_output` 时启动独立 writer 任务串行消费 `unbounded_channel<String>` 并 `await` 回调（主循环不被慢回调阻塞，收尾 drop tx + await 排空保证写完再返回）；无 `write_output` 时跳过解码与 writer。
  - 结果：退出码 `status.code().unwrap_or(1)`、`duration_ms = elapsed().as_millis()`、状态 `timeout` 或 `exit=<code>`、超限追加 ` output-truncated`，`is_error = timed_out || exit_code != 0`；无 `changed_paths/images/paused`。
  - 模块内单测 4 个：schema 与 Zod 原文逐字比对 + PowerShell/pwsh/cmd/Windows Git Bash/Unix 四类参数及大小写；参数规范化（默认、未知键、数字保留）与 Zod 错误全表（含多错时 command 优先）；shell 类型解析（同类型采用、类型不匹配回退默认、`MOROS_SHELL`、平台默认、缺 SHELL 回退 `/bin/sh`）；`Utf8StreamDecoder` 跨块中文/非法字节/尾块 flush 与 `OutputBudget` 恰好上限/部分接收/超限丢弃。
- 新增 `core/tests/tools_bash.rs`（435 行，9 个集成测试，Windows 全部通过）：
  - `metadata_matches_ts_tool_contract`：name/description/resource/schema 逐字、paths 空、非并发安全、command 提取、apply_resolved_paths 透传、parse_arguments 规范化与缺 command 错误。
  - `platform_and_shell_path_resolution_matches_ts_rules`：`MOROS_SHELL` 配 Git Bash / pwsh 决定工具名、win32/linux 默认、`create_shell_arguments` 各分支。
  - `streams_combined_output_in_workspace_root`：真实 PowerShell 执行输出 stdout/stderr/中文、marker 文件验证 cwd=workspace root、`write_output` 回调收集完整、`exit=0 duration=<N>ms` 且无截断标记。
  - `reports_nonzero_exit_and_streams_before_it`：`exit 3` 前输出仍流式收集，结果 `exit=3` 且 `is_error=true`。
  - `timeout_kills_command_and_reports_timeout`：0.3 秒超时杀 `Start-Sleep 10`，结果 `timeout duration=...ms`、`is_error=true`、5 秒内返回（实测约 0.3 秒）。
  - `cancellation_aborts_pre_cancelled_and_running_commands`：预先取消直接报错不启动；运行 150ms 后取消，杀进程并返回 `Shell execution aborted`（5 秒内）。
  - `passes_configured_environment_to_child`：options.env 覆盖进程环境并把自定义变量传给子进程。
  - `validates_project_root_against_workspace_roots`：根外报 `Path escapes the project root`、`.git` 报 `Access to protected project metadata is not allowed`、缺失主根报错、多根命中第二个 root 可正常执行。
  - `rejects_invalid_arguments_and_missing_shell`：execute 直接传非法参数在 spawn 前按 Zod 文案报错；缺失 shell 路径返回 spawn 错误。
- 更新 `core/src/tools/builtins/mod.rs`、`core/src/tools/mod.rs` 导出 `ShellKind`/`ShellTool`/`ShellToolOptions`/`create_shell_arguments`。
- 校验结果：`cargo fmt --all` 通过；`cargo clippy --workspace --all-targets -- -D warnings` 无警告；`cargo test --workspace --quiet` 全绿。测试总数 479 → **492**（Windows；核心 lib 单测 66 → 70，新增集成测试 9；Unix 下因 grep 的 cfg(unix) 用例为 494）。无新增依赖，`Cargo.toml` 未改动。

**踩坑 / 已知差异**

- crate 根有 `#![forbid(unsafe_code)]`：Unix 进程组终止不能直接 `extern "C" kill`，改为调用系统 `kill` 工具（`kill -s KILL -- -<pid>`，失败再 `kill -s KILL -- <pid>`，再失败发 oneshot 让 waiter 任务 `start_kill`）；仅在超时/取消路径执行（`.status()` 短暂阻塞当前任务等待 kill 命令退出），正常路径无额外进程。Windows 的 `taskkill` 同样用 `.status()` 等待退出，避免产生僵尸进程（`clippy::zombie_processes`）。
- Rust `WriteOutput` 回调返回 `()` 不会失败，TS 的 `outputError`/写回调 reject 分支在 Rust 无对应；writer 任务若 panic，`JoinHandle` 错误按忽略处理（只影响输出写入，不影响工具状态结果）；输出块经无界通道交给 writer，队列内存上界由 16MiB 接受字节兜底（非法字节替换 U+FFFD 时字符串会略膨胀），换来慢回调不阻塞超时/取消。
- 沙箱校验只覆盖 Shell 工具需要的 projectRoot：projectRoot 缺失时 `canonicalize(target)` 直接报 IO 错误（TS `allowMissingLeaf` 会先通过沙箱再由 `access` 报 ENOENT），两者都拒绝但错误文本不同；完整 `harness/path-sandbox` 待后续迁移。
- 未采用 Pi 的 Windows Git Bash 环境变量命令传输（规避 >8KB 命令被 Cygwin 截断）：保持 TS `createShellArguments` 输出 `["--noprofile","-lc",command]` 契约与默认 PowerShell 行为；若后续配置 Git Bash 执行超长命令需另评估。
- 未引入 `options.now` 计时注入、`workdir`/`description`/`run_in_background`/PTY/持久 shell/输出落盘回读；`duration` 用 `Instant` 整数毫秒，测试只断言格式与合理范围。
- 本机只在 Windows 实跑；Unix 分支（`process_group(0)` + 外部 `kill`、`/bin/sh -lc`）由 CI Linux 覆盖，逻辑与 TS/Pi 行为对齐但尚未在本机执行验证。

**下一步**：第四十六条完成。继续下一个内置工具：`web_fetch`（原 `packages/core/src/tools/builtins/web-fetch.ts` → `core/src/tools/builtins/web_fetch.rs`）：先调研六家 web fetch 的参数、超时/重定向/大小上限/内容类型/HTML→Markdown/私网地址与安全边界（对齐五问），写五问与设计到本日志后再实现。