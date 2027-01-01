import type { DiscoveredModel, DiscoverModelsRequest, TestModelRequest, TestModelResult } from "@moros/core";
import type { ModelMetadata as CatalogModelMetadata } from "@moros/core";
import type { SettingsPatch, SettingsSnapshot, ProviderDraft } from "@moros/core";
import type {
	ApprovalMode,
	ChangeStats,
	DiagnosticReport,
	FileChangeDiff,
	ModelCatalog,
	SessionMetrics,
} from "@moros/core";
import type { ConversationEventsPage } from "@moros/core";
import type { QuestionAnswer, QuestionItem } from "@moros/core";
import type { EventRecord } from "@moros/core";
import type { ReasoningEffort } from "@moros/core";

export type { ChangeStats } from "@moros/core";
import type { McpStatus } from "@moros/core";
import type { SessionMeta } from "@moros/core";
import type { SessionExportResult } from "@moros/core";
import type { SkillSummary } from "@moros/core";
import type { SpecProgress, SpecStage } from "@moros/core";
import type { WorkspaceEntry, ReadTextFileResult } from "@moros/core";
import type { RunErrorActions } from "./run-error.ts";

/** 主进程推送统一走这一个 channel；消息按 type 判别。 */
export const PUSH_CHANNEL = "moros:push";

/** invoke 方法名；preload 与主进程共用，避免字符串两处各写一遍。 */
export const IPC = {
	appState: "moros:app-state",
	appOpenProjectDialog: "moros:app-open-project-dialog",
	appOpenProject: "moros:app-open-project",
	appSelectProjectDialog: "moros:app-select-project-dialog",
	appCreateProjectDialog: "moros:app-create-project-dialog",
	appPickDirectory: "moros:app-pick-directory",
	appRegisterProject: "moros:app-register-project",
	appOpenProjectFolder: "moros:app-open-project-folder",
	appOpenTerminal: "moros:app-open-terminal",
	appCopyProjectPath: "moros:app-copy-project-path",
	appForgetProject: "moros:app-forget-project",
	workspacePrepare: "moros:workspace-prepare",
	workspaceDefaults: "moros:workspace-defaults",
	gitBranches: "moros:git-branches",
	gitCheckout: "moros:git-checkout",
	copyText: "moros:copy-text",
	revealWorkspaceFile: "moros:reveal-workspace-file",
	gitWorkspaceStatus: "moros:git-workspace-status",
	gitWorkspaceDiff: "moros:git-workspace-diff",
	appOpenExternal: "moros:app-open-external",
	windowMinimize: "moros:window-minimize",
	windowToggleMaximize: "moros:window-toggle-maximize",
	windowClose: "moros:window-close",
	windowState: "moros:window-state",
	windowSetTheme: "moros:window-set-theme",
	sidebarSetWidth: "moros:sidebar-set-width",
	panelSetWidth: "moros:panel-set-width",
	sessionsList: "moros:sessions-list",
	sessionsCreate: "moros:sessions-create",
	sessionsActivate: "moros:sessions-activate",
	sessionsRename: "moros:sessions-rename",
	sessionsArchive: "moros:sessions-archive",
	sessionsDelete: "moros:sessions-delete",
	sessionsRenameInTarget: "moros:sessions-rename-in-target",
	sessionsArchiveInTarget: "moros:sessions-archive-in-target",
	sessionsDeleteInTarget: "moros:sessions-delete-in-target",
	sessionPin: "moros:session-pin",
	sessionsFork: "moros:sessions-fork",
	sessionsExport: "moros:sessions-export",
	sessionsOpenWorkspace: "moros:sessions-open-workspace",
	sessionsReplay: "moros:sessions-replay",
	sessionsEvents: "moros:sessions-events",
	messageFeedback: "moros:message-feedback",
	sessionsChanges: "moros:sessions-changes",
	sessionsChangeStats: "moros:sessions-change-stats",
	sessionsCheckpoint: "moros:sessions-checkpoint",
	sessionsRollback: "moros:sessions-rollback",
	sessionsRollbackTask: "moros:sessions-rollback-task",
	sessionsRestore: "moros:sessions-restore",
	sessionsCompact: "moros:sessions-compact",
	sessionsReview: "moros:sessions-review",
	chatSend: "moros:chat-send",
	chatReplaceUserMessage: "moros:chat-replace-user-message",
	chatAbort: "moros:chat-abort",
	chatRetry: "moros:chat-retry",
	chatLive: "moros:chat-live",
	chatClearQueue: "moros:chat-clear-queue",
	chatQueueItemGet: "moros:chat-queue-item-get",
	chatQueueItemEdit: "moros:chat-queue-item-edit",
	chatQueueItemDelete: "moros:chat-queue-item-delete",
	chatQueueReorder: "moros:chat-queue-reorder",
	chatQueueSendNow: "moros:chat-queue-send-now",
	approvalRespond: "moros:approval-respond",
	userQuestionRespond: "moros:user-question-respond",
	userQuestionDecline: "moros:user-question-decline",
	workspaceList: "moros:workspace-list",
	workspaceRead: "moros:workspace-read",
	workspaceReadBinary: "moros:workspace-read-binary",
	diffGet: "moros:diff-get",
	traceGet: "moros:trace-get",
	settingsGet: "moros:settings-get",
	settingsUpdate: "moros:settings-update",
	userInstructionsGet: "moros:user-instructions-get",
	userInstructionsSave: "moros:user-instructions-save",
	archivedSessionsList: "moros:archived-sessions-list",
	archivedSessionRestore: "moros:archived-session-restore",
	archivedSessionDelete: "moros:archived-session-delete",
	settingsUpsertProvider: "moros:settings-upsert-provider",
	settingsDeleteProvider: "moros:settings-delete-provider",
	settingsRenameProvider: "moros:settings-rename-provider",
	settingsRevealSecret: "moros:settings-reveal-secret",
	settingsDiscoverModels: "moros:settings-discover-models",
	settingsTestModel: "moros:settings-test-model",
	settingsLookupModelMetadata: "moros:settings-lookup-model-metadata",
	modelsList: "moros:models-list",
	configSummary: "moros:config-summary",
	sessionSelectModel: "moros:session-select-model",
	sessionSelectEffort: "moros:session-select-effort",
	sessionSelectApproval: "moros:session-select-approval",
	sessionSetPlan: "moros:session-set-plan",
	sessionPlanApprove: "moros:session-plan-approve",
	sessionSpecStart: "moros:session-spec-start",
	sessionSpecResume: "moros:session-spec-resume",
	sessionSpecLeave: "moros:session-spec-leave",
	sessionSpecApprove: "moros:session-spec-approve",
	skillsList: "moros:skills-list",
	skillUpsert: "moros:skill-upsert",
	skillRemove: "moros:skill-remove",
	skillDetail: "moros:skill-detail",
	skillImport: "moros:skill-import",
	trustAccept: "moros:trust-accept",
	trustDeny: "moros:trust-deny",
	mcpStatus: "moros:mcp-status",
	mcpReconnect: "moros:mcp-reconnect",
	mcpHealth: "moros:mcp-health",
	mcpServerUpsert: "moros:mcp-server-upsert",
	mcpServerRemove: "moros:mcp-server-remove",
	mcpServerDetail: "moros:mcp-server-detail",
	mcpReload: "moros:mcp-reload",
	imagesPick: "moros:images-pick",
	filesPick: "moros:files-pick",
	filesPickFolder: "moros:files-pick-folder",
	fileReadPicked: "moros:file-read-picked",
	imagesFromWorkspace: "moros:images-from-workspace",
	imagesFromBytes: "moros:images-from-bytes",
	attachmentRead: "moros:attachment-read",
	doctor: "moros:doctor",
	auditQuery: "moros:audit-query",
} as const;

/** 侧栏宽度默认值与拖拽范围（240–360px）；抽屉模式不写回该宽度。 */
export const DEFAULT_SIDEBAR_WIDTH = 280;
export const MIN_SIDEBAR_WIDTH = 240;
export const MAX_SIDEBAR_WIDTH = 360;
/** 内容区保底宽度：窗口收窄时侧栏自动让位，避免对话与输入框被挤变形。 */
export const MIN_CONTENT_WIDTH = 480;

/** 右侧面板（资源工作台）宽度默认值与拖拽范围；运行时还需为对话区保留 MIN_CONTENT_WIDTH。 */
export const DEFAULT_PANEL_WIDTH = 420;
export const MIN_PANEL_WIDTH = 320;
export const MAX_PANEL_WIDTH = 720;

export interface RpcError {
	readonly message: string;
	/** 稳定错误码；界面按码分支，不解析文案。 */
	readonly code?: string;
}

export type RpcResult<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly error: RpcError };

export interface RecentProject {
	/** 主工作区根：会话归属、配置与信任的唯一标识。 */
	readonly root: string;
	readonly name: string;
	/** 全部可读写文件夹；首个为 root。旧记录缺省时等价于只有 root。 */
	readonly roots?: readonly string[];
	readonly lastOpenedAt: string;
}

/**
 * 桌面任务的明确归属；内部任务目录由主进程决定，客户端不能覆盖其路径。
 * @example { kind: "tasks" } 或 { kind: "project", root: "/work/project" }
 */
export type WorkspaceTarget =
	{ readonly kind: "tasks" } | { readonly kind: "project"; readonly root: string; readonly roots?: readonly string[] };

/** 已校验的工作区目录引用；仅供草稿关联，不代表已经激活该工作区或会话。 */
export interface ProjectRef {
	/** 主工作区根。 */
	readonly root: string;
	readonly name: string;
	/** 全部可读写文件夹；首个为 root。 */
	readonly roots?: readonly string[];
}

/** 选择或创建工作区的结果；包含更新后的最近工作区，取消目录对话框时返回 null 而非该结构。 */
export interface ProjectSelection {
	readonly project: ProjectRef;
	readonly recentProjects: readonly RecentProject[];
}

/** 工作区 Git 分支查询结果；非 Git 仓库或查询失败时 branches 为空。 */
export interface GitBranches {
	readonly branches: readonly string[];
	/** 当前分支；detached HEAD 时缺省。 */
	readonly current?: string;
}

/** 切换分支成功后的目标分支。 */
export interface GitCheckoutResult {
	readonly branch: string;
}

/** 内嵌浏览器 WebView 在窗口客户区中的逻辑像素位置与尺寸。 */
export interface BrowserBounds {
	readonly x: number;
	readonly y: number;
	readonly width: number;
	readonly height: number;
}

/** 内嵌终端会话：id 用于后续写入/调整/关闭，cwd 为 PTY 启动时校验后的工作目录。 */
export interface TerminalSessionInfo {
	readonly id: string;
	readonly cwd: string;
}

/** 终端输出片段：PTY 原始字节的 base64（前端解码为 Uint8Array 交给 xterm，避免多字节字符被分片截断）。 */
export interface TerminalDataChunk {
	readonly id: string;
	readonly dataBase64: string;
}

/** 终端进程退出通知。 */
export interface TerminalExitInfo {
	readonly id: string;
	readonly exitCode: number | null;
}

export type GitChangeGroup = "staged" | "unstaged" | "untracked";

export interface GitChange {
	/** 相对路径；多根工作区中需配合 root 定位。 */
	readonly path: string;
	/** 所属工作区根；单根时省略。 */
	readonly root?: string;
	readonly op: "create" | "modify" | "delete";
}

export interface GitWorkspaceStatus {
	readonly staged: readonly GitChange[];
	readonly unstaged: readonly GitChange[];
	readonly untracked: readonly GitChange[];
}

export interface GitChangeDiff {
	readonly path: string;
	/** 所属工作区根；多根时由调用方指定。 */
	readonly root?: string;
	readonly group: GitChangeGroup;
	readonly hunks: FileChangeDiff["hunks"];
	readonly added: number;
	readonly removed: number;
	readonly binary: boolean;
	readonly truncated: boolean;
}

/**
 * 首次发送时创建会话的参数；归属必填，未提供的会话选项沿用目标工作区的配置。
 * 配置选择在创建后应用，失败不得留下未发送的空会话。
 */
export interface SessionCreateInput {
	readonly target: WorkspaceTarget;
	readonly model?: { readonly provider: string; readonly model: string };
	readonly effort?: ReasoningEffort;
	readonly approval?: ApprovalMode;
	readonly plan?: boolean;
}

export interface WorkspaceTrustView {
	readonly required: boolean;
	readonly decision: boolean | null;
	readonly files: readonly string[];
	readonly skillDirectories: readonly string[];
}

export interface LiveState {
	readonly running: boolean;
	readonly paused: boolean;
	readonly runId?: string;
	readonly text: string;
	readonly reasoning: string;
	readonly toolOutputs: Readonly<Record<string, string>>;
	readonly startedAt?: number;
}

export interface SessionView {
	readonly meta: SessionMeta;
	readonly readOnly: boolean;
	readonly running: boolean;
	readonly model?: { readonly provider: string; readonly model: string };
	readonly effort: ReasoningEffort;
	readonly approval: ApprovalMode;
	readonly plan: boolean;
	/** 进入计划模式时的事件序号；只有这之后提交的计划才是待批准计划。 */
	readonly planSinceSeq?: number;
	/** 进行中的 spec（目录名与阶段）；没有时为 null。 */
	readonly spec: SpecView | null;
	readonly metrics: SessionMetrics;
	readonly live: LiveState;
	readonly queued: number;
}

/** 进行中的 spec：目录名与当前阶段。 */
export interface SpecView {
	readonly slug: string;
	readonly stage: SpecStage;
}

/** 恢复 spec 的结果：阶段与交给模型的继续指令。 */
export interface SessionSpecResumeResult {
	readonly slug: string;
	readonly stage: SpecProgress;
	readonly prompt: string;
}

/** 批准当前阶段的结果：下一阶段（或 implementation）与继续指令。 */
export interface SessionSpecApproveResult {
	readonly slug: string;
	readonly nextStage: SpecProgress;
	readonly prompt: string;
}

/** 批准计划的结果：落盘后的文档相对路径与实现指令。 */
export interface SessionPlanApproveResult {
	readonly path: string;
	readonly prompt: string;
}

/** 工作区生效的默认配置（project > global 合并，且经过信任门控）；草稿默认值据此显示。 */
export interface ProjectConfigView {
	readonly provider?: string;
	readonly model?: string;
	readonly reasoningEffort: ReasoningEffort;
	readonly approval: ApprovalMode;
}

export interface ProjectSnapshot {
	/** 主工作区根。 */
	readonly root: string;
	/** 全部可读写文件夹；首个为 root。 */
	readonly roots: readonly string[];
	readonly name: string;
	/** 实际工作区归属；tasks 工作区不作为普通工作区展示。 */
	readonly target: WorkspaceTarget;
	readonly recentProjects: readonly RecentProject[];
	readonly trust: WorkspaceTrustView;
	/** 当前工作区生效的默认模型/档位/审批；旧宿主快照可能缺省。 */
	readonly config?: ProjectConfigView;
	readonly models: ModelCatalog;
	readonly skills: readonly SkillSummary[];
	readonly mcp: readonly McpStatus[];
	readonly warnings: readonly string[];
	readonly session?: SessionView;
}

/** 创建或激活会话后的完整上下文；会话与工作区必须一起切换，避免沿用旧工作区的信任或模型。 */
export interface SessionContext {
	readonly project: ProjectSnapshot;
	readonly session: SessionView;
}

export interface AppSnapshot {
	readonly version: string;
	readonly platform: NodeJS.Platform;
	/** 稳定的内部任务根，只用于会话归组；不是客户端指定执行目录的入口。 */
	readonly taskRoot: string;
	readonly recentProjects: readonly RecentProject[];
	/** 侧栏本地宽度；启动时由宿主读取持久化值。 */
	readonly sidebarWidth: number;
	/** 右侧面板宽度；启动时由宿主读取持久化值。 */
	readonly panelWidth: number;
	/** 侧栏本地置顶的会话 ID；按最近置顶时间排序。 */
	readonly pinnedSessionIds: readonly string[];
	readonly project?: ProjectSnapshot;
}

export interface WindowState {
	readonly maximized: boolean;
	readonly fullScreen: boolean;
}

export interface SessionPage {
	readonly items: readonly SessionMeta[];
	readonly nextCursor?: number;
}

export interface SessionListQuery {
	/** 查询指定归属，不切换执行工作区；省略时查询当前工作区以兼容会话管理页。 */
	readonly target?: WorkspaceTarget;
	readonly query?: string;
	readonly includeArchived?: boolean;
	readonly cursor?: number;
	readonly limit?: number;
}

export interface ArchivedSessionsQuery {
	readonly query?: string;
	readonly projectRoot?: string;
	readonly cursor?: number;
	readonly limit?: number;
}

export interface ArchivedSessionPage {
	readonly items: readonly SessionMeta[];
	readonly projects: readonly string[];
	readonly nextCursor?: number;
}

export interface UserInstructionsSnapshot {
	readonly content: string;
	readonly revision: string | null;
	readonly oversized: boolean;
	readonly maxBytes: number;
}

export interface ApprovalCard {
	readonly id: string;
	readonly sessionId: string;
	readonly tool: string;
	readonly risk: "low" | "medium" | "high";
	readonly reason: string;
	readonly summary: string;
	readonly preview: string;
	readonly saveShort?: string;
	readonly requestedAt: string;
}

/** 模型向用户提问的问卷卡；questions 由 Core 事件给出，宿主不得自造字段。 */
export interface QuestionCard {
	readonly id: string;
	readonly sessionId: string;
	readonly questions: readonly QuestionItem[];
	readonly requestedAt: string;
}

/** 右侧面板打开计划 Markdown 预览的输入；path 在计划批准后才有。 */
export interface PlanPreviewInput {
	readonly text: string;
	readonly path?: string;
}

export interface QueuedImage {
	readonly id: string;
	readonly mediaType: PreparedImage["mediaType"];
	readonly width: number;
	readonly height: number;
	readonly bytes: number;
}

export interface QueuedImagePreview extends QueuedImage {
	readonly dataUrl: string;
}

export type QueueImageEditReference =
	{ readonly type: "existing"; readonly id: string } | { readonly type: "prepared"; readonly id: string };

export interface QueueMessageEditInput {
	readonly sessionId: string;
	readonly id: string;
	readonly text: string;
	readonly images: readonly QueueImageEditReference[];
}

export interface QueueMessageEditContent {
	readonly id: string;
	readonly text: string;
	readonly images: readonly QueuedImagePreview[];
}

export interface QueuedMessage {
	readonly id: string;
	readonly text: string;
	readonly imageCount: number;
	readonly images: readonly QueuedImage[];
	readonly state: "queued" | "sending";
}

export interface QueueSendNowResult {
	readonly state: "inserted" | "started" | "queued";
}

export interface PreparedImage {
	readonly id: string;
	readonly mediaType: "image/png" | "image/jpeg" | "image/webp" | "image/gif";
	readonly width: number;
	readonly height: number;
	readonly bytes: number;
	/** 仅用于输入框预览，不随消息落盘。 */
	readonly dataUrl: string;
}

/** 「本地文件 / 本地文件夹」的挑选结果：图片已预处理成附件，其余文件或目录返回路径供引用。 */
export type PickedAttachment =
	| { readonly kind: "image"; readonly image: PreparedImage }
	| { readonly kind: "file"; readonly path: string; readonly name: string }
	| { readonly kind: "directory"; readonly path: string; readonly name: string };

export interface ChatSendInput {
	/** 发起发送时渲染层看到的会话；主进程校验，避免切会话瞬间把消息写进另一个会话。 */
	readonly sessionId: string;
	readonly text: string;
	readonly imageIds?: readonly string[];
}

export interface ChatReplaceUserMessageInput extends ChatSendInput {
	readonly inputSeq: number;
}

/** 历史消息中的图片附件内容，供回放/渲染用户消息缩略图。 */
export interface AttachmentReadResult {
	readonly attachmentId: string;
	readonly mediaType: "image/png" | "image/jpeg" | "image/webp" | "image/gif";
	readonly width: number;
	readonly height: number;
	readonly dataUrl: string;
}

export interface ChatSendResult {
	readonly queued: boolean;
}

export interface ChatLiveResult {
	readonly sessionId: string;
	readonly live: LiveState;
	readonly queued: readonly QueuedMessage[];
}

export interface WorkspaceBinary {
	readonly path: string;
	readonly bytes: number;
	readonly mime: string;
	readonly dataUrl: string;
	readonly truncated: boolean;
}

export interface FileChangeSummary {
	readonly seq: number;
	readonly path: string;
	readonly op: "create" | "modify" | "delete";
	readonly ts: string;
}

export interface CheckpointView {
	readonly id: string;
	readonly seq: number;
	readonly ts?: string;
	readonly files: readonly { readonly path: string; readonly op: string }[];
}

export type TraceStepKind = "llm" | "tool" | "approval" | "subagent" | "file" | "compaction" | "error" | "system";

export interface TraceStep {
	readonly id: string;
	readonly kind: TraceStepKind;
	readonly title: string;
	readonly status: "pending" | "running" | "ok" | "error" | "blocked";
	readonly tool?: string;
	readonly ts?: string;
	readonly durationMs?: number;
	readonly args?: string;
	/** 工具调用的原始入参；前端用它生成人话摘要，详情仍展示 args 格式化文本。 */
	readonly argsObject?: unknown;
	readonly result?: string;
	readonly risk?: string;
}

export interface TraceTurn {
	readonly id: string;
	readonly index: number;
	readonly prompt: string;
	readonly startedAt?: string;
	/** 该回合 user.input 的 seq，用于拼对话里回合 DOM 的 id（turn-<seq>）；无输入的会话回合没有此字段。 */
	readonly anchorSeq?: number;
	readonly steps: readonly TraceStep[];
}

export interface ReviewResult {
	readonly report: string;
	readonly turns: number;
	readonly stopReason: "done" | "steps" | "aborted";
}

export interface ConfigSummary {
	readonly provider?: string;
	readonly model?: string;
	readonly reasoningEffort?: string;
	readonly approval?: string;
	readonly shellPath?: string;
	readonly httpProxy?: string;
	readonly providers: readonly string[];
	readonly mcpServers: readonly { readonly name: string; readonly type: string; readonly enabled: boolean }[];
	readonly skipped: readonly { readonly path: string; readonly reason: string }[];
	readonly limits?: Record<string, unknown>;
	readonly retry?: Record<string, unknown>;
	readonly compaction?: Record<string, unknown>;
	readonly ui?: Record<string, unknown>;
}

/**
 * 设置页填写的 MCP server 草稿（IPC 传输用，三个形态互斥）。
 * 与 core 的 McpServerDraft 对应；完整字段由表单录入，高级项（timeout/disabled）
 * 由 core 的 writer 在编辑时原位保留。
 */
export type McpServerDraftInput =
	| {
			readonly type: "stdio";
			readonly command: string;
			readonly args?: readonly string[] | undefined;
			readonly env?: Readonly<Record<string, string>> | undefined;
	  }
	| {
			readonly type: "http" | "sse";
			readonly url: string;
			readonly headers?: Readonly<Record<string, string>> | undefined;
	  };

/** MCP server 详情（编辑表单回填用；只有表单暴露的字段，高级项不回传）。 */
export type McpServerDetail = McpServerDraftInput & { readonly name: string };

/** 技能草稿（设置页表单→IPC）：新增带 name，编辑复用同一结构但忽略 name（以 path 为准）。 */
export interface SkillDraftInput {
	readonly name: string;
	readonly description: string;
	readonly body: string;
}

/** 技能完整文档（编辑表单回填）。 */
export interface SkillDocumentResult {
	readonly name: string;
	readonly description: string;
	readonly body: string;
}

export type PushMessage =
	| { readonly type: "event"; readonly sessionId: string; readonly event: EventRecord }
	| {
			readonly type: "stream";
			readonly sessionId: string;
			readonly runId: string;
			readonly kind: "text" | "reasoning";
			readonly delta: string;
	  }
	| {
			readonly type: "tool-output";
			readonly sessionId: string;
			readonly runId: string;
			readonly toolCallId: string;
			readonly delta: string;
	  }
	| { readonly type: "retry"; readonly sessionId: string; readonly runId: string }
	| {
			readonly type: "subagent";
			readonly sessionId: string;
			readonly runId: string;
			readonly progress: {
				readonly toolCallId: string;
				readonly steps: number;
				readonly totalTokens: number;
				readonly elapsedMs: number;
			};
	  }
	| {
			readonly type: "run";
			readonly sessionId: string;
			readonly runId: string;
			readonly state: "running" | "paused" | "idle" | "error";
			readonly error?: string;
			/** 上游 HTTP 状态码；错误条按它选择文案，详情弹窗展示。 */
			readonly errorStatus?: number;
			/** 上游 error.type / error.code；详情弹窗展示，缺省时退回 error 消息。 */
			readonly errorType?: string;
			/** 错误来源：只影响错误条的标题措辞（llm 走状态码映射，run 用原文）；错误条是唯一落点。 */
			readonly errorSource?: "llm" | "run";
			/** 按错误类型给出的可行动作；仅 error 状态携带。 */
			readonly errorActions?: RunErrorActions;
	  }
	| { readonly type: "approval"; readonly card: ApprovalCard }
	| { readonly type: "approval-cleared"; readonly id: string }
	| { readonly type: "question"; readonly card: QuestionCard }
	| { readonly type: "question-cleared"; readonly id: string }
	| { readonly type: "session-updated"; readonly meta: SessionMeta }
	| { readonly type: "session-pins"; readonly ids: readonly string[] }
	| { readonly type: "sidebar-width"; readonly width: number }
	| { readonly type: "panel-width"; readonly width: number }
	| { readonly type: "session-view"; readonly view: SessionView }
	/** 宿主主动切换当前会话（如删除当前会话后激活下一条）；渲染层必须无视旧 current id 直接应用。 */
	| { readonly type: "session-activated"; readonly view: SessionView }
	| { readonly type: "session-cleared"; readonly sessionId: string }
	| { readonly type: "sessions-changed" }
	| { readonly type: "workspace"; readonly paths: readonly string[] }
	/** 会话级警告/错误，渲染在对应会话的对话流顶部而非浮动提示。 */
	| {
			readonly type: "inline-notice";
			readonly sessionId: string;
			readonly tone: "warn" | "error";
			readonly text: string;
	  }
	| { readonly type: "project"; readonly project: ProjectSnapshot }
	| { readonly type: "trust"; readonly trust: WorkspaceTrustView }
	/** 全局设置/默认模型变更后的完整快照；渲染层据此刷新草稿默认值。 */
	| { readonly type: "settings"; readonly settings: SettingsSnapshot }
	| { readonly type: "queue"; readonly sessionId: string; readonly items: readonly QueuedMessage[] }
	| {
			readonly type: "review";
			readonly sessionId: string;
			readonly runId: string;
			readonly state: "running" | "done" | "error";
			readonly text?: string;
			readonly report?: string;
			readonly error?: string;
	  }
	| { readonly type: "window-state"; readonly state: WindowState };

export interface DesktopBridge {
	appState(): Promise<RpcResult<AppSnapshot>>;
	openProjectDialog(): Promise<RpcResult<ProjectSnapshot | null>>;
	openProject(path: string, roots?: readonly string[]): Promise<RpcResult<ProjectSnapshot>>;
	/** 只选择并登记目录，不切换执行工作区；取消返回 null，路径错误以 RpcError 返回。 */
	selectProjectDialog(): Promise<RpcResult<ProjectSelection | null>>;
	/** 在用户选择的父目录中新建 name 文件夹；取消返回 null，已有路径不会被覆盖。 */
	createProjectDialog(name: string): Promise<RpcResult<ProjectSelection | null>>;
	/** 选择本地目录（可多选）并校验，不登记也不创建；取消返回 null。 */
	pickDirectory(): Promise<RpcResult<readonly string[] | null>>;
	/** 把已有本地目录登记为工作区；name 缺省时用目录名。 */
	registerProject(root: string, name?: string, roots?: readonly string[]): Promise<RpcResult<ProjectSelection>>;
	/** 在系统文件管理器中打开已登记工作区目录；不切换工作区。 */
	openProjectFolder(root: string): Promise<RpcResult<void>>;
	/** 在已登记工作区根目录打开系统终端。 */
	openTerminal(root: string): Promise<RpcResult<void>>;
	/** 在工作区内打开持久 PTY 终端会话（真实 shell，流式输出）。 */
	terminalOpen(
		root: string,
		cwd: string | undefined,
		cols: number,
		rows: number,
	): Promise<RpcResult<TerminalSessionInfo>>;
	/** 向终端会话写入键盘输入。 */
	terminalWrite(id: string, data: string): Promise<RpcResult<void>>;
	/** 同步终端行列数到 PTY。 */
	terminalResize(id: string, cols: number, rows: number): Promise<RpcResult<void>>;
	/** 终止并释放终端会话。 */
	terminalKill(id: string): Promise<RpcResult<void>>;
	/** 订阅终端输出流；返回取消订阅函数。 */
	onTerminalData(handler: (chunk: TerminalDataChunk) => void): () => void;
	/** 订阅终端退出通知；返回取消订阅函数。 */
	onTerminalExit(handler: (info: TerminalExitInfo) => void): () => void;
	/** 打开（或复用）原生子 WebView 并导航到 http(s) 地址，bounds 为工作台面板在窗口中的逻辑像素区域。 */
	browserOpen(url: string, bounds: BrowserBounds): Promise<RpcResult<void>>;
	/** 让内嵌 WebView 导航到新地址。 */
	browserNavigate(url: string): Promise<RpcResult<void>>;
	/** 网页历史后退。 */
	browserBack(): Promise<RpcResult<void>>;
	/** 网页历史前进。 */
	browserForward(): Promise<RpcResult<void>>;
	/** 重新加载当前页面。 */
	browserReload(): Promise<RpcResult<void>>;
	/** 同步面板 bounds 到子 WebView。 */
	browserSetBounds(bounds: BrowserBounds): Promise<RpcResult<void>>;
	/** 显示或隐藏子 WebView。 */
	browserSetVisible(visible: boolean): Promise<RpcResult<void>>;
	/** 关闭并释放子 WebView。 */
	browserClose(): Promise<RpcResult<void>>;
	/** 订阅内嵌 WebView 的地址变化；返回取消订阅函数。 */
	onBrowserUrl(handler: (info: { readonly url: string }) => void): () => void;
	/** 复制已登记工作区目录路径到剪贴板。 */
	copyProjectPath(root: string): Promise<RpcResult<void>>;
	/** 只从最近工作区列表移除，不删除目录或会话；返回更新后的列表。 */
	forgetProject(root: string): Promise<RpcResult<readonly RecentProject[]>>;
	/** 准备明确的任务目标，不自动恢复或创建会话；返回信任与模型信息供首次发送校验。 */
	prepareWorkspace(target: WorkspaceTarget): Promise<RpcResult<ProjectSnapshot>>;
	/** 只读目标工作区的生效默认配置，不切换工作区；供新建任务页显示工作区默认值。 */
	workspaceDefaults(target: WorkspaceTarget): Promise<RpcResult<ProjectConfigView>>;
	/** 查询已登记工作区的本地分支；非 Git 仓库返回空列表。 */
	gitBranches(root: string): Promise<RpcResult<GitBranches>>;
	/** 查询已登记工作区的 staged、unstaged、untracked 变更；不会修改工作区。 */
	gitWorkspaceStatus(root: string): Promise<RpcResult<GitWorkspaceStatus>>;
	/** 读取一个已登记工作区文件的只读 Diff。 */
	gitWorkspaceDiff(root: string, group: GitChangeDiff["group"], path: string): Promise<RpcResult<GitChangeDiff>>;
	/** 首次发送前切换到所选分支；工作区有未提交改动或切换失败时返回 RpcError。 */
	gitCheckout(root: string, branch: string): Promise<RpcResult<GitCheckoutResult>>;
	/** 复制短文本到本机剪贴板。 */
	copyText(text: string): Promise<RpcResult<void>>;
	/** 在当前工作区根内校验路径后，在系统文件管理器中定位该文件。 */
	revealWorkspaceFile(path: string): Promise<RpcResult<void>>;
	openExternal(url: string): Promise<RpcResult<void>>;
	windowMinimize(): Promise<RpcResult<void>>;
	windowToggleMaximize(): Promise<RpcResult<void>>;
	windowClose(): Promise<RpcResult<void>>;
	windowState(): Promise<RpcResult<WindowState>>;
	/** 强制窗口深/浅色；传 null 恢复跟随系统主题。 */
	windowSetTheme(dark: boolean | null): Promise<RpcResult<void>>;
	/** 持久化拖拽调整后的侧栏宽度，返回钳制后的实际值。 */
	sidebarSetWidth(width: number): Promise<RpcResult<number>>;
	/** 持久化拖拽调整后的右侧面板宽度，返回钳制后的实际值。 */
	panelSetWidth(width: number): Promise<RpcResult<number>>;

	sessionsList(query: SessionListQuery): Promise<RpcResult<SessionPage>>;
	/** 在 input.target 下创建一次会话并应用草稿选项；错误以 RpcError 返回，不使用隐含工作区。 */
	sessionsCreate(input: SessionCreateInput): Promise<RpcResult<SessionContext>>;
	/** 根据持久化会话归属激活 id；返回会话与正确工作区，保留租约及根路径校验。 */
	sessionsActivate(id: string): Promise<RpcResult<SessionContext>>;
	sessionsRename(id: string, title: string): Promise<RpcResult<void>>;
	sessionsArchive(id: string, archived: boolean): Promise<RpcResult<void>>;
	sessionsDelete(
		ids: readonly string[],
	): Promise<RpcResult<{ deleted: readonly string[]; failed: readonly { id: string; error: string }[] }>>;
	/** 在明确目标根内重命名，不切换当前工作区；target 必须与会话归属一致。 */
	sessionsRenameInTarget(id: string, title: string, target: WorkspaceTarget): Promise<RpcResult<void>>;
	/** 在明确目标根内归档/取消归档，不切换当前工作区。 */
	sessionsArchiveInTarget(id: string, archived: boolean, target: WorkspaceTarget): Promise<RpcResult<void>>;
	/** 在明确目标根内删除，不切换当前工作区；当前根沿用现有会话回退语义。 */
	sessionsDeleteInTarget(
		ids: readonly string[],
		target: WorkspaceTarget,
	): Promise<RpcResult<{ deleted: readonly string[]; failed: readonly { id: string; error: string }[] }>>;
	/** 设置或取消侧栏置顶；只接受完整会话 ID，返回更新后的置顶列表。 */
	sessionPin(id: string, pinned: boolean): Promise<RpcResult<readonly string[]>>;
	sessionsFork(id: string, uptoSeq?: number): Promise<RpcResult<SessionView>>;
	sessionsExport(id: string): Promise<RpcResult<SessionExportResult | null>>;
	/** 在文件管理器中打开任务组会话的任务目录。 */
	sessionsOpenWorkspace(id: string): Promise<RpcResult<void>>;
	sessionsReplay(id: string): Promise<RpcResult<readonly EventRecord[]>>;
	sessionsEvents(id: string, beforeSeq?: number, limit?: number): Promise<RpcResult<ConversationEventsPage>>;
	/** 对某条 llm.response 事件点赞/点踩/撤销；写入会话事件流，跨重启保留。 */
	messageFeedback(sessionId: string, targetSeq: number, rating: "up" | "down" | "none"): Promise<RpcResult<void>>;
	sessionsChanges(id?: string): Promise<RpcResult<readonly FileChangeSummary[]>>;
	/** 会话级净变更统计（按文件去重）。 */
	sessionsChangeStats(id: string): Promise<RpcResult<ChangeStats>>;
	sessionsCheckpoint(): Promise<RpcResult<CheckpointView | null>>;
	sessionsRollback(): Promise<RpcResult<void>>;
	/** 撤销本次会话的全部文件改动。 */
	sessionsRollbackTask(): Promise<RpcResult<void>>;
	sessionsRestore(id: string): Promise<RpcResult<{ restored: number; removed: number }>>;
	sessionsCompact(): Promise<
		RpcResult<{ compacted: boolean; covered: number; tokensBefore: number; tokensAfter: number; degraded: boolean }>
	>;
	sessionsReview(prompt: string): Promise<RpcResult<ReviewResult>>;

	chatSend(input: ChatSendInput): Promise<RpcResult<ChatSendResult>>;
	/** 原位置替换历史消息；替换事件落盘后返回，不等待新回复。 */
	chatReplaceUserMessage(input: ChatReplaceUserMessageInput): Promise<RpcResult<void>>;
	chatAbort(): Promise<RpcResult<void>>;
	/** 重发当前上下文，不追加新的用户输入。 */
	chatRetry(): Promise<RpcResult<void>>;
	chatLive(sessionId?: string): Promise<RpcResult<ChatLiveResult>>;
	chatClearQueue(): Promise<RpcResult<void>>;
	chatQueueItemGet(sessionId: string, id: string): Promise<RpcResult<QueueMessageEditContent>>;
	chatQueueItemEdit(input: QueueMessageEditInput): Promise<RpcResult<void>>;
	chatQueueItemDelete(sessionId: string, id: string): Promise<RpcResult<void>>;
	chatQueueReorder(sessionId: string, ids: readonly string[]): Promise<RpcResult<void>>;
	chatQueueSendNow(sessionId: string, id: string): Promise<RpcResult<QueueSendNowResult>>;
	approvalRespond(id: string, decision: "allow" | "deny" | "allow-session"): Promise<RpcResult<void>>;
	userQuestionRespond(id: string, answers: readonly QuestionAnswer[]): Promise<RpcResult<void>>;
	userQuestionDecline(id: string): Promise<RpcResult<void>>;

	workspaceList(path: string, includeHidden?: boolean): Promise<RpcResult<readonly WorkspaceEntry[]>>;
	workspaceRead(path: string): Promise<RpcResult<ReadTextFileResult>>;
	workspaceReadBinary(path: string): Promise<RpcResult<WorkspaceBinary>>;
	diffGet(seq: number): Promise<RpcResult<FileChangeDiff>>;
	traceGet(sessionId?: string): Promise<RpcResult<readonly TraceTurn[]>>;

	settingsGet(): Promise<RpcResult<SettingsSnapshot>>;
	settingsUpdate(patch: SettingsPatch): Promise<RpcResult<SettingsSnapshot>>;
	userInstructionsGet(): Promise<RpcResult<UserInstructionsSnapshot>>;
	userInstructionsSave(content: string, expectedRevision: string | null): Promise<RpcResult<UserInstructionsSnapshot>>;
	archivedSessionsList(query: ArchivedSessionsQuery): Promise<RpcResult<ArchivedSessionPage>>;
	archivedSessionRestore(id: string): Promise<RpcResult<void>>;
	archivedSessionDelete(id: string): Promise<RpcResult<void>>;
	settingsUpsertProvider(name: string, draft: ProviderDraft): Promise<RpcResult<SettingsSnapshot>>;
	settingsDeleteProvider(name: string): Promise<RpcResult<SettingsSnapshot>>;
	settingsRenameProvider(from: string, to: string): Promise<RpcResult<SettingsSnapshot>>;
	settingsRevealSecret(name: string): Promise<RpcResult<string>>;
	settingsDiscoverModels(input: DiscoverModelsRequest): Promise<RpcResult<readonly DiscoveredModel[]>>;
	settingsTestModel(input: TestModelRequest): Promise<RpcResult<TestModelResult>>;
	settingsLookupModelMetadata(id: string): Promise<RpcResult<CatalogModelMetadata | null>>;
	modelsList(): Promise<RpcResult<ModelCatalog>>;
	configSummary(): Promise<RpcResult<ConfigSummary>>;

	sessionSelectModel(provider: string, model: string): Promise<RpcResult<void>>;
	sessionSelectEffort(effort: ReasoningEffort): Promise<RpcResult<void>>;
	sessionSelectApproval(mode: ApprovalMode): Promise<RpcResult<void>>;
	sessionSetPlan(enabled: boolean): Promise<RpcResult<boolean>>;
	/** 批准当前计划：内核落盘为 Markdown 并退出计划模式；返回实现指令。 */
	sessionPlanApprove(): Promise<RpcResult<SessionPlanApproveResult>>;
	/** 开始一个 spec（规格驱动：需求 → 设计 → 任务逐段确认）。 */
	sessionSpecStart(goal: string): Promise<RpcResult<{ readonly slug: string }>>;
	sessionSpecResume(name: string): Promise<RpcResult<SessionSpecResumeResult>>;
	sessionSpecLeave(): Promise<RpcResult<void>>;
	/** 批准当前阶段：内核落盘并推进；返回继续指令，由界面作为下一条用户消息发出。 */
	sessionSpecApprove(): Promise<RpcResult<SessionSpecApproveResult>>;
	skillsList(): Promise<RpcResult<readonly SkillSummary[]>>;
	skillUpsert(draft: SkillDraftInput, path?: string): Promise<RpcResult<SkillSummary>>;
	skillRemove(path: string): Promise<RpcResult<void>>;
	skillDetail(path: string): Promise<RpcResult<SkillDocumentResult>>;
	skillImport(): Promise<RpcResult<SkillSummary | null>>;
	trustAccept(remember: boolean): Promise<RpcResult<WorkspaceTrustView>>;
	trustDeny(): Promise<RpcResult<WorkspaceTrustView>>;
	mcpStatus(): Promise<RpcResult<readonly McpStatus[]>>;
	mcpReconnect(name: string): Promise<RpcResult<string>>;
	mcpHealth(): Promise<RpcResult<readonly string[]>>;
	mcpServerUpsert(name: string, draft: McpServerDraftInput): Promise<RpcResult<McpServerDetail>>;
	mcpServerRemove(name: string): Promise<RpcResult<void>>;
	mcpServerDetail(name: string): Promise<RpcResult<McpServerDetail | null>>;
	mcpReload(): Promise<RpcResult<void>>;

	imagesPick(): Promise<RpcResult<PreparedImage | null>>;
	/** 打开系统对话框挑选任意文件：图片预处理成附件，文本文件走引用内联。 */
	filesPick(): Promise<RpcResult<PickedAttachment | null>>;
	/** 打开系统对话框挑选一个本地文件夹，返回目录引用信息。 */
	filesPickFolder(): Promise<RpcResult<PickedAttachment | null>>;
	/** 读取本次运行内通过 filesPick 挑选过的文件（白名单外一律拒绝）。 */
	fileReadPicked(path: string): Promise<RpcResult<ReadTextFileResult>>;
	/** 把工作区内的一张图片准备成附件（工作区文件浏览器点击图片用）。 */
	imagesFromWorkspace(path: string): Promise<RpcResult<PreparedImage>>;
	imagesFromBytes(bytes: Uint8Array, mediaType?: string): Promise<RpcResult<PreparedImage>>;
	attachmentRead(sessionId: string, attachmentId: string): Promise<RpcResult<AttachmentReadResult>>;
	doctor(): Promise<RpcResult<DiagnosticReport>>;
	auditQuery(grep?: string): Promise<RpcResult<readonly Record<string, unknown>[]>>;

	onPush(listener: (message: PushMessage) => void): () => void;
}
