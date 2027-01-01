/**
 * 桌面端与 Core 共享的数据契约类型（仅类型声明，无运行时逻辑）。
 *
 * 字段与序列化形态以 Rust `core` 的 serde 输出为准（camelCase）；
 * 这里只保留桌面端实际消费的子集，替代此前 124 个旧 TS 生成镜像文件。
 */

// ── 基础枚举 ────────────────────────────────────────────────────────────

export type Mode = "standard" | "creator";
export type ReasoningEffort = "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";
export type ModelReasoningEffort = Exclude<ReasoningEffort, "off">;
export type ModelInputType = "text" | "image" | "video" | "pdf";
export type ModelCapability = "structured-output" | "web-search" | "mid-conversation-system";
export type ProviderApi = "anthropic-messages" | "chat-completions" | "responses" | "google-generative-ai";
export type ApprovalMode = "ask" | "auto" | "yolo";
export type ClientIdentity = "default" | "codex" | "claude-code" | "opencode" | "zcode" | "antigravity";
export type ProxyMode = "system" | "direct" | "manual";
export type MemoryMode = "incremental" | "explicit_only" | "off";
export type UiTheme = "auto" | "light" | "dark";
export type UiLanguage = "auto" | "zh-CN" | "en";
export type UiNotify = "auto" | "bell" | "desktop" | "off";
export type WorkStepDetail = "minimal" | "standard" | "detailed" | "full";
export type CollapseTiming = "never" | "immediately" | "afterToolCall" | "afterAnswer";
export type CollapsedReplies = "all" | "last" | "key" | "none";
export type CodeThemeLight = "github-light" | "one-light";
export type CodeThemeDark = "github-dark" | "one-dark";
export type RiskLevel = "low" | "medium" | "high";
export type McpConnectionStatus = "connecting" | "connected" | "unreachable" | "disabled";
export type SpecStage = "requirements" | "design" | "tasks";
export type SpecProgress = SpecStage | "implementation";
export type SessionExportFormat = "json" | "markdown" | "html";

// ── 事件流 ──────────────────────────────────────────────────────────────

export interface UserInputImage {
	readonly attachmentId: string;
	readonly mediaType: "image/png" | "image/jpeg" | "image/webp" | "image/gif";
	readonly width: number;
	readonly height: number;
	readonly bytes: number;
	readonly sourceUrl?: string;
}

export interface QuestionOption {
	readonly label: string;
	readonly description?: string;
}

export interface QuestionItem {
	readonly header: string;
	readonly question: string;
	readonly options: readonly QuestionOption[];
	readonly multiSelect: boolean;
}

export interface QuestionAnswer {
	readonly question: string;
	readonly selected: readonly string[];
	readonly custom?: string;
}

export interface Usage {
	inputTokens: number;
	outputTokens: number;
	cacheReadTokens?: number;
	cacheWriteTokens?: number;
}

export type EventType =
	| "session.created"
	| "mode.switched"
	| "message.feedback"
	| "model.changed"
	| "session.renamed"
	| "session.archived"
	| "user.input"
	| "llm.request"
	| "llm.response"
	| "tool.call"
	| "tool.result"
	| "approval.requested"
	| "approval.granted"
	| "approval.denied"
	| "approval.reviewed"
	| "question.asked"
	| "question.answered"
	| "plan.approved"
	| "file.changed"
	| "rollback.done"
	| "breakpoint.paused"
	| "breakpoint.resumed"
	| "run.aborted"
	| "compaction.start"
	| "compaction.done"
	| "subagent.started"
	| "subagent.finished"
	| "subagent.event"
	| "background-task.started"
	| "background-task.finished"
	| "limit.blocked"
	| "error";

export type EventRecord = {
	seq: number;
	ts: string;
	corr?: string;
} & (
	| {
			type: "session.created";
			payload: {
				title: string;
				projectRoot: string;
				workspaceRoot?: string;
				roots?: string[];
				mode: Mode;
				forkedFrom?: string;
			};
	  }
	| { type: "mode.switched"; payload: { from: Mode; to: Mode } }
	| { type: "message.feedback"; payload: { targetSeq: number; rating: "up" | "down" | "none" } }
	| {
			type: "model.changed";
			payload: { from: string; to: string; fromModel: string; toModel: string; appliesNextTurn: boolean };
	  }
	| { type: "session.renamed"; payload: { title: string } }
	| { type: "session.archived"; payload: { archived: boolean } }
	| {
			type: "user.input";
			payload: { text: string; images?: UserInputImage[]; replacesInputSeq?: number };
	  }
	| {
			type: "llm.request";
			payload: {
				endpoint: string;
				model: string;
				provider?: string;
				reasoningEffort?: ReasoningEffort;
				messageCount: number;
			};
	  }
	| {
			type: "llm.response";
			payload: {
				text: string;
				reasoning?: string;
				toolCalls: unknown[];
				consumedTaskIds?: string[];
				usage: Usage;
				stopReason: string;
			};
	  }
	| { type: "tool.call"; payload: { tool: string; args: unknown; toolCallId: string } }
	| {
			type: "tool.result";
			payload: {
				tool: string;
				result: string;
				isError: boolean;
				toolCallId: string;
				elapsedMs?: number;
				spillPath?: string;
				truncated?: boolean;
				images?: UserInputImage[];
			};
	  }
	| {
			type: "approval.requested";
			payload: { id: string; tool: string; args: unknown; reason: string; risk?: RiskLevel };
	  }
	| {
			type: "approval.granted";
			payload: {
				id?: string;
				tool: string;
				automatic?: boolean;
				sessionApproved?: boolean;
				reviewed?: boolean;
				risk?: RiskLevel;
				decisionMs: number;
			};
	  }
	| {
			type: "approval.denied";
			payload: { id: string; tool: string; risk?: RiskLevel; decisionMs: number };
	  }
	| {
			type: "approval.reviewed";
			payload: {
				tool: string;
				risk: RiskLevel;
				decision: "allow" | "deny" | "error";
				reason: string;
				model?: string;
				latencyMs?: number;
			};
	  }
	| { type: "question.asked"; payload: { id: string; toolCallId: string; questions: QuestionItem[] } }
	| {
			type: "question.answered";
			payload: {
				id: string;
				outcome: "answered" | "declined" | "timeout" | "no_ui";
				answers: QuestionAnswer[];
				durationMs: number;
			};
	  }
	| { type: "plan.approved"; payload: { toolCallId: string; path: string } }
	| {
			type: "file.changed";
			payload: {
				path: string;
				op: "create" | "modify" | "delete";
				before: string | null;
				after: string | null;
				snapshotId: string;
			};
	  }
	| { type: "rollback.done"; payload: { scope: "step" | "task" | "checkpoint"; files: string[] } }
	| { type: "breakpoint.paused"; payload: { reason: "user" | "circuit-break" | "turn-limit" } }
	| { type: "breakpoint.resumed"; payload: { reason: "user" | "circuit-break" | "turn-limit" } }
	| { type: "run.aborted"; payload: { reason?: "user" | "session" | "external" } }
	| { type: "compaction.start"; payload: { messageCount: number } }
	| {
			type: "compaction.done";
			payload: {
				fromSeq: number;
				toSeq: number;
				summaryChars: number;
				compactedTokens?: number;
				summary: string;
			};
	  }
	| { type: "subagent.started"; payload: { toolCallId: string; task: string; taskId?: string } }
	| {
			type: "subagent.finished";
			payload: {
				toolCallId: string;
				steps: number;
				totalTokens: number;
				durationMs: number;
				ok: boolean;
				paused: boolean;
				preview: string;
				taskId?: string;
				status?: "exited" | "stopped" | "error";
			};
	  }
	| {
			type: "subagent.event";
			/** event 为子会话的完整事件记录：{ seq, ts, corr?, type, payload }。 */
			payload: { toolCallId: string; event: unknown };
	  }
	| { type: "background-task.started"; payload: { taskId: string } }
	| {
			type: "background-task.finished";
			payload: { taskId: string; status: "exited" | "stopped" | "timeout"; exitCode: number };
	  }
	| {
			type: "limit.blocked";
			payload: {
				rule?: "denylist" | "rate-limit";
				kind?: string;
				message?: string;
				command?: string;
			};
	  }
	| {
			type: "error";
			payload: {
				kind: string;
				message: string;
				recoverable: boolean;
				status?: number;
				errorType?: string;
			};
	  }
);

export interface ConversationEventsPage {
	readonly events: readonly EventRecord[];
	/** 最近一次输入替换事件的 seq；从未替换时为 0。 */
	readonly revisionSeq: number;
	/** 本次读取的原始事件流末尾 seq，不受分页影响。 */
	readonly lastSeq: number;
}

// ── 配置与设置 ──────────────────────────────────────────────────────────

export interface ModelCost {
	input: number;
	output: number;
	cacheRead?: number;
	cacheWrite?: number;
}

export interface ModelConfig {
	id: string;
	name?: string;
	contextWindow?: number;
	maxTokens: number;
	reasoning: boolean;
	/** 旧版单档位字段；新配置使用 `reasoningEfforts`。 */
	reasoningEffort?: ReasoningEffort;
	reasoningEfforts?: ModelReasoningEffort[];
	input: ModelInputType[];
	capabilities?: ModelCapability[];
	cost?: ModelCost;
}

export interface McpServerConfig {
	name: string;
	type: "stdio" | "http" | "sse";
	command?: string;
	args: string[];
	url?: string;
	headers: Record<string, string>;
	env: Record<string, string>;
	timeoutSeconds?: number;
	disabled: boolean;
}

export interface LimitsConfig {
	maxTurns: number;
	spillThreshold: number;
	streamIdleTimeoutSec: number;
	reviewTimeoutSec: number;
	maxParallelToolCalls: number;
}

export interface MemoryConfig {
	enabled: boolean;
	mode: MemoryMode;
	windowMessages: number;
	maxInjectChars: number;
}

export interface LspConfig {
	enabled: boolean;
	requestTimeoutMs: number;
	maxResults: number;
}

export interface RetryConfig {
	maxRetries: number;
	maxDelayMs: number;
}

export interface CompactionConfig {
	compactAt: number;
	keepRecent: number;
	summaryTimeoutSec: number;
}

export interface UiConfig {
	theme: UiTheme;
	language: UiLanguage;
	notify: UiNotify;
	fontSize: number;
	workStepDetail: WorkStepDetail;
	collapseTiming: CollapseTiming;
	collapsedReplies: CollapsedReplies;
	codeWorkspace: boolean;
	codeThemeLight: CodeThemeLight;
	codeThemeDark: CodeThemeDark;
	codeLineNumbers: boolean;
	codeWrap: boolean;
	codeFontSize: number;
}

export interface AppConfig {
	provider?: string;
	model?: string;
	compactModel?: string;
	reviewModel?: string;
	reasoningEffort: ReasoningEffort;
	approval: ApprovalMode;
	clientIdentity: ClientIdentity;
	shellPath?: string;
	proxyMode: ProxyMode;
	httpProxy?: string;
	limits: LimitsConfig;
	memory: MemoryConfig;
	lsp: LspConfig;
	retry: RetryConfig;
	compaction: CompactionConfig;
	ui: UiConfig;
	trusts?: Record<string, boolean>;
	mcpServers: McpServerConfig[];
}

export interface ConfigSkip {
	path: string;
	reason: string;
}

export type SecretSource = "empty" | "env" | "command" | "literal";

export interface SecretView {
	readonly display: string;
	readonly source: SecretSource;
}

/** 设置页可见的供应商；不含明文密钥。 */
export interface ProviderView {
	readonly name: string;
	readonly api: ProviderApi;
	readonly baseUrl: string;
	readonly timeoutMs: number;
	readonly models: ModelConfig[];
	readonly apiKey: SecretView;
	readonly headers?: Record<string, string>;
}

export interface SettingsSnapshot {
	readonly config: AppConfig;
	readonly providers: readonly ProviderView[];
	readonly skipped: readonly ConfigSkip[];
	readonly configPath: string;
	readonly providersPath: string;
}

/** 设置页写回的补丁；`null` 表示删除可选键。 */
export interface SettingsPatch {
	provider?: string | null | undefined;
	model?: string | null | undefined;
	reasoningEffort?: ReasoningEffort | null | undefined;
	approval?: ApprovalMode | null | undefined;
	clientIdentity?: ClientIdentity | null | undefined;
	shellPath?: string | null | undefined;
	proxyMode?: ProxyMode | null | undefined;
	httpProxy?: string | null | undefined;
	limits?:
		| {
				maxTurns?: number | null | undefined;
				spillThreshold?: number | null | undefined;
				streamIdleTimeoutSec?: number | null | undefined;
				maxParallelToolCalls?: number | null | undefined;
		  }
		| null
		| undefined;
	retry?: { maxRetries?: number | null | undefined; maxDelayMs?: number | null | undefined } | null | undefined;
	memory?:
		| {
				enabled?: boolean | null | undefined;
				mode?: MemoryMode | null | undefined;
				windowMessages?: number | null | undefined;
				maxInjectChars?: number | null | undefined;
		  }
		| null
		| undefined;
	lsp?:
		| {
				enabled?: boolean | null | undefined;
				requestTimeoutMs?: number | null | undefined;
				maxResults?: number | null | undefined;
		  }
		| null
		| undefined;
	compaction?:
		| {
				compactAt?: number | null | undefined;
				keepRecent?: number | null | undefined;
				summaryTimeoutSec?: number | null | undefined;
		  }
		| null
		| undefined;
	ui?:
		| {
				theme?: UiTheme | null | undefined;
				language?: UiLanguage | null | undefined;
				notify?: UiNotify | null | undefined;
				fontSize?: number | null | undefined;
				workStepDetail?: WorkStepDetail | null | undefined;
				collapseTiming?: CollapseTiming | null | undefined;
				collapsedReplies?: CollapsedReplies | null | undefined;
				codeWorkspace?: boolean | null | undefined;
				codeThemeLight?: CodeThemeLight | null | undefined;
				codeThemeDark?: CodeThemeDark | null | undefined;
				codeLineNumbers?: boolean | null | undefined;
				codeWrap?: boolean | null | undefined;
				codeFontSize?: number | null | undefined;
		  }
		| null
		| undefined;
}

/** 供应商新增/编辑草稿；未给出的字段沿用原值，`apiKey: "***"` 保留原密钥。 */
export interface ProviderDraft {
	api?: ProviderApi;
	baseUrl?: string;
	apiKey?: string;
	headers?: Record<string, string>;
	timeoutMs?: number;
	models?: ModelConfig[];
}

// ── 模型目录与模型发现 ──────────────────────────────────────────────────

export interface DiscoveredModel {
	readonly id: string;
	readonly name?: string;
	readonly contextWindow?: number;
	readonly maxTokens?: number;
	readonly input?: readonly ModelInputType[];
	readonly reasoning?: boolean;
	readonly reasoningEfforts?: readonly ModelReasoningEffort[];
}

export interface DiscoverModelsRequest {
	readonly api: ProviderApi;
	readonly baseUrl: string;
	readonly apiKey?: string;
	readonly providerName?: string;
	readonly timeoutMs?: number;
}

export interface TestModelRequest {
	readonly api: ProviderApi;
	readonly baseUrl: string;
	readonly modelId: string;
	readonly apiKey?: string;
	readonly providerName?: string;
	readonly timeoutMs?: number;
	readonly httpProxy?: string;
}

export interface TestModelResult {
	readonly ok: boolean;
	readonly durationMs: number;
	readonly text?: string;
	readonly error?: string;
}

/** models.dev 可回填到模型表单的元数据。 */
export interface ModelMetadata {
	readonly name?: string;
	readonly contextWindow?: number;
	readonly maxTokens?: number;
	readonly input?: readonly ModelInputType[];
	readonly reasoningEfforts?: readonly ModelReasoningEffort[];
}

/** 面向 UI 的模型目录；不包含密钥或端点凭据。 */
export interface ModelCatalog {
	readonly providers: readonly {
		readonly name: string;
		readonly models: readonly {
			readonly id: string;
			readonly name?: string;
			readonly maxTokens: number;
			readonly contextWindow?: number;
			readonly reasoning: boolean;
			readonly reasoningEfforts?: readonly ModelReasoningEffort[];
			readonly input: readonly ModelInputType[];
			readonly capabilities?: readonly ModelCapability[];
		}[];
	}[];
	readonly selected?: { readonly provider: string; readonly model: string };
}

// ── 会话与指标 ──────────────────────────────────────────────────────────

export interface SessionMeta {
	readonly id: string;
	readonly title: string;
	readonly projectRoot: string;
	readonly workspaceRoot?: string;
	readonly roots?: readonly string[];
	readonly createdAt: string;
	readonly updatedAt: string;
	readonly mode: Mode;
	readonly archived: boolean;
	readonly forkedFrom?: string;
}

export interface SessionMetrics {
	readonly contextUsed: number;
	readonly cacheHitRate: number;
	readonly inputTokens: number;
	readonly outputTokens: number;
	readonly cacheReadTokens: number;
	readonly cacheWriteTokens: number;
}

export interface SessionExportResult {
	readonly path: string;
	readonly format: SessionExportFormat;
	readonly bytes: number;
	readonly created: boolean;
}

export interface SkillSummary {
	readonly name: string;
	readonly description: string;
	readonly scope: "user" | "project";
	readonly path: string;
}

// ── Diff 与工作区 ───────────────────────────────────────────────────────

export type DiffLineKind = "equal" | "add" | "remove";

export interface DiffLine {
	readonly kind: DiffLineKind;
	readonly oldLine?: number;
	readonly newLine?: number;
	readonly text: string;
}

export interface DiffHunk {
	readonly oldStart: number;
	readonly oldCount: number;
	readonly newStart: number;
	readonly newCount: number;
	readonly lines: readonly DiffLine[];
}

export interface DiffResult {
	readonly hunks: readonly DiffHunk[];
	readonly added: number;
	readonly removed: number;
	readonly binary: boolean;
	readonly degraded: boolean;
	readonly beforeBytes: number;
	readonly afterBytes: number;
}

export interface FileChangeDiff extends DiffResult {
	readonly seq: number;
	readonly path: string;
	readonly op: "create" | "modify" | "delete";
}

export interface ChangeStats {
	readonly files: number;
	readonly added: number;
	readonly removed: number;
}

export interface WorkspaceEntry {
	readonly name: string;
	readonly path: string;
	readonly kind: "file" | "directory" | "symlink";
	readonly bytes?: number;
	readonly mtimeMs?: number;
}

export interface ReadTextFileResult {
	readonly path: string;
	readonly bytes: number;
	readonly mtimeMs: number;
	readonly text: string | null;
	readonly binary: boolean;
	readonly truncated: boolean;
}

// ── 诊断与 MCP ──────────────────────────────────────────────────────────

export interface EnvironmentTool {
	readonly found: boolean;
	readonly path?: string;
	readonly version?: string;
}

export interface DiagnosticReport {
	readonly coreVersion: string;
	readonly configLoaded: boolean;
	readonly providers: readonly { readonly name: string; readonly available: boolean; readonly modelCount: number }[];
	/** 已配置的 MCP server；doctor 只报告配置，不实际启动进程。 */
	readonly mcpServers: readonly {
		readonly name: string;
		readonly type: "stdio" | "http" | "sse";
		readonly enabled: boolean;
	}[];
	readonly environment: Readonly<Record<string, EnvironmentTool>>;
	readonly errors: readonly string[];
}

export interface McpStatus {
	readonly name: string;
	readonly status: McpConnectionStatus;
	/** 工具数量、失败原因或 stderr 尾部；没有可说的就是空串。 */
	readonly detail: string;
}
