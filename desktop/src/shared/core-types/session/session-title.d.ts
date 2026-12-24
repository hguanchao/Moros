/**
 * 会话显示标题的派生规则。
 *
 * 标题不单独落盘，唯一来源是 `stream.jsonl`：`session.created.title` 只是默认值或显式
 * 命名，显示标题按优先级从事件流派生——显式命名 → 首条用户输入首行 → 未命名兜底。
 */
/** `SessionManager.create()` 未显式传 title 时写入的历史默认值，等价于「未命名」。 */
export declare const DEFAULT_SESSION_TITLE = "New session";
/** 标题取首行并截到这个码位数，中文与 emoji 不会被从中间劈开。 */
export declare const SESSION_TITLE_LIMIT = 60;
/** 控制字符会弄乱 TUI 面板，统一换成空格并去掉首尾空白。 */
export declare function sanitizeSessionTitle(text: string): string;
/** 取第一行并截到上限，超出补省略号；按码位而不是 UTF-16 单元计算。 */
export declare function firstLine(text: string, limit?: number): string;
/**
 * 从若干 JSONL 行里找首条 `user.input` 的文本。
 *
 * 列表视图只读头部窗口，这里刻意只 `JSON.parse` 并挑必要字段，不跑完整 EventSchema
 * 校验——损坏或截断的行跳过即可，不让一条坏行拖垮整个会话列表。
 */
export declare function firstUserTextFromLines(lines: readonly string[]): string | undefined;
/**
 * 派生显示标题：
 *
 * 1. `createdTitle` 非默认哨兵时视为显式命名（审查会话、fork、未来的 `--name`），优先保留；
 * 2. 否则取首条用户输入的首行（60 码位）；
 * 3. 都没有时回退 `Untitled session`。
 *
 * 手动改名已实现（`session.renamed` 事件，优先级最高）。
 * UI 只读 `meta.title`，不直接解析事件。
 */
export declare function resolveSessionTitle(createdTitle: string, firstUserText: string | undefined): string;
/**
 * 判断 created 标题是否只是「未命名」哨兵。
 *
 * 自动派生标题只接管这种会话：fork（`Fork of …`）、Code review、Subagent task 等
 * 创建时就带显式标题的会话一律不算未命名，避免派生标题覆盖创建方的语义命名。
 */
export declare function isUnnamedSessionTitle(createdTitle: string): boolean;
