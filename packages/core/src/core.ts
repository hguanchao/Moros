import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readdir, stat, unlink, writeFile } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { extname, isAbsolute, join, resolve } from "node:path";

import { z } from "zod";

import { atomicWriteFile } from "./atomic-file.ts";
import { auditSummary } from "./events/audit-summary.ts";
import type { EventRecord, UserInputImage } from "./events/schema.ts";
import { ContextCompactor } from "./compaction/compactor.ts";
import { decodeDiffText, diffLines, summarizeChangeStats, type DiffResult } from "./diff/line-diff.ts";
import { loadConfig as loadConfigFiles, type LoadedConfig } from "./config/loader.ts";
import {
	type ModelMetadata as CatalogModelMetadata,
	lookupModelMetadata as lookupModelMetadataInCatalog,
} from "./config/model-catalog/metadata.ts";
import {
	discoverProviderModels,
	type DiscoveredModel,
	type DiscoverModelsRequest,
	type TestModelRequest,
	type TestModelResult,
} from "./config/model-discovery.ts";
import { parseModelRef } from "./config/model-ref.ts";
import {
	fallbackApiKey,
	isLocalEndpoint,
	resolveActiveProvider,
	type ResolvedProvider,
} from "./config/resolve-providers.ts";
import { resolveSecret, redactSecrets, runSecretCommand } from "./config/secrets.ts";
import {
	parseProvidersFile,
	type AppConfig,
	type ModelCapability,
	type ModelInputType,
	type ProviderConfig,
	type ProvidersFile,
} from "./config/schema.ts";
import { updateGlobalConfig, updateGlobalMcpServers, updateGlobalTrusts } from "./config/writer.ts";
import {
	deleteProvider,
	readSettings,
	revealProviderSecret,
	upsertProvider,
	renameProvider,
	writeSettings,
	type ProviderDraft,
	type SettingsPatch,
	type SettingsSnapshot,
} from "./config/settings.ts";
import {
	BackgroundTaskManager,
	createAskUserTool,
	createBackgroundTaskTools,
	createBuiltinTools,
	createMemoryTools,
	createPlanTool,
	createSkillTool,
	createSpecTool,
	createSubagentTaskTools,
	detectEnvironment,
	SubagentTaskManager,
	type SubagentRunResult,
} from "./tools/index.ts";
import { ToolPipeline, type RollbackPlan } from "./harness/pipeline.ts";
import {
	HookManager,
	type HookEventName,
	type HookInput,
	type HookOutcome,
	type HookTriggerInput,
} from "./harness/hooks.ts";
import { createSandboxProvider, type SandboxMode } from "./harness/system-sandbox.ts";
import { createPolicy } from "./harness/policy.ts";
import type {
	ApprovalDecision,
	ApprovalRequest,
	Mode,
	QuestionRequest,
	QuestionResult,
	ReviewRequest,
	ReviewVerdict,
	ToolContext,
} from "./harness/types.ts";
import { CLIENT_IDENTITIES } from "./llm/client-identity.ts";
import { LlmClient } from "./llm/client.ts";
import { MAX_IMAGE_BYTES_PER_REQUEST, MAX_IMAGES_PER_REQUEST, formatImageBytes } from "./llm/image-limits.ts";
import { validateMcpServerDraft, type McpServerDraft } from "./mcp/config.ts";
import { McpManager } from "./mcp/manager.ts";
import type { McpServerConfig, McpStatus } from "./mcp/types.ts";
import { VERSION } from "./version.ts";
import { AgentLoop, type AgentLoopInput, type LoopResult } from "./loop/agent-loop.ts";
import { replayMessages } from "./loop/message-replay.ts";
import type { ConversationEventsPage } from "./session/event-store.ts";
import { Session, SessionManager, SessionNotArchivedError, type SessionMeta } from "./session/session-manager.ts";
import { DEFAULT_SESSION_TITLE, resolveSessionTitle } from "./session/session-title.ts";
import { SessionLease } from "./session/session-lease.ts";
import { AttachmentStore } from "./session/attachment-store.ts";
import { prepareImageBuffer, prepareImageFile, type SessionImageInput } from "./session/image-file.ts";
import { prepareImageUrl as prepareImageFromUrl } from "./session/image-url.ts";
import { renderSessionExport, type SessionExportFormat, type SessionExportResult } from "./session/session-export.ts";
import { createTitleGenerator } from "./session/title-generator.ts";
import { createTeamTools, TeamManager } from "./teams.ts";
import { MEMORY_TYPES, MemoryStore, type MemoryType } from "./memory.ts";
import { isRecord } from "./guards.ts";
import { readUserInstructions, writeUserInstructions, type UserInstructionsSnapshot } from "./instructions.ts";
import { resolveSandboxPath } from "./harness/path-sandbox.ts";
import { createCommandReviewer } from "./review.ts";
export type { SessionExportFormat, SessionExportResult } from "./session/session-export.ts";
import { SnapshotStore, type SnapshotFile } from "./session/snapshot-store.ts";
import type { CanonicalMessage, ModelRequest, ReasoningEffort } from "./llm/types.ts";
import {
	buildSystemMessage,
	formatConstraintSection,
	formatSkillsSection,
	REVIEW_INSTRUCTION,
} from "./system-prompt.ts";
import { loadWorkspaceInstructions } from "./instructions.ts";
import { normalizeProjectRoot, normalizeWorkspaceRoots } from "./session/project-dir.ts";
import {
	createUserSkill,
	deleteUserSkill,
	importSkillFromFolder,
	listSkills as collectSkills,
	projectSkillsDirectory,
	readSkillDocument,
	updateUserSkill,
	userSkillDirectories,
	userSkillsDirectory,
	type SkillDocument,
	type SkillDraft,
	type SkillSummary,
} from "./skills.ts";
import {
	allocateSpecSlug,
	assertSpecSlug,
	ensureSpecDirectory,
	inferSpecProgress,
	latestSpecSubmission,
	nextSpecStage,
	specExists,
	specImplementationPrompt,
	specStagePrompt,
	writeSpecDocument,
	type SpecProgress,
	type SpecStage,
} from "./specs.ts";
import {
	latestPlanSubmission,
	planFileStem,
	planImplementationPrompt,
	planRelativePath,
	writePlanDocument,
} from "./plans.ts";
import {
	requiresWorkspaceTrust,
	resolveWorkspaceTrust,
	resolveWorkspaceTrustForRoots,
	trustPromptSkillFiles,
	workspaceTrustResources,
} from "./trust.ts";

export interface CoreOptions {
	readonly homeDir?: string;
	readonly fetch?: typeof fetch;
	/** 可替换的环境变量来源，用于供应商密钥与 HTTPS 代理解析。 */
	readonly env?: NodeJS.ProcessEnv;
	/** 接收非致命诊断（配置装载问题等）；由宿主决定呈现通道，Core 不直接写终端。 */
	readonly onWarning?: (message: string) => void;
	/**
	 * 工具审批回调；返回三档决定（allow / deny / allow-session）。
	 * 第二个参数是发起审批的会话 ID：并行多会话时宿主据此把审批卡路由给正确的会话。
	 */
	readonly requestApproval?: (
		request: ApprovalRequest,
		sessionId: string,
		signal?: AbortSignal,
	) => Promise<ApprovalDecision>;
	/**
	 * 结构化提问回调；只有宿主提供时才向模型装配 ask_user 工具。
	 * 无 UI 环境（CI / 无 TTY CLI）不提供该回调，工具不进工具面。
	 */
	readonly requestUserInput?: (
		request: QuestionRequest,
		sessionId: string,
		signal?: AbortSignal,
	) => Promise<QuestionResult>;
	readonly now?: () => Date;
	readonly monotonicNow?: () => number;
	readonly random?: () => number;
	readonly sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
	/** 覆盖租约使用的 PID，测试注入用。 */
	readonly processId?: number;
	/** 租约诊断里的宿主类型（tui / test）。 */
	readonly hostKind?: string;
}

export interface DiagnosticReport {
	readonly nodeVersion: string;
	readonly configLoaded: boolean;
	readonly providers: readonly { name: string; available: boolean; modelCount: number }[];
	/** 已配置的 MCP server；doctor 只报告配置，不实际启动进程。 */
	readonly mcpServers: readonly { name: string; type: string; enabled: boolean }[];
	readonly environment: Awaited<ReturnType<typeof detectEnvironment>>;
	readonly errors: readonly string[];
}

/** 交给报告总结器的会话对话、文件变更与 Shell 命令。 */
export interface ReportInput {
	readonly messages: readonly CanonicalMessage[];
	readonly fileChanges: readonly { path: string; op: "create" | "modify" | "delete" }[];
	readonly commands: readonly { tool: string; command: string }[];
}

export type { SessionImageInput } from "./session/image-file.ts";

/** 会话用量指标；统计口径由 Core 定义，端侧只负责显示。 */
export interface SessionMetrics {
	/** 最近一次请求的输入 token，近似当前上下文占用。 */
	readonly contextUsed: number;
	/** 累计缓存读取 / 累计总输入，0 到 1。 */
	readonly cacheHitRate: number;
	readonly inputTokens: number;
	readonly outputTokens: number;
	readonly cacheReadTokens: number;
	readonly cacheWriteTokens: number;
}

/** 一次文件变更快照的完整内容，供端侧渲染 Diff 预览。 */
export interface FileChangeContent {
	readonly seq: number;
	readonly path: string;
	readonly op: "create" | "modify" | "delete";
	/** 变更前内容；文件为新建时为 null。 */
	readonly before: Buffer | null;
	/** 变更后内容；文件被删除时为 null。 */
	readonly after: Buffer | null;
}

/** 一次文件变更的行级 Diff，供界面查看。 */
export interface FileChangeDiff extends DiffResult {
	readonly seq: number;
	readonly path: string;
	readonly op: "create" | "modify" | "delete";
}

/** 会话级文件变更汇总：按 path 去重后的净变化统计。 */
export interface ChangeStats {
	/** 净发生变化的文件数（内容最终回到原样的不计）。 */
	readonly files: number;
	/** 累计新增行数。 */
	readonly added: number;
	/** 累计删除行数。 */
	readonly removed: number;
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
			/** 模型支持的推理档位（不含 off）；未配置时端侧回退为全档位可选。 */
			readonly reasoningEfforts?: readonly Exclude<ReasoningEffort, "off">[];
			readonly input: readonly ModelInputType[];
			readonly capabilities?: readonly ModelCapability[];
		}[];
	}[];
	/** 当前配置选中的 provider/model；未配置时缺省。 */
	readonly selected?: { readonly provider: string; readonly model: string };
}

/** 控制单次会话运行以及可选图片输入。 */
export interface RunSessionOptions {
	/** 中止本次运行的外部信号。 */
	readonly signal?: AbortSignal;
	/** 本次用户输入附带的预处理图片；图片数据会写入会话附件目录。 */
	readonly images?: readonly SessionImageInput[];
	/** 替换当前对话中指定的 user.input，并舍弃它之后的对话。 */
	readonly replacesInputSeq?: number;
	/** 初始 user.input 落盘后、请求模型前调用一次；运行中注入的输入不触发。 */
	readonly onInputCommitted?: () => void;
	/** 接收主模型响应的流式文本增量；不落盘，仅供 UI 实时显示。 */
	readonly onText?: (text: string) => void;
	/** 接收本次运行中的非致命诊断；未提供时回退到 Core 级 warning 回调。 */
	readonly onWarning?: (message: string) => void;
	/** 接收推理模型的推理增量；不落盘，仅供 UI 实时显示。 */
	readonly onReasoning?: (text: string) => void;
	/** 流因空闲超时或提前结束而重试时回调，用于清空 UI 中的未完成增量。 */
	readonly onRetry?: () => void;
	/** 标记本次运行是一次性子代理会话：工具面不再注入 task，防止递归。 */
	readonly subagent?: boolean;
	/** 当前子代理所属团队；注入团队消息工具但不注入团队管理入口。 */
	readonly teamId?: string;
	readonly teamRole?: string;
	/** 会话运行在内部任务工作区：系统提示词不披露工作区路径；项目会话不设置。 */
	readonly internalWorkspace?: boolean;
	/** 接收子代理实时进度（步数/耗时），不落盘。 */
	readonly onSubagent?: (progress: SubagentProgress) => void;
	/** 接收工具执行中的实时输出；不落盘，仅供界面展示。 */
	readonly onToolOutput?: (toolCallId: string, chunk: string) => void;
	/** 当前 AgentLoop 已将指定的运行中输入追加到事件流。 */
	readonly onInputConsumed?: (inputId: string) => void;
}

type InternalRunSessionOptions = RunSessionOptions & { readonly hookContext?: string };

/** 子代理运行进度；界面卡片实时展示，结构化完成态另落 subagent.finished 事件。 */
export interface SubagentProgress {
	readonly toolCallId: string;
	readonly steps: number;
	readonly totalTokens: number;
	readonly elapsedMs: number;
}

const SessionImageInputSchema = z
	.object({
		mediaType: z.enum(["image/png", "image/jpeg", "image/webp", "image/gif"]),
		data: z
			.string()
			.min(4)
			.regex(/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/),
		width: z.number().int().positive().max(2000),
		height: z.number().int().positive().max(2000),
		/** 网络图片的来源 URL；本地文件/剪贴板不带。 */
		sourceUrl: z.string().min(1).max(4096).optional(),
	})
	.strict();

/** 与 llm/types.ts 的 ReasoningEffort 一致；用于运行时校验外部传入的档位值。 */
const REASONING_EFFORTS = new Set<string>(["off", "minimal", "low", "medium", "high", "xhigh", "max"]);

/** 会话内审批档位覆盖；与 config.toml 的 approval 同一组值（ask|auto|yolo）。 */
export type ApprovalMode = "ask" | "auto" | "yolo";

/** 会话内沙箱覆盖；只影响当前进程内的运行，不写回配置文件。 */
export interface SessionSandboxOverride {
	readonly enabled: boolean;
	readonly mode: SandboxMode;
}

/** 与 config schema 的 approval 枚举一致；用于运行时校验外部传入的档位。 */
const APPROVAL_MODES = new Set<string>(["ask", "auto", "yolo"]);

const SANDBOX_MODES = new Set<string>(["read-only", "workspace-write", "full-access"]);

/** spill 目录：执行副产物易失，放系统临时目录借其生命周期管理。 */
const SPILL_DIRECTORY = join(tmpdir(), "moros-spill");

/**
 * 单次高危审查的时限。
 *
 * 不做成配置项：审查是执行路径上的同步等待，给使用者调大只会让 agent 卡得更久；
 * 超时按 error 收尾、退回人工，本身就是安全侧。
 */
/**
 * 数据目录根：显式 `homeDir` > `MOROS_HOME` > 系统 home。
 *
 * 探针、E2E 脚本与并行测试常以临时目录当项目根，若 `new Core()` 直接落到真实的
 * `~/.moros`，每次运行都会多出一个项目哈希目录。设置 `MOROS_HOME` 即可把整棵数据
 * 树（配置、会话、快照）隔离到临时目录；相对路径按 cwd 解析。
 */
function resolveHomeDir(explicit: string | undefined): string {
	const override = explicit ?? process.env.MOROS_HOME;
	return override === undefined || override.length === 0 ? homedir() : resolve(override);
}

const ToolSchema = z.object({
	name: z.string(),
	description: z.string(),
	parameters: z.record(z.string(), z.unknown()),
});

/** 变更总结报告的系统提示；作为独立请求运行，不影响会话上下文。 */
const REPORT_SYSTEM_PROMPT =
	"Write a concise Markdown session report with sections: Changes (grouped by operation), Commands, Decisions, Risks, Follow-ups. Use only the supplied data; never invent files, commands, or changes.";

/** 校验供应商与模型都存在于注册表；两处「选择模型」共用同一套报错。 */
function assertRegisteredModel(loaded: LoadedConfig, provider: string, model: string): void {
	const registry = loaded.providers.providers[provider];
	if (!registry) throw new Error(`Unknown provider: ${provider}`);
	if (!registry.models.some((candidate) => candidate.id === model))
		throw new Error(`Unknown model: ${provider}/${model}`);
}

/** 模型是否仍在注册表中；会话级覆盖与历史事件恢复用它剔除已删除的引用。 */
function isRegisteredModel(loaded: LoadedConfig, provider: string, model: string): boolean {
	return loaded.providers.providers[provider]?.models.some((candidate) => candidate.id === model) === true;
}

/**
 * 应用层业务入口：组装配置、会话、LLM 与 Harness 服务。
 *
 * 所有外部依赖（`fetch`、`env`、时钟、随机数、审批回调、诊断回调）都可从 `CoreOptions`
 * 注入，因此它是 headless 的——不写终端、不读全局状态，测试里可以带假 LLM 跑完整会话。
 */
export class Core {
	readonly #homeDir: string;
	readonly #dataDir: string;
	readonly #options: CoreOptions;
	readonly #sessions: SessionManager;
	readonly #snapshots: SnapshotStore;
	readonly #attachments: AttachmentStore;
	readonly #backgroundTasks: BackgroundTaskManager;
	readonly #subagentTasks: SubagentTaskManager;
	readonly #teamManager: TeamManager;
	readonly #memory: MemoryStore;
	readonly #memoryTasks = new Set<Promise<void>>();
	readonly #memoryActive = new Set<string>();
	readonly #leaseUses = new Map<string, number>();
	readonly #deferredLeaseReleases = new Set<string>();
	#leasesIdle: (() => void) | undefined;
	readonly #loadedConfigs = new Map<string, LoadedConfig>();
	readonly #sessionLoops = new Map<string, AgentLoop>();
	/** 当前回合活跃的工具管线；审批/模式在运行中切换时据此即时推送新策略。 */
	readonly #sessionPipelines = new Map<string, ToolPipeline>();
	/** 在飞的会话标题任务（按会话 ID 去重）；后台锦上添花，绝不阻塞主回合。 */
	readonly #titleTasks = new Map<string, Promise<void>>();
	/** 会话内 `/model` 切换产生的内存级模型选择；仅影响后续 runSession，不写入配置文件。 */
	readonly #sessionModels = new Map<string, { provider: string; model: string }>();
	/** 会话内 `/effort` 切换的推理强度；覆盖后续请求的 reasoning_effort，不写配置文件。 */
	readonly #sessionEfforts = new Map<string, ReasoningEffort>();
	/** 会话内审批档位切换；覆盖后续工具调用的审批策略，不写配置文件。 */
	readonly #sessionApprovals = new Map<string, ApprovalMode>();
	readonly #sessionSandboxes = new Map<string, SessionSandboxOverride>();
	readonly #hooks: HookManager;
	/**
	 * 会话级的 `allow-session` 放行作用域；跨管线实例保留，换一轮对话不再重问。
	 * 值为 approval-scope.ts 产出的缓存键，会话删除时一并清理。
	 */
	readonly #sessionApprovedScopes = new Map<string, Set<string>>();
	/** 本次运行内的一次性工作区信任（归一化路径）；不落盘。 */
	readonly #sessionTrust = new Set<string>();
	/** 会话内计划模式开关：值为进入计划模式时的事件序号；只读叠加层，不写入会话元数据。 */
	readonly #sessionPlans = new Map<string, number>();
	/** 会话内进行中的 spec（目录名与当前阶段）；只读叠加层，不写入会话元数据。 */
	readonly #sessionSpecs = new Map<string, { slug: string; stage: SpecStage }>();
	/** 当前实例持有的会话租约；存 Promise 让同一实例的并发获取也串行。 */
	readonly #sessionLeases = new Map<string, Promise<SessionLease>>();
	/** 正在释放的租约：释放要先删内存条目、再删锁文件，中途抢租约会撞上自己的锁。 */
	readonly #sessionLeaseReleases = new Map<string, Promise<void>>();
	/** 心跳写失败过的会话：停止写入，直到会话重新打开/重新获得租约。 */
	readonly #sessionLeaseFailures = new Set<string>();
	/** 每个租约对应的事件流句柄；同一 Core 内写操作必须复用该实例。 */
	readonly #sessionLeaseSessions = new Map<string, Session>();
	/** 同一 Core 内归档、恢复和删除按会话串行。 */
	readonly #sessionManagementQueues = new Map<string, Promise<void>>();
	readonly #sessionManagementActive = new Set<string>();
	/** 同会话的 runSession 与手动压缩互斥，准备阶段也算活跃。 */
	readonly #sessionRuns = new Set<string>();
	/** 同一 Core 实例内串行保存全局用户指令，避免两个设置页互相覆盖。 */
	#userInstructionsWrite: Promise<void> = Promise.resolve();
	/** 全局配置/供应商写操作串行：writeSettings 是读-改-写，并发会互相覆盖。 */
	#settingsWrites: Promise<void> = Promise.resolve();
	/** 每个项目一份 MCP 连接管理；键是归一化项目根。 */
	readonly #mcpManagers = new Map<string, McpManager>();
	#disposed = false;

	constructor(options: CoreOptions = {}) {
		this.#homeDir = resolveHomeDir(options.homeDir);
		this.#dataDir = join(this.#homeDir, ".moros");
		const hooks = new HookManager({
			homeDir: this.#homeDir,
			...(options.onWarning ? { onWarning: options.onWarning } : {}),
			...(options.env ? { env: options.env } : {}),
			isTrusted: async (root) => !(await this.#isTrustGated(root)),
		});
		this.#hooks = hooks;
		const hostApproval = options.requestApproval;
		this.#options = {
			...options,
			requestApproval: async (request, sessionId, signal) => {
				const outcome = await hooks.run(
					"PermissionRequest",
					{
						event: "PermissionRequest",
						sessionId,
						projectRoot: this.#sessionLeaseSessions.get(sessionId)?.meta.projectRoot ?? process.cwd(),
						cwd: process.cwd(),
						timestamp: new Date().toISOString(),
						tool: request.tool,
						toolInput: request.args,
						reason: request.reason,
					},
					signal,
				);
				if (outcome.denied) return "deny";
				if (outcome.decisions.some((decision) => decision.decision === "allow")) return "allow";
				return hostApproval ? hostApproval(request, sessionId, signal) : "deny";
			},
		};
		this.#sessions = new SessionManager(this.#dataDir, {
			...(options.now ? { now: options.now } : {}),
			// 恢复诊断接线（ADR-15）：会话目录跳过、事件流截断等恢复告警经宿主的 onWarning 通道显示，
			// 不再落进 SessionManager 缺省的 no-op（此前「会话无声消失」零诊断的根源之一）。
			...(options.onWarning ? { onRecoveryWarning: options.onWarning } : {}),
		});
		this.#snapshots = new SnapshotStore(
			join(this.#dataDir, "snapshots"),
			options.now,
			options.onWarning ? { onRecoveryWarning: options.onWarning } : undefined,
		);
		this.#attachments = new AttachmentStore();
		this.#memory = new MemoryStore(this.#homeDir);
		this.#backgroundTasks = new BackgroundTaskManager({
			onStarted: async ({ id, sessionId }) => {
				const session = this.#sessionLeaseSessions.get(sessionId);
				if (!session || this.#sessionLeaseFailures.has(sessionId)) throw new Error("Session lease is unavailable");
				this.#retainLease(sessionId);
				try {
					await session.append({ type: "background-task.started", payload: { taskId: id } });
				} catch (error) {
					await this.#dropLeaseUse(sessionId);
					throw error;
				}
			},
			onFinished: async ({ id, sessionId, status, exitCode }) => {
				try {
					if (this.#sessionLeaseFailures.has(sessionId)) throw new Error("Session lease heartbeat failed");
					const session = this.#sessionLeaseSessions.get(sessionId)!;
					await session.append({ type: "background-task.finished", payload: { taskId: id, status, exitCode } });
					if (!this.#sessionLoops.has(sessionId)) await session.events.flushDurable();
				} finally {
					await this.#dropLeaseUse(sessionId);
				}
			},
			...(options.onWarning ? { onWarning: options.onWarning } : {}),
		});
		this.#subagentTasks = new SubagentTaskManager({
			run: async ({ id, sessionId, task, role, teamId, signal, log }) => {
				const parent = this.#sessionLeaseSessions.get(sessionId);
				if (!parent || this.#sessionLeaseFailures.has(sessionId)) throw new Error("Session lease is unavailable");
				return await this.#runSubagent(
					parent,
					this.#workspaceRootOf(parent),
					task,
					{
						sessionId,
						projectRoot: this.#workspaceRootOf(parent),
						roots: this.#workspaceRootsOf(parent),
						policy: createPolicy(parent.meta.mode),
						signal,
					},
					{
						subagent: true,
						signal,
						onSubagent: (progress) =>
							log(`steps=${progress.steps} tokens=${progress.totalTokens} elapsed=${progress.elapsedMs}ms`),
					},
					{
						taskId: id,
						deferEvents: true,
						...(role === undefined ? {} : { role }),
						...(teamId === undefined ? {} : { teamId }),
					},
				);
			},
			onStarted: async ({ id, sessionId, task, role, teamId }) => {
				const session = this.#sessionLeaseSessions.get(sessionId);
				if (!session || this.#sessionLeaseFailures.has(sessionId)) throw new Error("Session lease is unavailable");
				this.#retainLease(sessionId);
				try {
					await session.append({
						type: "subagent.started",
						payload: {
							toolCallId: id,
							task: task.slice(0, 2_000),
							taskId: id,
							...(role === undefined ? {} : { role }),
							...(teamId === undefined ? {} : { teamId }),
						},
					});
				} catch (error) {
					await this.#dropLeaseUse(sessionId);
					throw error;
				}
			},
			onFinished: async ({ id, sessionId, role, teamId, status, result }) => {
				try {
					const session = this.#sessionLeaseSessions.get(sessionId);
					if (!session || this.#sessionLeaseFailures.has(sessionId)) throw new Error("Session lease heartbeat failed");
					await session.append({
						type: "subagent.finished",
						payload: {
							toolCallId: id,
							steps: result.steps,
							totalTokens: result.totalTokens,
							durationMs: result.durationMs,
							ok: status === "exited" && result.ok,
							paused: result.paused,
							preview: result.content.slice(0, 500),
							taskId: id,
							status,
							...(role === undefined ? {} : { role }),
							...(teamId === undefined ? {} : { teamId }),
						},
					});
					if (teamId) this.#teamManager.updateTask(teamId, id, status === "exited" && result.ok ? "done" : "error");
					if (!this.#sessionLoops.has(sessionId)) await session.events.flushDurable();
				} finally {
					await this.#dropLeaseUse(sessionId);
				}
			},
			...(options.onWarning ? { onWarning: options.onWarning } : {}),
		});
		this.#teamManager = new TeamManager({
			startSubagent: async (brief, { teamId, role, sessionId }) => {
				const requester = this.#sessionLeaseSessions.get(sessionId);
				if (!requester || this.#sessionLeaseFailures.has(sessionId)) throw new Error("Session lease is unavailable");
				return await this.#subagentTasks.start(
					brief,
					{
						sessionId,
						projectRoot: this.#workspaceRootOf(requester),
						roots: this.#workspaceRootsOf(requester),
						policy: createPolicy(requester.meta.mode),
					},
					{ role, teamId },
				);
			},
			stopSubagent: (sessionId, taskId) => this.#subagentTasks.stop(sessionId, taskId),
			appendEvent: async (sessionId, event) => {
				const session = this.#sessionLeaseSessions.get(sessionId);
				if (!session || this.#sessionLeaseFailures.has(sessionId)) throw new Error("Session lease is unavailable");
				await session.append(event);
			},
			...(options.now ? { now: options.now } : {}),
		});
		void this.#pruneSpillLogs();
	}

	/** 加载并校验用户配置和供应商注册表；对外返回的供应商凭据一律脱敏。 */
	async loadConfig(projectRoot?: string): Promise<LoadedConfig> {
		const loaded = await this.#loadRawConfig(projectRoot);
		return { ...loaded, providers: parseProvidersFile(redactSecrets(loaded.providers)).providers };
	}

	/**
	 * 内部装载：返回含真实凭据的配置并写入缓存。
	 *
	 * 公共 `loadConfig` 必须脱敏，但运行期解析供应商需要原始 apiKey；两者共用同一份缓存，
	 * 避免出现「第一次调用拿到 `***`、后续调用拿到明文」的隐蔽差异。
	 */
	async #loadRawConfig(projectRoot?: string): Promise<LoadedConfig> {
		const project = projectRoot ? resolve(projectRoot) : "";
		const cached = this.#loadedConfigs.get(project);
		if (cached) return cached;
		const loaded = await loadConfigFiles({
			homeDir: this.#homeDir,
			...(project ? { projectRoot: project } : {}),
		});
		this.#loadedConfigs.set(project, loaded);
		return loaded;
	}

	/** 创建一个项目会话；ADR-14 起会话恒为 creator 档（缺省由 SessionManager 兜底），不再恢复项目模式偏好。 */
	async createSession(
		projectRoot: string,
		options: {
			mode?: Mode;
			title?: string;
			id?: string;
			workspaceRoot?: string;
			/** 全部可访问的沙箱根；首个必须是 workspaceRoot（缺省时等于 projectRoot）。 */
			roots?: readonly string[];
		} = {},
	): Promise<Session> {
		const root = resolve(projectRoot);
		return this.#sessions.create(root, options);
	}

	/** 会话的文件/沙箱根：任务组会话有独立 workspaceRoot，其余回退到 projectRoot。 */
	#workspaceRootOf(session: Session): string {
		return resolve(session.meta.workspaceRoot ?? session.meta.projectRoot);
	}

	/** 会话的全部文件/沙箱根；旧会话没有 roots 时退化为只有主沙箱根。 */
	#workspaceRootsOf(session: Session): readonly string[] {
		return session.meta.roots ?? [this.#workspaceRootOf(session)];
	}

	/**
	 * 恢复已存在的会话并校验事件流。
	 *
	 * 接受完整 ID 或唯一前缀：26 位 ULID 不便手输，前缀歧义时由 SessionManager 抛出
	 * 带候选列表的错误，不会擅自选一个会话。
	 */
	async openSession(sessionId: string): Promise<Session> {
		const session = await this.#sessions.open(await this.#sessions.resolveId(sessionId));
		await this.#restoreSessionRuntime(session);
		return session;
	}

	/** Resolve a full session ID or unique prefix without reading the event stream. */
	async resolveSessionId(sessionSpec: string): Promise<string> {
		return this.#sessions.resolveIdForMutation(sessionSpec);
	}

	/** Open an exact session ID without loading or repairing its event stream. */
	async openSessionForMutation(sessionId: string): Promise<Session> {
		const session = await this.#sessions.openForMutation(sessionId);
		if (session.meta.id !== sessionId) throw new Error("A full session ID is required");
		return session;
	}

	/** Refresh a session snapshot from disk while its write lease is held by this Core. */
	async refreshSessionUnderLease(session: Session): Promise<void> {
		if (!this.#sessionLeases.has(session.meta.id)) throw new Error("Session lease is required");
		await this.#sessions.refresh(session);
	}

	/** Read the editable user-level instructions file for the current Core home directory. */
	async getUserInstructions(): Promise<UserInstructionsSnapshot> {
		return readUserInstructions(this.#homeDir);
	}

	/** Save user-level instructions if the previously read revision still matches. */
	async saveUserInstructions(content: string, expectedRevision: string | null): Promise<UserInstructionsSnapshot> {
		let result!: UserInstructionsSnapshot;
		const operation = this.#userInstructionsWrite.then(async () => {
			result = await writeUserInstructions(this.#homeDir, content, expectedRevision);
		});
		this.#userInstructionsWrite = operation.then(
			() => undefined,
			() => undefined,
		);
		await operation;
		return result;
	}

	/**
	 * 从事件流折叠最近一次真实请求的路由，恢复会话级模型与推理档位覆盖。
	 *
	 * ZCode / DeepSeek Harness 语义：持久事实是「实际发出的请求」（llm.request 事件），
	 * 而不是 UI 选择本身——选过但从未使用的覆盖在重启后回落全局默认。旧格式事件没有
	 * provider 字段（更早的历史也不会有），向后折叠到它即止，保持全局默认。
	 */
	async #restoreSessionRuntime(session: Session): Promise<void> {
		const sessionId = session.meta.id;
		if (this.#sessionModels.has(sessionId) && this.#sessionEfforts.has(sessionId)) return;
		const events = await session.events.read();
		for (let index = events.length - 1; index >= 0; index -= 1) {
			const event = events[index];
			if (event === undefined || event.type !== "llm.request") continue;
			const { provider, model, reasoningEffort } = event.payload;
			if (provider === undefined) break;
			// 供应商被删除/重命名后，历史请求里的引用可能已失效；此时不恢复覆盖，回落全局默认。
			const loaded = await this.#getConfig(resolve(session.meta.projectRoot));
			if (!isRegisteredModel(loaded, provider, model)) return;
			if (!this.#sessionModels.has(sessionId)) this.#sessionModels.set(sessionId, { provider, model });
			if (!this.#sessionEfforts.has(sessionId) && reasoningEffort !== undefined) {
				this.#sessionEfforts.set(sessionId, reasoningEffort);
			}
			return;
		}
	}

	/**
	 * 为当前实例长期持有会话租约：TUI 当前会话在整个界面期内独占写入。
	 *
	 * 已经持有同一个会话时是幂等的。冲突时抛 `SessionBusyError`；`force` 会忽略现存
	 * 租约强制接管（用于用户确认「在另一个窗口打开」之后）。
	 * @param session 目标会话。
	 * @param options force 强制接管。
	 */
	async acquireSessionLease(session: Session, options: { force?: boolean } = {}): Promise<void> {
		const id = session.meta.id;
		// 上一个租约正在释放：锁文件还没删掉，此时直接抢会撞上「自己占着自己」的锁，
		// 同进程心跳又新鲜，isStale 判定为 busy，于是永远拿不到。先等释放收尾。
		const releasing = this.#sessionLeaseReleases.get(id);
		if (releasing) await releasing.catch(() => undefined);
		const existing = this.#sessionLeases.get(id);
		if (existing) {
			this.#deferredLeaseReleases.delete(id);
			await existing;
			return;
		}
		const pending = SessionLease.acquire(session.directory, id, {
			...(this.#options.processId === undefined ? {} : { pid: this.#options.processId }),
			...(this.#options.hostKind === undefined ? {} : { host: this.#options.hostKind }),
			...(options.force ? { force: true } : {}),
			onHeartbeatError: (error) => {
				const message = error instanceof Error ? error.message : String(error);
				this.#sessionLeaseFailures.add(id);
				this.#options.onWarning?.(
					`Session lease heartbeat failed for ${id}: ${message}. Writes are blocked until the session is reopened.`,
				);
				// 心跳失败时本进程不能再安全追加事件：先中止当前回合，避免与其他窗口写出重复 seq。
				this.#sessionLoops.get(id)?.abort("lease-heartbeat");
			},
		});
		this.#sessionLeases.set(id, pending);
		this.#sessionLeaseSessions.set(id, session);
		try {
			await pending;
			this.#sessionLeaseFailures.delete(id);
		} catch (error) {
			this.#sessionLeases.delete(id);
			this.#sessionLeaseSessions.delete(id);
			throw error;
		}
	}

	#retainLease(id: string): void {
		this.#leaseUses.set(id, (this.#leaseUses.get(id) ?? 0) + 1);
	}

	async #dropLeaseUse(id: string): Promise<void> {
		const remaining = this.#leaseUses.get(id)! - 1;
		if (remaining > 0) {
			this.#leaseUses.set(id, remaining);
			return;
		}
		this.#leaseUses.delete(id);
		if (this.#deferredLeaseReleases.delete(id) && !this.#disposed) await this.releaseSessionLease(id);
		if (this.#leaseUses.size === 0) this.#leasesIdle?.();
	}

	/** 释放会话租约；尚有写操作或后台任务时由最后一个使用者释放。 */
	async releaseSessionLease(sessionId: string): Promise<void> {
		if (this.#leaseUses.has(sessionId)) {
			this.#deferredLeaseReleases.add(sessionId);
			return;
		}
		const pending = this.#sessionLeases.get(sessionId);
		if (!pending) {
			// 另一次释放还在删锁文件：等它删完再返回，调用方才能立刻重新抢租约。
			await this.#sessionLeaseReleases.get(sessionId)?.catch(() => undefined);
			return;
		}
		this.#sessionLeases.delete(sessionId);
		this.#sessionLeaseSessions.delete(sessionId);
		this.#sessionLeaseFailures.delete(sessionId);
		const releasing = (async () => {
			const lease = await pending.catch(() => undefined);
			await lease?.release();
		})();
		this.#sessionLeaseReleases.set(sessionId, releasing);
		try {
			await releasing;
		} finally {
			if (this.#sessionLeaseReleases.get(sessionId) === releasing) this.#sessionLeaseReleases.delete(sessionId);
		}
	}

	/** Return the event-stream handle bound to a lease owned by this Core, if any. */
	getSessionLeaseSession(sessionId: string): Session | undefined {
		return this.#sessionLeaseSessions.get(sessionId);
	}

	/** 当前实例是否持有该会话租约。 */
	hasSessionLease(sessionId: string): boolean {
		return this.#sessionLeases.has(sessionId);
	}

	/** 在租约保护下执行写操作；已有租约时复用，否则临时获取并在结束后释放。 */
	async #withSessionLease<T>(
		session: Session,
		operation: () => Promise<T>,
		options: { force?: boolean } = {},
	): Promise<T> {
		const id = session.meta.id;
		if (this.#disposed) throw new Error("Core is disposed");
		if (this.#sessionLeaseFailures.has(id))
			throw new Error("Session lease heartbeat failed; reopen the session to continue");
		const existing = this.#sessionLeases.get(id);
		this.#retainLease(id);
		try {
			if (existing) await existing;
			else {
				await this.acquireSessionLease(session, options);
				this.#deferredLeaseReleases.add(id);
				// 无租约期间其他进程可能已写入，必须先刷新 lastSeq。
				await this.#sessions.refresh(session);
			}
			return await operation();
		} finally {
			await this.#dropLeaseUse(id);
		}
	}

	/**
	 * 停止后台资源并释放全部租约：中止进行中的回合、清理心跳定时器。
	 * 宿主退出前必须调用；调用后仍可读取事件流，但新回合需要重新创建实例。
	 */
	async dispose(): Promise<void> {
		if (this.#disposed) return;
		this.#disposed = true;
		// 先中止在飞回合，再丢引用：否则工具/模型回调仍会向已释放租约的会话追加事件。
		for (const loop of this.#sessionLoops.values()) loop.abort("session");
		this.#sessionLoops.clear();
		this.#sessionPipelines.clear();
		await Promise.allSettled([...this.#memoryTasks]);
		await this.#backgroundTasks.dispose();
		await this.#subagentTasks.dispose();
		for (const [id, uses] of [...this.#leaseUses]) {
			this.#leaseUses.set(id, uses - 1);
			if (uses === 1 && this.#deferredLeaseReleases.delete(id)) this.#leaseUses.delete(id);
		}
		await Promise.allSettled([...this.#mcpManagers.values()].map((manager) => manager.close()));
		this.#mcpManagers.clear();
		// 回合返回时标题等写操作可能还在持有同一租约；等它们收尾后再关闭事件流。
		if (this.#leaseUses.size > 0)
			await new Promise<void>((resolve) => {
				this.#leasesIdle = resolve;
			});
		await Promise.allSettled(this.#sessionLeaseReleases.values());
		// 退出前把各会话的事件刷盘，避免最后一次合并窗口内的事件随进程一起丢。
		await Promise.allSettled(
			[...this.#sessionLeaseSessions.values()].map(async (session) => {
				await session.events.flushDurable();
				await session.events.close();
			}),
		);
		await Promise.allSettled([...this.#sessionLeases.keys()].map((id) => this.releaseSessionLease(id)));
	}

	/**
	 * 返回该项目最近活动的会话 ID；没有会话时返回 undefined。
	 * 顺序与 `listSessions` 一致（按最后活动时间升序），供 `--last` / 无参 `--resume` 使用。
	 */
	async latestSessionId(projectRoot: string): Promise<string | undefined> {
		const metas = await this.#sessions.list(projectRoot);
		return metas.at(-1)?.id;
	}

	/**
	 * 订阅会话的实时事件流；回调在事件落盘后按追加次序送达。
	 * @param session 目标会话。
	 * @param listener 事件回调。
	 * @returns 取消订阅函数。
	 */
	subscribeEvents(session: Session, listener: (event: EventRecord) => void): () => void {
		return session.events.subscribe(listener);
	}

	/**
	 * 按序回读会话事件；与 subscribeEvents 组合可实现「先补历史、再跟实时」。
	 * @param session 目标会话。
	 * @param options 可选的 seq 范围过滤。
	 */
	async readEvents(
		session: Session,
		options: { fromSeq?: number; toSeq?: number } = {},
	): Promise<readonly EventRecord[]> {
		return session.events.read(options);
	}

	/**
	 * 分页回读会话事件，供界面向上翻历史。
	 * @param session 目标会话。
	 * @param options beforeSeq 上界（不含）与条数上限。
	 */
	async readEventsPage(
		session: Session,
		options: { beforeSeq?: number; limit?: number } = {},
	): Promise<readonly EventRecord[]> {
		return session.events.readPage(options);
	}

	/** 读取输入替换后的生效对话，事件仍使用原始 seq。 */
	async readConversationEvents(session: Session): Promise<readonly EventRecord[]> {
		return (await session.events.readConversation()).events;
	}

	/** 先折叠整条对话，再按原始 seq 取 `beforeSeq` 之前最近的事件。 */
	async readConversationEventsPage(
		session: Session,
		options: { beforeSeq?: number; limit?: number } = {},
	): Promise<ConversationEventsPage> {
		const { events, revisionSeq, lastSeq } = await session.events.readConversation();
		const limit = Math.min(Math.max(options.limit ?? 200, 1), 500);
		const beforeSeq = options.beforeSeq ?? lastSeq + 1;
		let end = events.length;
		while (end > 0 && events[end - 1]!.seq >= beforeSeq) end -= 1;
		return { events: events.slice(Math.max(0, end - limit), end), revisionSeq, lastSeq };
	}

	/**
	 * 列出本地会话元数据，按最后活动时间升序（`updatedAt` 为事件流末条事件时间）；损坏目录被跳过。
	 * @param projectRoot 提供时只返回该项目的会话。
	 */
	async listSessions(projectRoot?: string): Promise<SessionMeta[]> {
		return this.#sessions.list(projectRoot);
	}

	/** List archived sessions across all project roots, filtering before applying pagination. */
	async listArchivedSessionsPage(
		options: {
			cursor?: number;
			limit?: number;
			query?: string;
			projectRoot?: string;
		} = {},
	): Promise<{ items: readonly SessionMeta[]; projects: readonly string[]; nextCursor?: number }> {
		const archived = (await this.#sessions.list()).filter((meta) => meta.archived);
		const projects = [...new Set(archived.map((meta) => meta.projectRoot))].sort((left, right) =>
			left.localeCompare(right),
		);
		const query = options.query?.trim().toLocaleLowerCase() ?? "";
		const normalizedProject =
			options.projectRoot === undefined ? undefined : normalizeProjectRoot(resolve(options.projectRoot));
		const filtered = archived
			.filter((meta) => normalizedProject === undefined || normalizeProjectRoot(meta.projectRoot) === normalizedProject)
			.filter((meta) => query.length === 0 || meta.title.toLocaleLowerCase().includes(query))
			.sort((left, right) => right.updatedAt.localeCompare(left.updatedAt) || left.id.localeCompare(right.id));
		const limit = Math.min(Math.max(options.limit ?? 50, 1), 100);
		const offset = Math.max(0, options.cursor ?? 0);
		const items = filtered.slice(offset, offset + limit);
		const next = offset + items.length;
		return { items, projects, ...(next < filtered.length ? { nextCursor: next } : {}) };
	}

	/**
	 * 分页列出会话：按最后活动时间倒序，支持关键词与归档过滤。
	 * @param projectRoot 工作区根目录。
	 * @param options cursor 偏移（上一页 nextCursor）、limit 1~100、query 标题关键词、includeArchived。
	 */
	async listSessionsPage(
		projectRoot: string,
		options: { cursor?: number; limit?: number; query?: string; includeArchived?: boolean } = {},
	): Promise<{ items: readonly SessionMeta[]; nextCursor?: number }> {
		const limit = Math.min(Math.max(options.limit ?? 50, 1), 100);
		const query = options.query?.trim().toLocaleLowerCase() ?? "";
		const all = (await this.#sessions.list(projectRoot))
			.filter((meta) => (options.includeArchived ?? false) || !meta.archived)
			.filter((meta) => query.length === 0 || meta.title.toLocaleLowerCase().includes(query))
			.reverse();
		const offset = Math.max(0, options.cursor ?? 0);
		const items = all.slice(offset, offset + limit);
		const next = offset + items.length;
		return { items, ...(next < all.length ? { nextCursor: next } : {}) };
	}

	/**
	 * 修改会话标题（append-only 事件 + 列表投影）。
	 * @throws 标题为空或会话被其他窗口占用时抛出错误。
	 */
	async renameSession(session: Session, title: string): Promise<void> {
		await this.#withSessionManagement(session.meta.id, async (current) => {
			await this.#sessions.rename(current, title);
		});
	}

	/** 归档或取消归档会话。 */
	async archiveSession(session: Session, archived: boolean): Promise<void> {
		await this.#withSessionManagement(session.meta.id, async (current) => {
			await this.#sessions.archive(current, archived);
		});
	}

	/** Restore an archived session after verifying its event-derived state under the write lease. */
	async restoreArchivedSession(sessionSpec: string): Promise<Session> {
		const sessionId = await this.#sessions.resolveIdForMutation(sessionSpec);
		return this.#withSessionManagement(sessionId, async (session) => {
			if (!session.meta.archived) throw new SessionNotArchivedError();
			await this.#sessions.archive(session, false);
			return session;
		});
	}

	/** Delete a session only if it remains archived while the session lease is held. */
	async deleteArchivedSession(sessionSpec: string): Promise<Session> {
		const sessionId = await this.#sessions.resolveIdForMutation(sessionSpec);
		const session = await this.#withSessionManagement(sessionId, async (current) => {
			if (!current.meta.archived) throw new SessionNotArchivedError();
			await this.#sessions.delete(sessionId);
			this.#sessionApprovedScopes.delete(sessionId);
			this.#backgroundTasks.forgetSession(sessionId);
			this.#subagentTasks.forgetSession(sessionId);
			return current;
		});
		await this.releaseSessionLease(sessionId);
		return session;
	}

	#assertSessionIdle(sessionId: string): void {
		if (this.#sessionRuns.has(sessionId) || this.#sessionLoops.has(sessionId)) {
			throw new Error("Session is busy");
		}
	}

	async #withSessionManagement<T>(
		sessionId: string,
		operation: (session: Session) => Promise<T>,
		options: { force?: boolean } = {},
	): Promise<T> {
		const previous = this.#sessionManagementQueues.get(sessionId) ?? Promise.resolve();
		let release!: () => void;
		const queued = new Promise<void>((resolve) => {
			release = resolve;
		});
		const tail = previous.then(() => queued);
		this.#sessionManagementQueues.set(sessionId, tail);
		try {
			await previous.catch(() => undefined);
			this.#assertSessionIdle(sessionId);
			const session = this.#sessionLeaseSessions.get(sessionId) ?? (await this.#sessions.openForMutation(sessionId));
			if (session.meta.id !== sessionId) throw new Error("A full session ID is required");
			this.#sessionManagementActive.add(sessionId);
			try {
				return await this.#withSessionLease(
					session,
					async () => {
						// 取租约期间别的入口可能启动了回合，落盘前再确认一次。
						this.#assertSessionIdle(sessionId);
						if (this.#backgroundTasks.hasRunning(sessionId) || this.#subagentTasks.hasRunning(sessionId)) {
							throw new Error("Session has running background tasks");
						}
						await this.#sessions.refresh(session);
						return await operation(session);
					},
					options,
				);
			} finally {
				this.#sessionManagementActive.delete(sessionId);
			}
		} finally {
			release();
			if (this.#sessionManagementQueues.get(sessionId) === tail) this.#sessionManagementQueues.delete(sessionId);
		}
	}

	/**
	 * 批量删除会话；单个失败不阻断其余删除。
	 * @param sessionIds 目标会话 ID 列表。
	 * @param options force 强制接管被其他窗口占用的会话。
	 * @returns 成功与失败清单。
	 */
	async deleteSessions(
		sessionIds: readonly string[],
		options: { force?: boolean } = {},
	): Promise<{ deleted: readonly string[]; failed: readonly { id: string; error: string }[] }> {
		const deleted: string[] = [];
		const failed: { id: string; error: string }[] = [];
		for (const id of sessionIds) {
			try {
				await this.#withSessionManagement(
					id,
					async () => {
						await this.#closeSessionEvents(id);
						await this.#sessions.delete(id);
						this.#sessionApprovedScopes.delete(id);
						this.#backgroundTasks.forgetSession(id);
						this.#subagentTasks.forgetSession(id);
					},
					options,
				);
				deleted.push(id);
			} catch (error) {
				failed.push({ id, error: error instanceof Error ? error.message : String(error) });
			}
		}
		return { deleted, failed };
	}

	/**
	 * 清理从未产生对话活动的新建会话；目录随删除直接销毁，不进入会话列表。
	 * @param sessionId 目标会话 ID。
	 * @returns 是否确实清理；有活跃运行或已有对话活动时返回 false。
	 * @throws 会话不存在或事件流损坏（seq 不连续）时抛出错误。
	 */
	async discardEmptySession(sessionId: string): Promise<boolean> {
		return this.#withSessionManagement(sessionId, async (session) => {
			const events = await session.events.read();
			// 模式切换不算对话活动；改名/归档是用户显式动作，保留会话。
			const hasActivity = events.some((event) => !["session.created", "mode.switched"].includes(event.type));
			if (hasActivity) return false;
			await this.#sessions.delete(sessionId);
			this.#sessionApprovedScopes.delete(sessionId);
			this.#backgroundTasks.forgetSession(sessionId);
			this.#subagentTasks.forgetSession(sessionId);
			return true;
		});
	}

	/**
	 * 删除会话：会话目录直接销毁，不可恢复。
	 * @throws 会话不存在或仍有活跃运行时抛出错误。
	 */
	async deleteSession(sessionId: string): Promise<void> {
		await this.#withSessionManagement(sessionId, async () => {
			await this.#closeSessionEvents(sessionId);
			await this.#sessions.delete(sessionId);
			this.#sessionApprovedScopes.delete(sessionId);
			this.#backgroundTasks.forgetSession(sessionId);
			this.#subagentTasks.forgetSession(sessionId);
		});
		await this.releaseSessionLease(sessionId);
	}

	/**
	 * 回滚会话最近一次文件变更（单步回滚）；回滚本身会追加反向快照，可再次回滚。
	 * @throws 会话无快照记录或快照对象损坏时抛出错误。
	 */
	async rollbackStep(session: Session, options: { readonly dryRun?: boolean } = {}): Promise<RollbackPlan> {
		return this.#withSessionLease(session, async () => {
			const pipeline = await this.createPipeline({
				session,
				projectRoot: this.#workspaceRootOf(session),
				roots: this.#workspaceRootsOf(session),
				mode: session.meta.mode,
			});
			return await pipeline.rollbackStep(options);
		});
	}

	/**
	 * 回滚整个会话的全部文件变更（整任务回滚）；回滚本身会追加反向快照，可再次回滚。
	 * @throws 会话无快照记录或快照对象损坏时抛出错误。
	 */
	async rollbackTask(session: Session, options: { readonly dryRun?: boolean } = {}): Promise<RollbackPlan> {
		return this.#withSessionLease(session, async () => {
			const pipeline = await this.createPipeline({
				session,
				projectRoot: this.#workspaceRootOf(session),
				roots: this.#workspaceRootsOf(session),
				mode: session.meta.mode,
			});
			return await pipeline.rollbackTask(options);
		});
	}

	/**
	 * 读取会话最近一个可恢复的检查点：最后一条 after/rollback 快照记录。
	 * @returns 检查点 id、事件序号、写入时间与涉及的文件；无记录时返回 undefined。
	 */
	async latestCheckpoint(
		session: Session,
	): Promise<{ id: string; seq: number; ts?: string; files: readonly SnapshotFile[] } | undefined> {
		const records = await this.#snapshots.readRecords(session.meta.id);
		const record = [...records].reverse().find((entry) => entry.phase !== "before");
		if (!record) return undefined;
		return {
			id: record.id,
			seq: record.seq,
			...(record.ts === undefined ? {} : { ts: record.ts }),
			files: record.files,
		};
	}

	/** 列出所有可恢复检查点（按事件顺序）。 */
	async listCheckpoints(
		session: Session,
	): Promise<readonly { id: string; seq: number; ts?: string; phase: string; files: readonly SnapshotFile[] }[]> {
		const records = await this.#snapshots.readRecords(session.meta.id);
		return records
			.filter((record) => record.phase !== "before")
			.map((record) => ({
				id: record.id,
				seq: record.seq,
				...(record.ts === undefined ? {} : { ts: record.ts }),
				phase: record.phase,
				files: record.files,
			}));
	}

	/**
	 * 恢复到指定检查点：把该记录涉及文件的 before 状态写回，并追加反向快照与 rollback.done 事件。
	 * @param session 目标会话。
	 * @param id 检查点 id（快照记录 id）。
	 * @returns 恢复与删除的文件数。
	 * @throws 检查点不存在或快照对象损坏时抛出错误。
	 */
	async restoreCheckpoint(
		session: Session,
		id: string,
		options: { readonly dryRun?: boolean } = {},
	): Promise<{ restored: number; removed: number }> {
		return this.#withSessionLease(session, async () => {
			const pipeline = await this.createPipeline({
				session,
				projectRoot: this.#workspaceRootOf(session),
				roots: this.#workspaceRootsOf(session),
				mode: session.meta.mode,
			});
			return await pipeline.restoreCheckpoint(id, options);
		});
	}

	/**
	 * 从源会话分叉出新会话（复制截止到 uptoSeq 的事件）；源会话不受影响。
	 * @param source 源会话。
	 * @param uptoSeq 复制到的事件序号；缺省复制全部。
	 * @returns 新会话与复制的事件条数。
	 */
	async forkSession(source: Session, uptoSeq?: number): Promise<{ session: Session; copied: number }> {
		return this.#withSessionLease(source, async () => {
			const events = await source.events.read();
			const lastSeq = events.at(-1)?.seq ?? 0;
			const limit = uptoSeq === undefined ? lastSeq : Math.max(0, Math.min(uptoSeq, lastSeq));
			const attachmentIds = new Set(
				events
					.filter((event) => event.seq > 1 && event.seq <= limit)
					.flatMap((event) => {
						if (event.type === "user.input" || event.type === "tool.result") return event.payload.images ?? [];
						return [];
					})
					.map((image) => image.attachmentId),
			);
			const forked = await this.#sessions.fork(source, uptoSeq);
			try {
				await Promise.all(
					[...attachmentIds].map(async (attachmentId) => {
						const content = await this.#attachments.get(source.directory, attachmentId);
						await this.#attachments.put(forked.session.directory, attachmentId, content);
					}),
				);
				return forked;
			} catch (error) {
				await this.#sessions.delete(forked.session.meta.id).catch(() => undefined);
				throw error;
			}
		});
	}

	/**
	 * 读取指定 seq 的文件变更快照内容，供端侧渲染 Diff 预览。
	 * @throws seq 对应事件不是 file.changed 或快照对象缺失时抛出错误。
	 */
	async readFileChange(sessionId: string, seq: number): Promise<FileChangeContent> {
		const session = await this.#sessions.open(sessionId);
		const event = (await session.events.read()).find((record) => record.seq === seq);
		if (!event || event.type !== "file.changed") throw new Error(`No file change event at seq ${seq}`);
		const before = event.payload.before ? await this.#snapshots.get(event.payload.before) : null;
		const after = event.payload.after ? await this.#snapshots.get(event.payload.after) : null;
		return { seq, path: event.payload.path, op: event.payload.op, before, after };
	}

	/**
	 * 计算指定文件变更快照的行级 Diff，供界面 Diff 页渲染。
	 * 二进制与超大内容降级为整体替换，不抛错。
	 * @param sessionId 目标会话 ID。
	 * @param seq file.changed 事件序号。
	 */
	async diffChange(sessionId: string, seq: number): Promise<FileChangeDiff> {
		const change = await this.readFileChange(sessionId, seq);
		const before = decodeDiffText(change.before);
		const after = decodeDiffText(change.after);
		const diff = diffLines(before.text, after.text, {
			binary: before.binary || after.binary,
			beforeBytes: before.bytes,
			afterBytes: after.bytes,
		});
		return { seq, path: change.path, op: change.op, ...diff };
	}

	/**
	 * 会话级变更汇总：按 path 去重的净变化（首个 before → 末个 after），批量计算增删行。
	 *
	 * 只读取一次事件流，避免逐文件调用 diffChange 带来的重复读取；单个文件的快照缺失
	 * 或损坏时跳过该文件，不影响整体统计。二进制/超大文件沿用 diffLines 的降级行为。
	 */
	async changeStats(sessionId: string): Promise<ChangeStats> {
		const session = await this.#sessions.open(sessionId);
		const events = await session.events.read();
		const entries = events.flatMap((event) =>
			event.type === "file.changed"
				? [{ path: event.payload.path, before: event.payload.before, after: event.payload.after }]
				: [],
		);
		return summarizeChangeStats(entries, (hash) => this.#snapshots.get(hash));
	}

	/**
	 * 读取脱敏的模型目录与当前选择；不含密钥。
	 * @param projectRoot 配置解析的项目根目录；缺省时仅用全局层。
	 */
	async listModels(projectRoot?: string): Promise<ModelCatalog> {
		const loaded = await this.#getConfig(projectRoot ? resolve(projectRoot) : "");
		const providers = Object.entries(loaded.providers.providers).map(([name, provider]) => ({
			name,
			models: provider.models.map((model) => ({
				id: model.id,
				...(model.name ? { name: model.name } : {}),
				maxTokens: model.maxTokens,
				...(model.contextWindow ? { contextWindow: model.contextWindow } : {}),
				reasoning: model.reasoning,
				...(model.reasoningEfforts === undefined ? {} : { reasoningEfforts: model.reasoningEfforts }),
				input: model.input,
				...(model.capabilities === undefined ? {} : { capabilities: model.capabilities }),
			})),
		}));
		const selected =
			loaded.config.provider && loaded.config.model
				? { provider: loaded.config.provider, model: loaded.config.model }
				: undefined;
		return { providers, ...(selected ? { selected } : {}) };
	}

	/**
	 * 读取会话的当前模型选择：会话内 `/model` 覆盖优先，否则回退到配置选择。
	 * @throws 配置无效时抛出错误。
	 */
	async getSelectedModel(session: Session): Promise<{ provider: string; model: string } | undefined> {
		const sessionId = session.meta.id;
		const loaded = await this.#getConfig(resolve(session.meta.projectRoot));
		const override = this.#sessionModels.get(sessionId);
		if (override !== undefined) {
			if (isRegisteredModel(loaded, override.provider, override.model)) return override;
			// 供应商删除/重命名后覆盖可能指向已不存在的模型；模型与档位一起回落全局默认。
			this.#sessionModels.delete(sessionId);
			this.#sessionEfforts.delete(sessionId);
		}
		return loaded.config.provider &&
			loaded.config.model &&
			isRegisteredModel(loaded, loaded.config.provider, loaded.config.model)
			? { provider: loaded.config.provider, model: loaded.config.model }
			: undefined;
	}

	/**
	 * 选择会话后续请求使用的推理强度；只作用于当前进程内的该会话，不写回配置文件。
	 * @param session 目标会话。
	 * @param effort Core 支持的推理档位之一。
	 * @throws 档位不在允许集合时抛出错误。
	 */
	selectEffort(session: Session, effort: ReasoningEffort): void {
		if (!REASONING_EFFORTS.has(effort)) throw new Error(`Unknown reasoning effort: ${effort}`);
		this.#sessionEfforts.set(session.meta.id, effort);
	}

	/** 读取会话内已切换的推理强度；未切换时返回 undefined，由配置默认值生效。 */
	getSelectedEffort(session: Session): ReasoningEffort | undefined {
		return this.#sessionEfforts.get(session.meta.id);
	}

	/**
	 * 选择会话后续工具调用使用的审批档位；仅作用于当前进程内的该会话，不写回配置文件。
	 * @param session 目标会话。
	 * @param mode ask | auto | yolo 三档之一。
	 * @throws 档位不在允许集合时抛出错误。
	 */
	setSessionApproval(session: Session, mode: ApprovalMode): void {
		if (!APPROVAL_MODES.has(mode)) throw new Error(`Unknown approval mode: ${mode}`);
		const sessionId = session.meta.id;
		this.#sessionApprovals.set(sessionId, mode);
		// 运行中切换：把新档位推给当前回合的管线，后续工具调用立即按新档位审批；
		// 已经挂起或正在执行的调用不受影响（setPolicy 的语义）。
		this.#sessionPipelines.get(sessionId)?.setPolicy(session.meta.mode, mode);
	}

	/** 读取会话内已切换的审批档位；未切换时返回 undefined，由配置默认值生效。 */
	getSelectedApproval(session: Session): ApprovalMode | undefined {
		return this.#sessionApprovals.get(session.meta.id);
	}

	/** 覆盖会话沙箱配置；只影响当前进程中的后续运行，不写回配置文件。 */
	setSessionSandbox(session: Session, override: SessionSandboxOverride): void {
		if (!SANDBOX_MODES.has(override.mode)) throw new Error(`Unknown sandbox mode: ${override.mode}`);
		this.#sessionSandboxes.set(session.meta.id, {
			enabled: override.enabled,
			mode: override.mode,
		});
	}

	/** 读取会话内沙箱覆盖；未覆盖时返回 undefined。 */
	getSelectedSandbox(session: Session): SessionSandboxOverride | undefined {
		return this.#sessionSandboxes.get(session.meta.id);
	}

	/** 手动触发生命周期 hooks；CLI 用它包住会话启动与结束。 */
	async runHooks(event: HookEventName, input: HookTriggerInput): Promise<HookOutcome> {
		const projectRoot = input.projectRoot;
		const hookInput: HookInput = {
			...input,
			event,
			projectRoot,
			cwd: input.cwd ?? projectRoot,
			timestamp: input.timestamp ?? new Date().toISOString(),
		};
		return this.#hooks.run(event, hookInput, input.signal);
	}

	/**
	 * 打开或关闭会话的计划模式：只读叠加层，write/shell 工具直接拒绝，并注入 plan 工具。
	 * 仅作用于当前进程内的该会话，不写入会话元数据。
	 * @param session 目标会话。
	 * @param enabled 是否进入计划模式。
	 */
	setSessionPlan(session: Session, enabled: boolean): void {
		if (enabled && this.#sessionSpecs.has(session.meta.id)) throw new Error("Leave the spec before entering plan mode");
		if (enabled) this.#sessionPlans.set(session.meta.id, session.events.lastSeq);
		else this.#sessionPlans.delete(session.meta.id);
	}

	/** 会话当前是否处于计划模式。 */
	isSessionPlan(session: Session): boolean {
		return this.#sessionPlans.has(session.meta.id);
	}

	/** 进入计划模式时的事件序号；用于只认这次激活之后提交的计划。 */
	planSinceSeq(session: Session): number | undefined {
		return this.#sessionPlans.get(session.meta.id);
	}

	/**
	 * 批准当前待批准计划：把最后一次提交写成 Markdown 落盘，追加 `plan.approved` 事件并退出计划模式。
	 *
	 * 正文事实源是事件流（重启后仍可重放）；写盘成功才清状态。返回文档相对路径与实现指令，
	 * 指令由宿主作为下一条用户消息发出。
	 * @param session 目标会话。
	 * @returns 计划文档项目相对路径与交给模型的实现指令。
	 * @throws 没有进行中的 plan、会话忙或计划模式激活后尚无提交时抛出错误。
	 */
	async approvePlan(session: Session): Promise<{ path: string; prompt: string }> {
		const sessionId = session.meta.id;
		const sinceSeq = this.#sessionPlans.get(sessionId);
		if (sinceSeq === undefined) throw new Error("No plan is in progress");
		this.#assertSessionIdle(sessionId);
		const events = await session.events.read();
		const submission = latestPlanSubmission(events, sinceSeq);
		if (submission === undefined) throw new Error("Nothing has been submitted for approval yet");
		const stem = planFileStem(submission.text, submission.seq);
		await writePlanDocument(session.meta.projectRoot, stem, submission.text);
		const path = planRelativePath(stem);
		await session.events.append({
			type: "plan.approved",
			corr: submission.toolCallId,
			payload: { toolCallId: submission.toolCallId, path },
		});
		this.#sessionPlans.delete(sessionId);
		return { path, prompt: planImplementationPrompt(path, submission.text) };
	}

	/**
	 * 开始一个新的 spec（规格驱动：需求 → 设计 → 任务逐段产出、逐段确认）。
	 *
	 * 只建立会话级状态并创建规格目录；首条产出由宿主把目标文本作为用户输入发起。
	 * @param session 目标会话。
	 * @param goal 规格目标（用户输入原文，用于派生目录名）。
	 * @returns 分配的规格目录名。
	 * @throws 目标为空、计划模式开启或已有进行中的 spec 时抛出错误。
	 */
	async startSpec(session: Session, goal: string): Promise<{ slug: string }> {
		const sessionId = session.meta.id;
		if (goal.trim().length === 0) throw new Error("Spec goal is required");
		if (this.#sessionPlans.has(sessionId)) throw new Error("Exit plan mode before starting a spec");
		if (this.#sessionSpecs.has(sessionId)) throw new Error("A spec is already in progress; leave it first");
		const slug = await allocateSpecSlug(session.meta.projectRoot, goal, this.#options.now);
		await ensureSpecDirectory(session.meta.projectRoot, slug);
		this.#sessionSpecs.set(sessionId, { slug, stage: "requirements" });
		return { slug };
	}

	/**
	 * 恢复既有 spec：从磁盘文档推断进行到的阶段并设置会话级状态。
	 * 三份文档齐备时不再进入编写叠加层，直接返回实现指令。
	 * @param session 目标会话。
	 * @param name 规格目录名（用户输入，先过形态校验）。
	 * @returns 规格目录名、阶段与交给模型的继续指令。
	 * @throws 名称非法、规格不存在、计划模式开启或已有进行中的 spec 时抛出错误。
	 */
	async resumeSpec(session: Session, name: string): Promise<{ slug: string; stage: SpecProgress; prompt: string }> {
		const sessionId = session.meta.id;
		if (this.#sessionPlans.has(sessionId)) throw new Error("Exit plan mode before resuming a spec");
		if (this.#sessionSpecs.has(sessionId)) throw new Error("A spec is already in progress; leave it first");
		const slug = assertSpecSlug(name);
		if (!(await specExists(session.meta.projectRoot, slug))) throw new Error(`Unknown spec: ${slug}`);
		const stage = await inferSpecProgress(session.meta.projectRoot, slug);
		if (stage === "implementation") return { slug, stage, prompt: specImplementationPrompt(slug) };
		this.#sessionSpecs.set(sessionId, { slug, stage });
		return { slug, stage, prompt: specStagePrompt(slug, stage) };
	}

	/** 离开 spec 编写叠加层；已批准的文档保留在磁盘上。返回此前是否有进行中的 spec。 */
	leaveSpec(session: Session): boolean {
		return this.#sessionSpecs.delete(session.meta.id);
	}

	/** 会话当前进行中的 spec；未激活时返回 undefined。 */
	getActiveSpec(session: Session): { readonly slug: string; readonly stage: SpecStage } | undefined {
		const active = this.#sessionSpecs.get(session.meta.id);
		return active === undefined ? undefined : { ...active };
	}

	/**
	 * 批准当前阶段的规格文档：把最后一次提交的正文写入磁盘并推进阶段。
	 *
	 * 提交的事实源是事件流（重启后点击旧的提交卡也走同一条路径）；写盘成功才推进状态，
	 * 失败时阶段不动、可直接重试。tasks 之后进入实现：叠加层关闭，返回实现指令。
	 * @param session 目标会话。
	 * @returns 规格目录名、下一阶段（或 "implementation"）与交给模型的继续指令。
	 * @throws 没有进行中的 spec、会话忙或该阶段尚无提交时抛出错误。
	 */
	async approveSpecStage(session: Session): Promise<{ slug: string; nextStage: SpecProgress; prompt: string }> {
		const sessionId = session.meta.id;
		const active = this.#sessionSpecs.get(sessionId);
		if (active === undefined) throw new Error("No spec is in progress");
		this.#assertSessionIdle(sessionId);
		const events = await session.events.read();
		const content = latestSpecSubmission(events, active.stage);
		if (content === undefined) throw new Error(`Nothing has been submitted for the ${active.stage} stage yet`);
		await writeSpecDocument(session.meta.projectRoot, active.slug, active.stage, content);
		const next = nextSpecStage(active.stage);
		if (next === undefined) {
			this.#sessionSpecs.delete(sessionId);
			return { slug: active.slug, nextStage: "implementation", prompt: specImplementationPrompt(active.slug) };
		}
		this.#sessionSpecs.set(sessionId, { slug: active.slug, stage: next });
		return { slug: active.slug, nextStage: next, prompt: specStagePrompt(active.slug, next) };
	}

	/**
	 * 为会话选择后续 runSession 使用的模型；仅作用于当前进程内的该会话，不写入配置文件。
	 * @throws 供应商或模型不在注册表中时抛出错误。
	 */
	async selectModel(session: Session, provider: string, model: string): Promise<void> {
		assertRegisteredModel(await this.#getConfig(resolve(session.meta.projectRoot)), provider, model);
		this.#sessionModels.set(session.meta.id, { provider, model });
	}

	/**
	 * 把全局默认模型选择写回 `~/.moros/config.toml`（provider 与 model 键）。
	 *
	 * 校验规则与 selectModel 一致：供应商与模型必须存在于注册表。会话内覆盖不受影响，
	 * 本次运行仍以会话选择优先；写回后失效配置缓存，后续读取立即可见，重启与新会话
	 * 都从这份默认开始。
	 * @throws 供应商或模型不在注册表中，或配置文件不可读/写回失败时抛出错误。
	 */
	async setDefaultModel(provider: string, model: string): Promise<void> {
		// 与设置页写操作共用同一队列：两者都是 config.toml 的读-改-写，并发会互相覆盖。
		await this.#withSettingsWrite(async () => {
			assertRegisteredModel(await this.#getConfig(""), provider, model);
			await updateGlobalConfig({ provider, model }, { homeDir: this.#homeDir });
			this.#loadedConfigs.clear();
		});
	}

	/**
	 * 把全局默认推理强度写回 `~/.moros/config.toml`（reasoning_effort 键）。
	 *
	 * 会话内覆盖（selectEffort）不受影响；写回后失效配置缓存，重启与新会话都从这份
	 * 默认开始。仅 reasoning=true 的模型实际生效，与配置加载口径一致。
	 * @throws 档位不在允许集合，或配置文件不可读/写回失败时抛出错误。
	 */
	async setDefaultEffort(effort: ReasoningEffort): Promise<void> {
		if (!REASONING_EFFORTS.has(effort)) throw new Error(`Unknown reasoning effort: ${effort}`);
		// 同 setDefaultModel：与设置页写操作串行，避免并发读-改-写丢更新。
		await this.#withSettingsWrite(async () => {
			await updateGlobalConfig({ reasoningEffort: effort }, { homeDir: this.#homeDir });
			this.#loadedConfigs.clear();
		});
	}

	/**
	 * 返回脱敏的三层合并配置摘要，供 `/config` 等只读展示；不含密钥。
	 * @param projectRoot 配置解析的项目根目录；缺省时仅用全局层。
	 */
	async getConfigSummary(projectRoot?: string): Promise<Record<string, unknown>> {
		const loaded = await this.#getConfig(projectRoot ? resolve(projectRoot) : "");
		return {
			provider: loaded.config.provider,
			model: loaded.config.model,
			approval: loaded.config.approval,
			reasoningEffort: loaded.config.reasoningEffort,
			shellPath: loaded.config.shellPath,
			httpProxy: loaded.config.httpProxy,
			memory: loaded.config.memory,
			limits: loaded.config.limits,
			retry: loaded.config.retry,
			compaction: loaded.config.compaction,
			ui: loaded.config.ui,
			providers: Object.keys(loaded.providers.providers),
			mcpServers: loaded.config.mcpServers.map((server) => ({
				name: server.name,
				type: server.type,
				enabled: !server.disabled,
			})),
			skipped: loaded.skipped,
		};
	}

	/** 读取全局设置快照（密钥脱敏），供设置页渲染。 */
	async getSettings(): Promise<SettingsSnapshot> {
		return readSettings(this.#homeDir);
	}

	/**
	 * 写回全局设置补丁并失效配置缓存。
	 * @throws 补丁不合法或配置文件损坏时抛出错误。
	 */
	async updateSettings(patch: SettingsPatch): Promise<SettingsSnapshot> {
		return this.#withSettingsWrite(async () => {
			const snapshot = await writeSettings(this.#homeDir, patch);
			this.#loadedConfigs.clear();
			return snapshot;
		});
	}

	/** 串行执行全局配置写操作，避免并发读-改-写丢失更新。 */
	async #withSettingsWrite<T>(operation: () => Promise<T>): Promise<T> {
		let result!: T;
		const run = this.#settingsWrites.then(async () => {
			result = await operation();
		});
		this.#settingsWrites = run.then(
			() => undefined,
			() => undefined,
		);
		await run;
		return result;
	}

	/** 读取供应商原始密钥表达式（`${ENV}` / `!command` 原样返回）。 */
	async revealProviderSecret(name: string): Promise<string> {
		return revealProviderSecret(this.#homeDir, name);
	}

	/**
	 * 读取供应商 `/models` 接口的可用模型；未提供 API Key 时复用已保存供应商的密钥。
	 * @throws Base URL/密钥缺失、供应商不存在、请求失败或响应无法解析时。
	 */
	async discoverModels(input: DiscoverModelsRequest): Promise<readonly DiscoveredModel[]> {
		let apiKey = input.apiKey?.trim() ?? "";
		if (apiKey.length === 0) {
			if (input.providerName === undefined) throw new Error("请先填写 API Key");
			apiKey = (await revealProviderSecret(this.#homeDir, input.providerName)).trim();
			if (apiKey.length === 0) throw new Error("请先填写 API Key");
		}
		return discoverProviderModels({
			api: input.api,
			baseUrl: input.baseUrl,
			apiKey,
			...(input.timeoutMs === undefined ? {} : { timeoutMs: input.timeoutMs }),
		});
	}

	/**
	 * 按模型 ID 查询 models.dev 元数据用于回填表单。
	 * 优先读本地缓存，缓存过期时后台刷新；命中失败返回 null，不影响用户手填。
	 */
	async lookupModelMetadata(id: string): Promise<CatalogModelMetadata | null> {
		return lookupModelMetadataInCatalog(id, { cachePath: join(this.#homeDir, "model-catalog.json") });
	}

	/**
	 * 用当前表单中的供应商配置向指定模型发一条最小请求，验证连通性。
	 * 复用已保存供应商密钥（当未直接提供 apiKey 时）；不写入配置、不进入会话事件流。
	 * @returns 测试结果：成功时带回包预览，失败时带已脱敏的错误原因。
	 */
	async testModel(input: TestModelRequest): Promise<TestModelResult> {
		const started = Date.now();
		let apiKey = input.apiKey?.trim() ?? "";
		if (apiKey.length === 0) {
			if (input.providerName === undefined) {
				return { ok: false, durationMs: Date.now() - started, error: "请先填写 API Key" };
			}
			try {
				apiKey = (await revealProviderSecret(this.#homeDir, input.providerName)).trim();
			} catch (error) {
				return {
					ok: false,
					durationMs: Date.now() - started,
					error: error instanceof Error ? error.message : String(error),
				};
			}
			if (apiKey.length === 0) {
				return { ok: false, durationMs: Date.now() - started, error: "请先填写 API Key" };
			}
		}
		const client = this.#createLlmClient({ maxRetries: 0, maxDelayMs: 0 });
		// 测试请求与实际对话保持一致：带上全局客户端标识与所测供应商的 headers。
		const loaded = await this.#getConfig("");
		const providerHeaders: Record<string, string> = {};
		const provider = input.providerName === undefined ? undefined : loaded.providers.providers[input.providerName];
		for (const [name, value] of Object.entries(provider?.headers ?? {})) {
			providerHeaders[name] = await resolveSecret(value, {
				runCommand: runSecretCommand,
				...(this.#options.env ? { env: this.#options.env } : {}),
			});
		}
		try {
			const response = await client.complete({
				provider: input.providerName ?? "test",
				model: input.modelId,
				api: input.api,
				baseUrl: input.baseUrl,
				...(input.httpProxy ? { httpProxy: input.httpProxy } : {}),
				apiKey,
				...requestClientHeaders(providerHeaders, loaded.config.clientIdentity),
				...(input.timeoutMs === undefined ? {} : { timeoutMs: input.timeoutMs }),
				maxTokens: 16,
				reasoningEffort: "off",
				messages: [{ role: "user", content: "Reply with OK." }],
			});
			const text = response.text.trim().slice(0, 200);
			return { ok: true, durationMs: Date.now() - started, ...(text.length > 0 ? { text } : {}) };
		} catch (error) {
			return {
				ok: false,
				durationMs: Date.now() - started,
				error: error instanceof Error ? error.message : String(error),
			};
		}
	}

	/** 新增或更新供应商；`apiKey: "***"` 保留原密钥。 */
	async upsertProvider(name: string, draft: ProviderDraft): Promise<SettingsSnapshot> {
		return this.#withSettingsWrite(async () => {
			const snapshot = await upsertProvider(this.#homeDir, name, draft);
			this.#loadedConfigs.clear();
			return snapshot;
		});
	}

	/** 删除供应商。 */
	async deleteProvider(name: string): Promise<SettingsSnapshot> {
		return this.#withSettingsWrite(async () => {
			const snapshot = await deleteProvider(this.#homeDir, name);
			this.#loadedConfigs.clear();
			return snapshot;
		});
	}

	/** 重命名供应商，保留原配置（含密钥与 headers）。 */
	async renameProvider(from: string, to: string): Promise<SettingsSnapshot> {
		return this.#withSettingsWrite(async () => {
			const snapshot = await renameProvider(this.#homeDir, from, to);
			this.#loadedConfigs.clear();
			return snapshot;
		});
	}

	/**
	 * 校验并读取本地图片为会话附件输入；不缩放、不转码。
	 * @throws 文件缺失、格式不支持或边长超过 2000 像素时抛出错误。
	 */
	async prepareImage(projectRoot: string, path: string): Promise<SessionImageInput> {
		return prepareImageFile(projectRoot, path);
	}

	/**
	 * 抓取网络图片并校验（用户显式粘贴/拖入 URL 时调用）。
	 * @param url http/https 图片地址。
	 * @returns 标准 Base64 数据、像素尺寸与来源 URL。
	 * @throws 目标为私网地址、HTTP 失败、超出体积或格式不受支持时抛出英文错误。
	 */
	async prepareImageUrl(url: string): Promise<SessionImageInput> {
		return prepareImageFromUrl(url, this.#options.fetch ? { fetch: this.#options.fetch } : {});
	}

	/**
	 * 校验内存图片字节（粘贴/拖拽）；与文件入口同一套格式与尺寸规则。
	 * @param bytes PNG/JPEG/WebP/GIF 原始字节。
	 */
	prepareImageBytes(bytes: Buffer): SessionImageInput {
		return prepareImageBuffer(bytes);
	}

	/**
	 * 读取历史输入图片附件，供界面渲染对话记录。
	 * @param sessionId 目标会话 ID。
	 * @param attachmentId user.input 事件里记录的附件 ID。
	 * @returns 标准 Base64 数据与原始元数据。
	 * @throws 附件缺失或 ID 非法时抛出错误。
	 */
	async readAttachment(
		sessionId: string,
		attachmentId: string,
	): Promise<{
		attachmentId: string;
		mediaType: UserInputImage["mediaType"];
		width: number;
		height: number;
		data: string;
	}> {
		const session = await this.#sessions.open(sessionId);
		const events = await session.events.read();
		let meta: UserInputImage | undefined;
		for (const event of events) {
			if (event.type !== "user.input" && event.type !== "tool.result") continue;
			meta = event.payload.images?.find((image) => image.attachmentId === attachmentId);
			if (meta) break;
		}
		if (!meta) throw new Error(`Unknown attachment: ${attachmentId}`);
		const bytes = await this.#attachments.get(session.directory, attachmentId);
		return {
			attachmentId,
			mediaType: meta.mediaType,
			width: meta.width,
			height: meta.height,
			data: bytes.toString("base64"),
		};
	}

	/** 创建共享统一管线的工具执行器。 */
	async createPipeline(options: {
		readonly session: Session;
		readonly projectRoot: string;
		/** 全部可访问的沙箱根；缺省只有 projectRoot。 */
		readonly roots?: readonly string[];
		readonly mode: Mode;
		readonly approval?: "ask" | "auto" | "yolo";
		readonly tools?: ReturnType<typeof createBuiltinTools>;
		/** 只读叠加层：true 为计划模式，"spec" 为 spec 工作流（write/shell 直接拒绝）。 */
		readonly plan?: boolean | "spec";
		/** 工具实时输出回调。 */
		readonly onToolOutput?: (toolCallId: string, chunk: string) => void;
	}): Promise<ToolPipeline> {
		const projectRoot = resolve(options.projectRoot);
		const roots = options.roots === undefined ? undefined : normalizeWorkspaceRoots(projectRoot, options.roots);
		const config = await this.#getConfig(projectRoot);
		// 会话内 /model 的切换只存在于内存，这里合并进来：辅助模型的「缺省复用主模型」
		// 必须跟随当前会话实际在用的模型，而不是配置文件里的默认值
		const selected = this.#sessionModels.get(options.session.meta.id);
		const effective: AppConfig = {
			...config.config,
			...(selected === undefined ? {} : { provider: selected.provider, model: selected.model }),
		};
		const tools =
			options.tools ??
			createBuiltinTools({
				...(effective.shellPath ? { shellPath: effective.shellPath } : {}),
				proxyMode: effective.proxyMode,
				...(effective.httpProxy ? { httpProxy: effective.httpProxy } : {}),
			});
		const approval = options.approval ?? effective.approval;
		// 只有 auto 档会把高危动作送审；其余档位省掉这次供应商解析
		const reviewCommand =
			approval === "auto"
				? await this.#createReviewCommand({ projectRoot, config: effective, providers: config.providers })
				: undefined;
		return new ToolPipeline({
			sessionId: options.session.meta.id,
			projectRoot,
			...(roots === undefined ? {} : { roots }),
			mode: options.mode,
			approval,
			...(options.plan ? { plan: options.plan } : {}),
			sessionApproved: this.#approvedScopesFor(options.session.meta.id),
			events: options.session.events,
			snapshots: this.#snapshots,
			attachments: this.#attachments,
			sessionDirectory: options.session.directory,
			tools,
			hooks: this.#hooks,
			...(this.#options.requestApproval ? { requestApproval: this.#options.requestApproval } : {}),
			...(this.#options.requestUserInput ? { requestUserInput: this.#options.requestUserInput } : {}),
			...(reviewCommand === undefined ? {} : { reviewCommand }),
			spillThreshold: effective.limits.spillThreshold,
			spillDirectory: SPILL_DIRECTORY,
			...(this.#options.monotonicNow ? { monotonicNow: this.#options.monotonicNow } : {}),
			...(options.onToolOutput ? { onToolOutput: options.onToolOutput } : {}),
		});
	}

	/**
	 * 为项目准备 MCP 连接：装载配置并在后台启动全部启用的 server。
	 *
	 * 只做配置读取与启动，不等待握手；TUI 启动时先调用它，`mcpStatus` 立刻就有
	 * connecting 状态，首条消息前再由 `awaitMcpStartup` 做一次限时收口。
	 * @param projectRoot 项目根目录；MCP 配置只来自用户级 config.toml。
	 */
	async prepareMcp(projectRoot: string, roots?: readonly string[]): Promise<void> {
		if (this.#disposed) return;
		const manager = await this.#ensureMcpManager(projectRoot, roots);
		manager?.start();
	}

	/** 限时等待 MCP 启动收口；没有配置 server 时立即返回。 */
	async awaitMcpStartup(projectRoot: string, roots?: readonly string[]): Promise<void> {
		const manager = await this.#ensureMcpManager(projectRoot, roots);
		if (!manager) return;
		manager.start();
		await manager.awaitStartup();
	}

	/** 当前项目的 MCP 连接状态；尚未准备时返回空数组。 */
	mcpStatus(projectRoot: string, roots?: readonly string[]): readonly McpStatus[] {
		const root = resolve(projectRoot);
		const allRoots = uniqueWorkspaceRoots(root, roots);
		const key = `${normalizeProjectRoot(root)}|${allRoots.map(normalizeProjectRoot).join("|")}`;
		return this.#mcpManagers.get(key)?.status() ?? [];
	}

	/**
	 * 手动重连一个 MCP server。
	 * @throws 没有配置任何 MCP server 或名称不存在时抛出。
	 */
	async reconnectMcp(projectRoot: string, name: string, roots?: readonly string[]): Promise<string> {
		const manager = await this.#ensureMcpManager(projectRoot, roots);
		if (!manager) throw new Error("No MCP servers are configured");
		manager.start();
		return manager.reconnect(name);
	}

	/** 检查全部 MCP 连接；没有配置时返回空数组。 */
	async healthCheckMcp(projectRoot: string, roots?: readonly string[]): Promise<readonly string[]> {
		const manager = await this.#ensureMcpManager(projectRoot, roots);
		if (!manager) return [];
		manager.start();
		return manager.healthCheck();
	}

	/**
	 * 使 MCP 相关缓存失效：配置缓存重读、旧管理器关闭并移除。
	 * 管理器持有构造时的配置快照，光清配置缓存不会更新已缓存的连接。
	 */
	async #invalidateMcp(projectRoot: string, roots?: readonly string[]): Promise<void> {
		this.#loadedConfigs.clear();
		const root = resolve(projectRoot);
		const allRoots = uniqueWorkspaceRoots(root, roots);
		const key = `${normalizeProjectRoot(root)}|${allRoots.map(normalizeProjectRoot).join("|")}`;
		const manager = this.#mcpManagers.get(key);
		if (manager !== undefined) {
			await manager.close();
			this.#mcpManagers.delete(key);
		}
	}

	/**
	 * 新增或更新一个 MCP server：校验 → 写回 config.toml → 重建运行时连接。
	 * 写盘在缓存失效之前，失败时现有连接不受影响。
	 * @param name server 名（config.toml 的表名，只允许字母数字 - _）。
	 * @param draft 传输方式与参数；校验复用 parseMcpServers。
	 * @returns 规范化后的 server 配置（含推断的 type 与默认值）。
	 */
	async upsertMcpServer(
		projectRoot: string,
		name: string,
		draft: McpServerDraft,
		roots?: readonly string[],
	): Promise<McpServerConfig> {
		if (this.#disposed) throw new Error("Core is disposed");
		const config = validateMcpServerDraft(name, draft);
		await this.#withSettingsWrite(() => updateGlobalMcpServers({ set: { [name]: draft } }, { homeDir: this.#homeDir }));
		await this.#invalidateMcp(projectRoot, roots);
		const manager = await this.#ensureMcpManager(projectRoot, roots);
		manager?.start();
		return config;
	}

	/** 删除一个 MCP server：写回 config.toml 后重建运行时（删掉最后一个时状态自然为空）。 */
	async removeMcpServer(projectRoot: string, name: string, roots?: readonly string[]): Promise<void> {
		if (this.#disposed) throw new Error("Core is disposed");
		await this.#withSettingsWrite(() => updateGlobalMcpServers({ remove: [name] }, { homeDir: this.#homeDir }));
		await this.#invalidateMcp(projectRoot, roots);
		const manager = await this.#ensureMcpManager(projectRoot, roots);
		manager?.start();
	}

	/** 重新加载 MCP 配置并重建运行时连接（使用者手改 config.toml 后调用）。 */
	async reloadMcp(projectRoot: string, roots?: readonly string[]): Promise<void> {
		if (this.#disposed) throw new Error("Core is disposed");
		await this.#invalidateMcp(projectRoot, roots);
		const manager = await this.#ensureMcpManager(projectRoot, roots);
		manager?.start();
	}

	/**
	 * 取项目的 MCP 管理器；配置为空时不创建，配置损坏时告警并降级为无 MCP。
	 * 非致命：MCP 是可选能力，配置问题不应让会话跑不起来。
	 */
	async #ensureMcpManager(projectRoot: string, roots?: readonly string[]): Promise<McpManager | undefined> {
		if (this.#disposed) return undefined;
		const root = resolve(projectRoot);
		const allRoots = uniqueWorkspaceRoots(root, roots);
		const key = `${normalizeProjectRoot(root)}|${allRoots.map(normalizeProjectRoot).join("|")}`;
		const existing = this.#mcpManagers.get(key);
		if (existing) return existing;
		try {
			const loaded = await this.#getConfig(root);
			if (loaded.config.mcpServers.length === 0) return undefined;
			const manager = new McpManager({
				projectRoot: root,
				roots: allRoots,
				servers: loaded.config.mcpServers,
				version: VERSION,
				...(this.#options.env ? { env: this.#options.env } : {}),
				...(this.#options.fetch ? { fetch: this.#options.fetch } : {}),
			});
			this.#mcpManagers.set(key, manager);
			return manager;
		} catch (error) {
			const message = error instanceof Error ? error.message : String(error);
			this.#options.onWarning?.(`Cannot load MCP configuration: ${message}`);
			return undefined;
		}
	}

	/**
	 * 建立高危动作的审查回调。
	 *
	 * `review_model` 支持 `modelId` 与 `provider/modelId` 两种写法；不填时复用会话模型——
	 * auto 档默认是有审查的，只是审查者与被审查者同为那个模型。要真正的第三方视角，
	 * 就显式配成另一个模型。解析失败只降级为「无审查」并告警，不让整个会话跑不起来。
	 */
	async #createReviewCommand(options: {
		readonly projectRoot: string;
		readonly config: AppConfig;
		readonly providers: ProvidersFile;
	}): Promise<((request: ReviewRequest, signal?: AbortSignal) => Promise<ReviewVerdict>) | undefined> {
		const configured = options.config.reviewModel;
		const ref =
			configured === undefined
				? {
						...(options.config.provider === undefined ? {} : { provider: options.config.provider }),
						model: options.config.model ?? "",
					}
				: parseModelRef(configured, options.providers);
		const provider = ref.provider ?? options.config.provider;
		// 没有可用模型时退回人工：宁可多问一次，也不要拿一个空请求去撞供应商
		if (provider === undefined || ref.model.length === 0) return undefined;
		const active = await this.#resolveAuxProvider(
			{ provider, model: ref.model },
			options.config,
			options.providers,
			"Reviewer",
		);
		if (active === undefined) return undefined;
		if (
			configured !== undefined &&
			active.name === options.config.provider &&
			active.modelId === options.config.model
		) {
			// 显式配成同一个模型是使用者的选择，但要让它在日志里留痕：同一个模型审自己，
			// 比没人审更容易给出「没问题」。
			this.#options.onWarning?.("review_model resolves to the session model; the reviewer will grade its own work");
		}
		return createCommandReviewer({
			llm: this.#createLlmClient(options.config.retry),
			request: this.#modelRequest(active, options.config, { maxTokens: 512, reasoningEffort: "off" }),
			modelLabel: `${active.name}/${active.modelId}`,
			timeoutSec: options.config.limits.reviewTimeoutSec,
			projectRoot: options.projectRoot,
		});
	}

	/**
	 * 解析辅助模型（审查、压缩）用的供应商。
	 *
	 * 供应商来自引用本身或会话当前那一个；辅助调用沿用该供应商的端点与凭据，
	 * 不额外解析第二套密钥。
	 * @returns 解析成功返回供应商；解析失败返回 undefined，由调用方降级。
	 */
	async #resolveAuxProvider(
		ref: { readonly provider: string; readonly model: string },
		config: AppConfig,
		providers: ProvidersFile,
		label: string,
	): Promise<ResolvedProvider | undefined> {
		try {
			return await resolveActiveProvider({ ...config, provider: ref.provider, model: ref.model }, providers, {
				runCommand: runSecretCommand,
				...(this.#options.env ? { env: this.#options.env } : {}),
			});
		} catch (error) {
			const message = error instanceof Error ? error.message : String(error);
			this.#options.onWarning?.(`${label} model is unavailable: ${message}`);
			return undefined;
		}
	}

	/** 由解析后的供应商拼出请求模板；主流程、审查与压缩共用，避免三处字段漂移。 */
	#modelRequest(
		active: ResolvedProvider,
		config: AppConfig,
		overrides: { readonly maxTokens?: number; readonly reasoningEffort?: ReasoningEffort } = {},
	): Omit<ModelRequest, "messages"> {
		return {
			provider: active.name,
			model: active.modelId,
			api: active.api,
			baseUrl: active.baseUrl,
			// 手动模式缺地址时按直连处理，避免意外回退到系统代理。
			proxyMode: config.proxyMode === "manual" && config.httpProxy === undefined ? "direct" : config.proxyMode,
			...(config.proxyMode === "manual" && config.httpProxy ? { httpProxy: config.httpProxy } : {}),
			apiKey: active.apiKey,
			...requestClientHeaders(active.headers, config.clientIdentity),
			timeoutMs: active.timeoutMs,
			streamIdleTimeoutSec: config.limits.streamIdleTimeoutSec,
			maxTokens: overrides.maxTokens ?? active.maxTokens,
			reasoningEffort: overrides.reasoningEffort ?? config.reasoningEffort,
		};
	}

	/** 取会话级放行作用域集合；同一会话的每条管线共享同一份，首次使用时创建。 */
	#approvedScopesFor(sessionId: string): Set<string> {
		let scopes = this.#sessionApprovedScopes.get(sessionId);
		if (scopes === undefined) {
			scopes = new Set();
			this.#sessionApprovedScopes.set(sessionId, scopes);
		}
		return scopes;
	}

	/** 将消息投递到活跃会话的 AgentLoop；无可接收的运行时返回 false。 */
	enqueueSessionInput(sessionId: string, input: AgentLoopInput): boolean {
		return this.#sessionLoops.get(sessionId)?.enqueueInput(input) ?? false;
	}

	/**
	 * 运行或恢复一个会话；工具调用始终通过 Harness 管线。
	 * @param session 目标会话及其 append-only 事件流。
	 * @param text 本次用户输入文本；可以为空但仍须提供图片时有效。
	 * @param options 取消信号与图片附件选项。
	 * @returns 会话完整规范消息及运行状态。
	 * @throws 配置无效、输入或替换目标无效、替换落盘前中止，或同会话已有运行时抛出错误。
	 */
	async runSession(session: Session, text = "", options: RunSessionOptions = {}): Promise<LoopResult> {
		if (options.replacesInputSeq !== undefined) options.signal?.throwIfAborted();
		return this.#withSessionRun(session, (current) => this.#runSessionWithHooks(current, text, options));
	}

	async #runSessionWithHooks(session: Session, text: string, options: RunSessionOptions): Promise<LoopResult> {
		const promptHook = await this.#hooks.run(
			"UserPromptSubmit",
			{
				event: "UserPromptSubmit",
				sessionId: session.meta.id,
				projectRoot: session.meta.projectRoot,
				cwd: process.cwd(),
				timestamp: new Date().toISOString(),
				prompt: text,
			},
			options.signal,
		);
		if (promptHook.denied) throw new Error(promptHook.reason ?? "Prompt blocked by UserPromptSubmit hook");
		const runOptions: InternalRunSessionOptions = {
			...options,
			...(promptHook.additionalContext ? { hookContext: promptHook.additionalContext } : {}),
		};
		const result = await this.#runSessionUnlocked(session, text, runOptions);
		const stopHook = await this.#hooks
			.run(
				"Stop",
				{
					event: "Stop",
					sessionId: session.meta.id,
					projectRoot: session.meta.projectRoot,
					cwd: process.cwd(),
					timestamp: new Date().toISOString(),
					finalText: lastAssistantText(result.messages),
				},
				options.signal,
			)
			.catch(() => undefined);
		if (stopHook?.denied) this.#options.onWarning?.(stopHook.reason ?? "Stop hook blocked completion");
		return result;
	}

	async #withSessionRun<T>(session: Session, operation: (current: Session) => Promise<T>): Promise<T> {
		const sessionId = session.meta.id;
		if (this.#sessionManagementActive.has(sessionId)) throw new Error("Session is busy");
		this.#assertSessionIdle(sessionId);
		this.#sessionRuns.add(sessionId);
		try {
			const current = this.#sessionLeaseSessions.get(sessionId) ?? session;
			return await this.#withSessionLease(current, () => operation(current));
		} finally {
			this.#sessionRuns.delete(sessionId);
		}
	}

	async #runSessionUnlocked(session: Session, text: string, options: InternalRunSessionOptions): Promise<LoopResult> {
		const sessionId = session.meta.id;
		if (this.#sessionLoops.has(sessionId)) throw new Error("Agent loop is already running");
		const { projectRoot, config, active, llm, request, compactor } = await this.#resolveRuntime(
			session,
			options.signal,
		);
		// 文件与沙箱用会话自己的 workspaceRoot（任务组为每任务目录）；配置、指令与信任仍按 projectRoot。
		const workspaceRoot = this.#workspaceRootOf(session);
		const sessionRoots = this.#workspaceRootsOf(session);
		const extraRoots = uniqueWorkspaceRoots(undefined, sessionRoots).filter(
			(root) =>
				normalizeProjectRoot(root) !== normalizeProjectRoot(projectRoot) &&
				normalizeProjectRoot(root) !== normalizeProjectRoot(workspaceRoot),
		);
		const instructionRoots = uniqueWorkspaceRoots(projectRoot, extraRoots);
		const workspaceDirectories = uniqueWorkspaceRoots(workspaceRoot, extraRoots);
		const imageInputs = SessionImageInputSchema.array().parse(options.images ?? []);
		if (imageInputs.length > 0 && !active.input.includes("image")) {
			throw new Error(`Model ${active.name}/${active.modelId} does not accept image input`);
		}
		const imageAttachments = await this.#storeImages(session.directory, imageInputs);
		const plan = this.#sessionPlans.has(sessionId);
		const spec = this.#sessionSpecs.get(sessionId);
		// 计划与 spec 同为只读叠加层（入口互斥），核心路径按同一语义处理
		const readOnlyOverlay = plan || spec !== undefined;
		// 技能清单要在构造工具面之前拿到：有技能才注入 skill 工具，且工具与系统提示词
		// 必须基于同一份清单（否则清单里列了技能、工具却查不到）。
		const skills = await this.listSkills(projectRoot, instructionRoots);
		// MCP 工具只进主会话：子代理的任务是收敛的独立工作，给它一套远端工具会扩大权限面，
		// 也让「子代理工具面受限」这条约束失效。主代理可以先调 MCP 再把结果写进任务说明。
		const mcp = options.subagent ? undefined : await this.#ensureMcpManager(projectRoot, workspaceDirectories);
		if (mcp) {
			mcp.start();
			await mcp.awaitStartup();
		}
		const mcpTools = mcp?.tools() ?? [];
		// 递归深度 1：只有主会话（非子代理）才注入 task 执行通道；子代理的工具面没有 task
		const webFetchOptions = {
			proxyMode: config.proxyMode,
			...(config.httpProxy ? { httpProxy: config.httpProxy } : {}),
		} as const;
		const sandboxOverride = this.#sessionSandboxes.get(sessionId);
		const sandbox = sandboxOverride ? { ...config.sandbox, ...sandboxOverride } : config.sandbox;
		const sandboxToolOptions = {
			sandboxProvider: createSandboxProvider(config.sandbox.runner),
			sandboxMode: sandbox.enabled ? sandbox.mode : ("full-access" as const),
			additionalWritableRoots: config.sandbox.additionalWritableRoots,
		};
		const baseTools = options.subagent
			? createBuiltinTools({
					...(config.shellPath ? { shellPath: config.shellPath } : {}),
					...webFetchOptions,
					...sandboxToolOptions,
				})
			: createBuiltinTools({
					...(config.shellPath ? { shellPath: config.shellPath } : {}),
					...webFetchOptions,
					...sandboxToolOptions,
					taskRunner: (task, context) => this.#runSubagent(session, projectRoot, task, context, options),
				});
		const localTools = [
			...baseTools,
			...(options.subagent || !config.memory.enabled || config.memory.mode === "off"
				? []
				: createMemoryTools({ store: this.#memory, projectRoot: session.meta.projectRoot })),
			...(options.subagent
				? []
				: [
						...createBackgroundTaskTools({
							manager: this.#backgroundTasks,
							...(config.shellPath ? { shellPath: config.shellPath } : {}),
							...sandboxToolOptions,
						}),
						...createSubagentTaskTools({ manager: this.#subagentTasks }),
					]),
			// 有技能才装配 skill 工具：模型按清单里的名字加载正文，绕开工作区外的路径沙箱。
			...(skills.length > 0 ? [createSkillTool(skills)] : []),
			...(plan ? [createPlanTool()] : []),
			...(spec === undefined ? [] : [createSpecTool({ slug: spec.slug, stage: spec.stage })]),
			// 提问工具只在宿主提供回调时装配：无 UI 环境不让它调用后失败
			...(this.#options.requestUserInput ? [createAskUserTool()] : []),
			...createTeamTools({
				manager: this.#teamManager,
				...(options.subagent === undefined ? {} : { memberOnly: options.subagent }),
			}),
		];
		// 子代理不允许向用户提问：它是一次性收敛任务，提问会阻塞整条主会话。
		const tools = [...localTools.filter((tool) => tool.name !== "ask_user" || !options.subagent), ...mcpTools];
		const pipeline = await this.createPipeline({
			session,
			projectRoot: workspaceRoot,
			roots: this.#workspaceRootsOf(session),
			mode: session.meta.mode,
			approval: config.approval,
			tools,
			...(spec === undefined ? (plan ? { plan: true } : {}) : { plan: "spec" }),
			...(options.onToolOutput ? { onToolOutput: options.onToolOutput } : {}),
		});
		const toolSchemas = tools.map((tool) =>
			ToolSchema.parse({
				name: tool.name,
				description: tool.description,
				// 外部工具（MCP）自带 JSON Schema；内置工具才需要从 zod 推导
				parameters: tool.parameters ?? (z.toJSONSchema(tool.schema) as Record<string, unknown>),
			}),
		);
		// 工作区指令（ADR-16）：用户级直接生效；项目级仅在已信任时读取（未信任=提示词注入面）
		const trustGates = await Promise.all(instructionRoots.map((root) => this.#isTrustGated(root)));
		const instructions = await loadWorkspaceInstructions({
			homeDir: this.#homeDir,
			projectRoot,
			roots: instructionRoots,
			includeProject: !trustGates.some(Boolean),
			// 本次运行的回调优先；旧实现声明了 RunSessionOptions.onWarning 却从不消费
			onSkip: (message) => (options.onWarning ?? this.#options.onWarning)?.(message),
		});
		const memoryEnabled = config.memory.enabled && config.memory.mode !== "off";
		const trustedProject = !trustGates.some(Boolean);
		const memoryEntries =
			memoryEnabled && trustedProject && !options.subagent ? await this.#memory.list(session.meta.projectRoot) : [];
		const memorySection = this.#memory.formatSection(
			session.meta.projectRoot,
			memoryEntries,
			config.memory.maxInjectChars,
		);
		// ADR-15：探测不注入提示词，模型按需探索；提示词由 system-prompt.ts 追加式组装
		const baseSystemMessage = buildSystemMessage({
			tools: localTools,
			mcpTools,
			constraintSection: formatConstraintSection(instructions),
			skillsSection: formatSkillsSection(skills),
			memorySection,
			workingDirectory: options.internalWorkspace === true ? undefined : workspaceRoot,
			...(options.internalWorkspace === true ? {} : { workingDirectories: workspaceDirectories }),
			plan,
			...(spec === undefined ? {} : { spec: { slug: spec.slug, stage: spec.stage } }),
		});
		const systemMessage = options.hookContext
			? `${baseSystemMessage}\n\n## Hook context\n${options.hookContext}`
			: baseSystemMessage;
		const loop = new AgentLoop({
			llm,
			request: { ...request, tools: toolSchemas },
			events: session.events,
			systemMessage,
			compactor,
			contextWindow: active.contextWindow,
			maxTurns: config.limits.maxTurns,
			maxParallelToolCalls: config.limits.maxParallelToolCalls,
			breakpoint: createPolicy(session.meta.mode, readOnlyOverlay).breakpoint,
			...(options.onText ? { onText: options.onText } : {}),
			...(options.onReasoning ? { onReasoning: options.onReasoning } : {}),
			...(options.onRetry ? { onRetry: options.onRetry } : {}),
			onInputCommitted: () => {
				options.onInputCommitted?.();
				// 只为已落盘的文本设置标题；替换校验失败不会写标题。
				if (text.length === 0) return;
				if (config.ui.llmTitle) this.#scheduleTitleGeneration(session, llm, request, text);
				else this.#scheduleDerivedTitle(session, text);
			},
			...(options.onInputConsumed ? { onInputConsumed: options.onInputConsumed } : {}),
			// 未完成任务停滞提醒：8 次模型响应未更新 todo 时注入一次柔性提醒。
			todoReminder: { intervalSteps: 8, maxChars: 4_096 },
			storeImages: (images) => this.#storeImages(session.directory, images),
			loadImage: async (image) =>
				(await this.#attachments.get(session.directory, image.attachmentId)).toString("base64"),
			tools: {
				isConcurrencySafe: (invocation) =>
					tools.find((tool) => tool.name === invocation.name)?.isConcurrencySafe?.(invocation.arguments) === true,
				execute: async (invocation, execution) => {
					const result = await pipeline.run(
						invocation.name,
						invocation.arguments,
						execution.corr,
						execution.signal,
						invocation.id,
					);
					return {
						content: result.content,
						...(result.isError ? { isError: true } : {}),
						...(result.paused ? { paused: true } : {}),
						...(result.storedImages?.length ? { images: result.storedImages } : {}),
					};
				},
			},
		});
		this.#sessionLoops.set(sessionId, loop);
		this.#sessionPipelines.set(sessionId, pipeline);
		const signal = options.signal;
		const abortLoop = () => loop.abort(signal?.reason);
		try {
			const running = loop.run(text, imageAttachments, options.replacesInputSeq);
			if (signal) {
				if (signal.aborted) abortLoop();
				else signal.addEventListener("abort", abortLoop, { once: true });
			}
			const result = await running;
			this.#scheduleMemoryExtraction({
				session,
				llm,
				request,
				trusted: trustedProject,
				enabled: memoryEnabled && config.memory.mode === "incremental",
				windowMessages: config.memory.windowMessages,
				explicit: /记住|remember/i.test(text),
			});
			return result;
		} finally {
			signal?.removeEventListener("abort", abortLoop);
			if (this.#sessionLoops.get(sessionId) === loop) this.#sessionLoops.delete(sessionId);
			if (this.#sessionPipelines.get(sessionId) === pipeline) this.#sessionPipelines.delete(sessionId);
			// 回合结束把事件刷到磁盘：崩溃时最多丢合并窗口内的最后几条，而不是整轮结论。
			await session.events.flushDurable().catch((error: unknown) => {
				this.#options.onWarning?.(
					`Failed to flush session events: ${error instanceof Error ? error.message : String(error)}`,
				);
			});
		}
	}

	/**
	 * 默认标题策略：直接用首条用户输入的首行派生，不调用模型。
	 * 写回前复查 auto-titleable，与用户手动改名做 CAS。
	 */
	#scheduleDerivedTitle(session: Session, text: string): void {
		this.#scheduleTitleTask(session, "Session title derivation failed", async () => {
			if (!(await this.#sessions.isAutoTitleable(session))) return;
			const title = resolveSessionTitle(DEFAULT_SESSION_TITLE, text);
			if (this.#disposed) return;
			await this.#withSessionLease(session, async () => {
				if (!(await this.#sessions.isAutoTitleable(session))) return;
				await this.#sessions.rename(session, title);
			});
		});
	}

	/**
	 * 串行调度一次会话标题任务（fire-and-forget）。
	 *
	 * 同一会话同时只跑一个标题任务：前任还在飞时排队等它 settle，而不是直接丢弃。旧实现
	 * 直接丢弃，一旦上一次生成失败、用户紧接着发下一条消息，重试也会被这个窗口吞掉，
	 * 标题要再等一回合才可能生成。排队后仍由 `attempt` 内部的 `isAutoTitleable` 复查
	 * 决定是否真写回，所以不会覆盖用户已手动命名的会话。
	 */
	#scheduleTitleTask(session: Session, failureLabel: string, attempt: () => Promise<void>): void {
		const sessionId = session.meta.id;
		const previous = this.#titleTasks.get(sessionId);
		const task = (async () => {
			// 前任任务已结束但 finally 可能还没清掉条目，等它 settle 再判断能否接管。
			if (previous !== undefined) await previous.catch(() => undefined);
			if (this.#disposed) return;
			await attempt();
		})()
			.catch((error: unknown) => {
				// 生成器内部错误已走 onWarning；这里兜底的是租约忙（跨进程）等周边错误
				const message = error instanceof Error ? error.message : String(error);
				this.#options.onWarning?.(`${failureLabel}: ${message}`);
			})
			.finally(() => {
				if (this.#titleTasks.get(sessionId) === task) this.#titleTasks.delete(sessionId);
			});
		this.#titleTasks.set(sessionId, task);
	}

	/**
	 * 调度后台会话标题生成（fire-and-forget）。
	 *
	 * 仅当会话仍无显式命名（`isAutoTitleable`）时接管；生成与写回全部后台完成，
	 * 失败只经 onWarning 留诊断痕迹，绝不影响主回合。写回前在租约内复查接管条件——
	 * 用户在生成期间手动改名则放弃写入，等价于对改名竞态的 CAS。
	 * 在飞任务按会话串行（见 `#scheduleTitleTask`），失败后下回合自然重试。
	 */
	#scheduleTitleGeneration(
		session: Session,
		llm: LlmClient,
		request: Omit<ModelRequest, "messages">,
		text: string,
	): void {
		const generateTitle = createTitleGenerator({
			llm,
			request,
			...(this.#options.onWarning === undefined ? {} : { onWarning: this.#options.onWarning }),
		});
		this.#scheduleTitleTask(session, "Session title generation failed", async () => {
			if (!(await this.#sessions.isAutoTitleable(session))) return;
			const title = await generateTitle(text);
			// dispose 已释放全部租约后才恢复的后台任务不能再取租约，否则会留下无人释放的锁。
			if (title === undefined || this.#disposed) return;
			await this.#withSessionLease(session, async () => {
				if (!(await this.#sessions.isAutoTitleable(session))) return;
				await this.#sessions.rename(session, title);
			});
		});
	}

	#scheduleMemoryExtraction(input: {
		readonly session: Session;
		readonly llm: LlmClient;
		readonly request: Omit<ModelRequest, "messages">;
		readonly trusted: boolean;
		readonly enabled: boolean;
		readonly windowMessages: number;
		readonly explicit: boolean;
	}): void {
		const projectRoot = resolve(input.session.meta.projectRoot);
		if (this.#disposed || !input.enabled || !input.trusted || this.#memoryActive.has(projectRoot)) return;
		this.#memoryActive.add(projectRoot);
		const task = this.#extractMemory(input, projectRoot)
			.catch((error: unknown) => {
				const message = error instanceof Error ? error.message : String(error);
				this.#options.onWarning?.(`Memory extraction failed: ${message}`);
			})
			.finally(() => {
				this.#memoryActive.delete(projectRoot);
				this.#memoryTasks.delete(task);
			});
		this.#memoryTasks.add(task);
	}

	async #extractMemory(
		input: {
			readonly session: Session;
			readonly llm: LlmClient;
			readonly request: Omit<ModelRequest, "messages">;
			readonly windowMessages: number;
			readonly explicit: boolean;
		},
		projectRoot: string,
	): Promise<void> {
		const events = await input.session.events.read();
		const currentLast = events.at(-1)?.seq ?? 0;
		const lastSeq = await this.#memory.getLastSeq(projectRoot);
		if (lastSeq === 0 && !input.explicit) {
			await this.#memory.setLastSeq(projectRoot, currentLast);
			return;
		}
		const window = events.filter((event) => event.seq > lastSeq);
		const userCount = window.filter((event) => event.type === "user.input").length;
		if (!input.explicit && userCount < input.windowMessages) return;
		const transcript = window
			.slice(-40)
			.map((event) => {
				if (event.type === "user.input") return `User: ${event.payload.text}`;
				if (event.type === "llm.response") return `Assistant: ${event.payload.text.slice(0, 500)}`;
				return "";
			})
			.filter(Boolean)
			.join("\n");
		if (!transcript) return;

		const { provider, model, api, baseUrl, apiKey, headers, timeoutMs, streamIdleTimeoutSec, proxyMode, httpProxy } =
			input.request;
		const response = await input.llm.complete({
			provider,
			model,
			api,
			baseUrl,
			apiKey,
			...(headers === undefined ? {} : { headers }),
			...(timeoutMs === undefined ? {} : { timeoutMs }),
			...(streamIdleTimeoutSec === undefined ? {} : { streamIdleTimeoutSec }),
			...(proxyMode === undefined ? {} : { proxyMode }),
			...(httpProxy === undefined ? {} : { httpProxy }),
			maxTokens: 1024,
			reasoningEffort: "off",
			messages: [
				{
					role: "system",
					content:
						"Extract durable memories from the conversation. Return only a JSON array of objects with title, type, summary, body. Types: user, feedback, project, reference. Skip secrets, raw commands, tool logs, and facts derivable from code. Return [] when nothing is worth keeping.",
				},
				{ role: "user", content: transcript },
			],
		});
		const raw = response.text.replace(/^```(?:json)?\s*\n?|\n?```\s*$/g, "").trim();
		const parsed: unknown = raw ? JSON.parse(raw) : [];
		if (!Array.isArray(parsed)) return;
		const existing = await this.#memory.list(projectRoot);
		for (const item of parsed.slice(0, 8)) {
			if (!isRecord(item)) continue;
			if (typeof item["title"] !== "string" || typeof item["summary"] !== "string" || typeof item["body"] !== "string")
				continue;
			const type = (MEMORY_TYPES as readonly string[]).includes(String(item["type"]))
				? (item["type"] as MemoryType)
				: "project";
			const title = item["title"].slice(0, 120);
			const summary = item["summary"].slice(0, 240);
			const body = item["body"].slice(0, 8192);
			if (!title || !summary || !body) continue;
			const found = existing.find((entry) => entry.title === title);
			if (found) await this.#memory.update(projectRoot, found.id, { type, summary, body });
			else await this.#memory.write(projectRoot, { type, title, summary, body });
		}
		await this.#memory.setLastSeq(projectRoot, currentLast);
	}

	/**
	 * 运行一次 task 委派：一次性子会话，跑完只回传最终文本，子会话随即删除。
	 *
	 * 串行由 agent-loop 的工具执行模型天然保证（一次只跑一个工具调用）；递归由 runSession
	 * 的 `subagent` 标记掐断（子代理工具面没有 task）。子会话独立事件流完整落盘供审计，
	 * 删除失败不影响结果回传——审计记录只是晚一点被清理。
	 * @param projectRoot 主会话的项目根；子代理共享同一工作区与信任决定。
	 * @param task 模型给的完整任务说明。
	 * @param context 管线传入的工具上下文；signal 用于把主回合的中止传导进子代理。
	 * @returns 回传给主对话的最终文本与结构化统计；失败时 isError 为真。
	 */
	async #runSubagent(
		parent: Session,
		projectRoot: string,
		task: string,
		context: ToolContext,
		runOptions: RunSessionOptions,
		options: {
			readonly taskId?: string;
			readonly role?: string;
			readonly teamId?: string;
			readonly deferEvents?: boolean;
		} = {},
	): Promise<SubagentRunResult> {
		const startedAt = Date.now();
		const toolCallId = options.taskId ?? context.toolCallId ?? "task";
		// 普通工作区会话把可访问根传给子代理；任务组会话沿用各自独立的单根目录。
		const inheritedRoots = parent.meta.workspaceRoot === undefined ? parent.meta.roots : undefined;
		// 与主会话同挂 creator 档（ADR-14）：写动作沿用主会话审批档位；
		// standard 档会整体拒绝写并过滤审计，与「委派可含批量整理」的设计相悖。
		const session = await this.#sessions.create(resolve(projectRoot), {
			mode: "creator",
			title: "Subagent task",
			...(inheritedRoots === undefined ? {} : { roots: inheritedRoots }),
		});
		const warn = (error: unknown): void => {
			this.#options.onWarning?.(
				`Subagent event write failed: ${error instanceof Error ? error.message : String(error)}`,
			);
		};
		if (!options.deferEvents) {
			await parent
				.append({
					type: "subagent.started",
					payload: {
						toolCallId,
						task: task.slice(0, 2_000),
						...(options.taskId === undefined ? {} : { taskId: options.taskId }),
						...(options.role === undefined ? {} : { role: options.role }),
						...(options.teamId === undefined ? {} : { teamId: options.teamId }),
					},
				})
				.catch(warn);
		}
		const signal = context.signal;
		// 进度按增量累加：每 500ms 全量扫一遍事件流会让长跑子代理的 CPU 随步数线性增长。
		const progress = { steps: 0, totalTokens: 0 };
		const unsubscribeProgress = session.events.subscribe((event) => {
			if (event.type !== "llm.response") return;
			progress.steps += 1;
			progress.totalTokens += event.payload.usage.inputTokens + event.payload.usage.outputTokens;
		});
		let progressTimer: NodeJS.Timeout | undefined;
		if (runOptions.onSubagent !== undefined) {
			progressTimer = setInterval(() => {
				runOptions.onSubagent?.({
					toolCallId,
					steps: progress.steps,
					totalTokens: progress.totalTokens,
					elapsedMs: Date.now() - startedAt,
				});
			}, 500);
			progressTimer.unref();
		}
		try {
			const result = await this.runSession(session, task, {
				subagent: true,
				...(options.teamId === undefined ? {} : { teamId: options.teamId }),
				...(options.role === undefined ? {} : { teamRole: options.role }),
				...(runOptions.internalWorkspace === true ? { internalWorkspace: true } : {}),
				...(signal ? { signal } : {}),
			});
			const finalText = lastAssistantText(result.messages);
			const stats = {
				steps: progress.steps,
				totalTokens: progress.totalTokens,
				durationMs: Date.now() - startedAt,
				paused: result.paused === true,
			};
			// abort 的语义由外层回合统一描述；模型失败要让主模型知道任务没有完成。
			const aborted = signal?.aborted ?? false;
			const failed = result.error !== undefined;
			if (!options.deferEvents) {
				await parent
					.append({
						type: "subagent.finished",
						payload: {
							toolCallId,
							steps: stats.steps,
							totalTokens: stats.totalTokens,
							durationMs: stats.durationMs,
							ok: !aborted && !failed,
							paused: stats.paused,
							preview: finalText.slice(0, 500),
							...(options.taskId === undefined ? {} : { taskId: options.taskId }),
							...(options.role === undefined ? {} : { role: options.role }),
							...(options.teamId === undefined ? {} : { teamId: options.teamId }),
							...(options.taskId === undefined ? {} : { status: aborted ? "stopped" : failed ? "error" : "exited" }),
						},
					})
					.catch(warn);
			}
			const content = failed
				? `Subagent failed: ${result.error}`
				: aborted && finalText.length === 0
					? "Subagent was cancelled before producing a result."
					: finalText.length > 0
						? finalText
						: "The subagent finished without a final answer.";
			// 统计放开头：结果超 spillThreshold 落盘时模型只看到头尾预览，放尾部会被截掉
			return {
				content: `[subagent] steps: ${stats.steps} · tokens: ${stats.totalTokens} · ${(Date.now() - startedAt) / 1000}s\n\n${content}`,
				...(failed || (aborted && finalText.length === 0) ? { isError: true } : {}),
				steps: stats.steps,
				totalTokens: stats.totalTokens,
				durationMs: stats.durationMs,
				ok: !aborted && !failed,
				paused: stats.paused,
			};
		} catch (error) {
			const message = error instanceof Error ? error.message : "Subagent failed";
			if (!options.deferEvents) {
				await parent
					.append({
						type: "subagent.finished",
						payload: {
							toolCallId,
							steps: 0,
							totalTokens: 0,
							durationMs: Date.now() - startedAt,
							ok: false,
							paused: false,
							preview: message.slice(0, 500),
							...(options.taskId === undefined ? {} : { taskId: options.taskId }),
							...(options.role === undefined ? {} : { role: options.role }),
							...(options.teamId === undefined ? {} : { teamId: options.teamId }),
							...(options.taskId === undefined ? {} : { status: "error" as const }),
						},
					})
					.catch(warn);
			}
			return {
				content: `Subagent failed: ${message}`,
				isError: true,
				steps: 0,
				totalTokens: 0,
				durationMs: Date.now() - startedAt,
				ok: false,
				paused: false,
			};
		} finally {
			if (progressTimer) clearInterval(progressTimer);
			unsubscribeProgress();
			// 子会话只留审计痕迹：结果已经回传主对话，事件流不再有消费方
			this.#sessionApprovedScopes.delete(session.meta.id);
			// Windows 上句柄未关时删目录会留下「删不掉的会话」；先关再删
			await session.events.close().catch(() => undefined);
			await this.#sessions.delete(session.meta.id).catch(() => undefined);
		}
	}

	/** 在当前模型或工具步骤结束后暂停指定会话。 */
	pauseSession(sessionId: string): void {
		if (!this.#requireLoop(sessionId).pause()) throw new Error("Breakpoints are disabled by the active policy");
	}

	/** 恢复指定会话的暂停 Loop。 */
	resumeSession(sessionId: string): void {
		if (!this.#requireLoop(sessionId).resume()) throw new Error("Breakpoints are disabled by the active policy");
	}

	/** 取消指定会话当前执行。 */
	abortSession(sessionId: string, reason?: unknown): void {
		this.#requireLoop(sessionId).abort(reason);
	}

	/**
	 * 立即压缩会话上下文（/compact）：重放事件流、强制生成摘要并写入 compaction.done。
	 * 之后的新请求与重启后的恢复都会使用折叠后的上下文；原始事件流不动。
	 * @param session 目标会话。
	 * @param options 中止信号。
	 * @returns 压缩统计；上下文不足以压缩时 compacted 为 false。
	 * @throws 配置无效或模型缺少上下文窗口时抛出错误。
	 */
	async compactSession(
		session: Session,
		options: { readonly signal?: AbortSignal } = {},
	): Promise<{
		readonly compacted: boolean;
		readonly covered: number;
		readonly tokensBefore: number;
		readonly tokensAfter: number;
		readonly fromSeq: number;
		readonly toSeq: number;
		readonly summaryChars: number;
		readonly degraded: boolean;
	}> {
		return this.#withSessionRun(session, (current) => this.#compactSessionUnlocked(current, options));
	}

	async #compactSessionUnlocked(
		session: Session,
		options: { readonly signal?: AbortSignal },
	): Promise<{
		readonly compacted: boolean;
		readonly covered: number;
		readonly tokensBefore: number;
		readonly tokensAfter: number;
		readonly fromSeq: number;
		readonly toSeq: number;
		readonly summaryChars: number;
		readonly degraded: boolean;
	}> {
		const { active, compactor } = await this.#resolveRuntime(session, options.signal);
		const replayed = await replayMessages(await this.readConversationEvents(session), async (image: UserInputImage) =>
			(await this.#attachments.get(session.directory, image.attachmentId)).toString("base64"),
		);
		const result = await compactor.compact(replayed.messages, active.contextWindow, options.signal, replayed.seqs, {
			force: true,
		});
		return {
			compacted: result.compacted,
			covered: result.covered ?? 0,
			tokensBefore: result.tokensBefore ?? 0,
			tokensAfter: result.tokensAfter ?? 0,
			fromSeq: result.fromSeq ?? 0,
			toSeq: result.toSeq ?? 0,
			summaryChars: result.summaryChars ?? 0,
			degraded: result.degraded === true,
		};
	}

	/**
	 * 只读审查：在一次性标准模式会话里运行审查子代理，完成后删除该会话。
	 * @param projectRoot 项目根目录。
	 * @param prompt 审查范围/关注点；为空时使用缺省说明。
	 * @param options 中止信号与流式文本回调。
	 * @returns 审查报告文本与运行统计。
	 */
	async reviewSession(
		projectRoot: string,
		prompt: string,
		options: {
			readonly signal?: AbortSignal;
			readonly onText?: (text: string) => void;
			readonly onRetry?: () => void;
			readonly internalWorkspace?: boolean;
		} = {},
	): Promise<{ readonly report: string; readonly turns: number; readonly stopReason: "done" | "steps" | "aborted" }> {
		const root = resolve(projectRoot);
		const session = await this.#sessions.create(root, { mode: "standard", title: "Code review" });
		try {
			const scope =
				prompt.trim().length > 0
					? prompt.trim()
					: "Review the current workspace for correctness, security, and maintainability issues.";
			const instruction = `${REVIEW_INSTRUCTION}\n\nReview scope:\n${scope}`;
			const result = await this.runSession(session, instruction, {
				...(options.signal ? { signal: options.signal } : {}),
				...(options.onText ? { onText: options.onText } : {}),
				...(options.onRetry ? { onRetry: options.onRetry } : {}),
				...(options.internalWorkspace === true ? { internalWorkspace: true } : {}),
			});
			const lastAssistant = [...result.messages].reverse().find((message) => message.role === "assistant");
			const report = typeof lastAssistant?.content === "string" ? lastAssistant.content : "";
			if (result.error !== undefined) throw new Error(result.error);
			const aborted = options.signal?.aborted === true;
			if (!aborted && report.trim().length === 0) throw new Error("The review produced no report");
			return {
				report,
				turns: result.turns,
				stopReason: aborted ? "aborted" : result.paused ? "steps" : "done",
			};
		} finally {
			this.#sessionApprovedScopes.delete(session.meta.id);
			// Windows 上句柄未关时删目录会留下「删不掉的会话」；先关再删
			await session.events.close().catch(() => undefined);
			await this.#sessions.delete(session.meta.id).catch(() => undefined);
		}
	}

	#requireLoop(sessionId: string): AgentLoop {
		const loop = this.#sessionLoops.get(sessionId);
		if (!loop) throw new Error(`Session ${sessionId} has no active loop`);
		return loop;
	}

	async #storeImages(
		sessionDirectory: string,
		images: readonly z.infer<typeof SessionImageInputSchema>[],
	): Promise<UserInputImage[]> {
		// 单条消息的图片预算在这里兜底：TUI 也有更严格的同名限制，但 Core 是公共入口，
		// 不能把「外部输入不可信」的校验寄托在某一层界面上。
		if (images.length > MAX_IMAGES_PER_REQUEST) {
			throw new Error(`Too many images: ${images.length}; the maximum per message is ${MAX_IMAGES_PER_REQUEST}`);
		}
		const totalBytes = images.reduce((sum, image) => sum + Buffer.byteLength(image.data, "base64"), 0);
		if (totalBytes > MAX_IMAGE_BYTES_PER_REQUEST) {
			throw new Error(
				`Images total ${formatImageBytes(totalBytes)}; the maximum per message is ${formatImageBytes(MAX_IMAGE_BYTES_PER_REQUEST)}`,
			);
		}
		const stored = images.map((image) => {
			const data = Buffer.from(image.data, "base64");
			if (data.toString("base64") !== image.data) throw new Error("Image data must use canonical Base64 encoding");
			return {
				attachmentId: randomUUID().replaceAll("-", ""),
				mediaType: image.mediaType,
				width: image.width,
				height: image.height,
				bytes: data.byteLength,
				data,
				...(image.sourceUrl === undefined ? {} : { sourceUrl: image.sourceUrl }),
			};
		});
		await Promise.all(stored.map((image) => this.#attachments.put(sessionDirectory, image.attachmentId, image.data)));
		return stored.map((image) => ({
			attachmentId: image.attachmentId,
			mediaType: image.mediaType,
			width: image.width,
			height: image.height,
			bytes: image.bytes,
			...(image.sourceUrl === undefined ? {} : { sourceUrl: image.sourceUrl }),
		}));
	}

	/** 清理系统临时目录中超过保留期的 spill 日志；清理失败静默，不影响运行。 */
	async #pruneSpillLogs(): Promise<void> {
		const retentionMs = 7 * 24 * 60 * 60 * 1000;
		const cutoff = Date.now() - retentionMs;
		try {
			const entries = await readdir(SPILL_DIRECTORY);
			await Promise.all(
				entries.map(async (entry) => {
					const path = join(SPILL_DIRECTORY, entry);
					const info = await stat(path).catch(() => undefined);
					if (!info?.isFile() || info.mtimeMs >= cutoff) return;
					await unlink(path).catch(() => undefined);
				}),
			);
		} catch {
			// 目录不存在或不可读都无所谓；spill 只是易失的执行副产物
		}
	}

	/** 校验事件并生成按事件顺序排列的回放数据。 */
	async replay(sessionId: string): Promise<readonly EventRecord[]> {
		const session = await this.#sessions.open(sessionId);
		return session.events.read();
	}

	/**
	 * 导出会话为 JSON 结构化快照、Markdown 或自包含 HTML；按目标扩展名选格式。
	 * @param session 目标会话；导出只读其事件流，不追加、不改写。
	 * @param target 目标路径；相对路径基于项目根解析，缺省为 `<项目根>/moros-<sid>.md`。
	 * @returns 导出结果（经沙箱校验的绝对路径、格式、字节数、是否为新文件）。
	 * @throws 目标越出项目沙箱、落在保护目录、或写入失败时抛出错误。
	 */
	async exportSession(
		session: Session,
		target?: string,
		options: { allowOutsideSandbox?: boolean } = {},
	): Promise<SessionExportResult> {
		const filename = target ?? `moros-${session.meta.id}.md`;
		const path =
			options.allowOutsideSandbox === true && target !== undefined && isAbsolute(target)
				? resolve(target)
				: await resolveSandboxPath(this.#workspaceRootsOf(session), filename, { allowMissingLeaf: true });
		const extension = extname(path).toLowerCase();
		const format: SessionExportFormat =
			extension === ".json" ? "json" : extension === ".html" || extension === ".htm" ? "html" : "markdown";
		const events = await session.events.read();
		const content = renderSessionExport(session.meta, events, format);
		const created = !existsSync(path);
		await atomicWriteFile(path, content);
		return { path, format, bytes: Buffer.byteLength(content, "utf8"), created };
	}

	/**
	 * 聚合会话用量：上下文占用取最近一次请求的输入 token，缓存命中率取累计缓存读取 / 累计总输入。
	 * @param session 目标会话；只读事件流。
	 * @returns 可直接交给页脚显示的指标；无用量事件时各项为 0。
	 */
	async getSessionMetrics(session: Session): Promise<SessionMetrics> {
		const events = await session.events.snapshot();
		let inputTokens = 0;
		let outputTokens = 0;
		let cacheReadTokens = 0;
		let cacheWriteTokens = 0;
		let contextUsed = 0;
		for (const event of events) {
			if (event.type !== "llm.response") continue;
			const usage = usageOf(event.payload.usage);
			inputTokens += usage.inputTokens;
			outputTokens += usage.outputTokens;
			cacheReadTokens += usage.cacheReadTokens;
			cacheWriteTokens += usage.cacheWriteTokens;
			contextUsed = usage.inputTokens;
		}
		const cacheHitRate = inputTokens > 0 ? Math.min(1, Math.max(0, cacheReadTokens / inputTokens)) : 0;
		return { contextUsed, cacheHitRate, inputTokens, outputTokens, cacheReadTokens, cacheWriteTokens };
	}

	/**
	 * 按项目聚合跨会话审计记录；数据源是各会话的 append-only 事件流，不再维护第二份投影。
	 * @param projectRoot 项目根目录；只聚合该项目的会话。
	 * @param options grep 为可选正则，匹配整条记录的序列化文本。
	 * @returns 形如 `{ sid, seq, type, summary }` 的记录，按会话创建顺序与 seq 排列。
	 * @throws 正则无效或会话事件流损坏（seq 不连续、末行残缺）时抛出错误。
	 */
	async readAudit(projectRoot: string, options: { grep?: string } = {}): Promise<readonly Record<string, unknown>[]> {
		const root = resolve(projectRoot);
		const matcher = options.grep !== undefined ? new RegExp(options.grep) : undefined;
		const metas = await this.#sessions.list(root);
		const records: Record<string, unknown>[] = [];
		for (const meta of metas) {
			const session = await this.#sessions.open(meta.id);
			const events = await session.events.read();
			// 标准模式只保留拒绝/错误类事件，与两套策略的差异一致。
			const full = meta.mode === "creator";
			for (const event of events) {
				if (!full && !["error", "limit.blocked", "approval.denied"].includes(event.type)) continue;
				const record: Record<string, unknown> = {
					sid: meta.id,
					seq: event.seq,
					type: event.type,
					summary: auditSummary(event),
				};
				if (!matcher || matcher.test(JSON.stringify(record))) records.push(record);
			}
		}
		return records;
	}

	/** 生成项目范围的配置、供应商与本机依赖诊断。 */
	async doctor(projectRoot?: string): Promise<DiagnosticReport> {
		const errors: string[] = [];
		let configLoaded = false;
		let providers: DiagnosticReport["providers"] = [];
		let mcpServers: DiagnosticReport["mcpServers"] = [];
		try {
			const loaded = await this.#getConfig(projectRoot ? resolve(projectRoot) : "");
			configLoaded = true;
			// 选择有效性诊断（ADR-15）：加载期不再阻断，但 doctor 必须把失效的选择报出来
			const { provider, model } = loaded.config;
			if (provider && !loaded.providers.providers[provider]) {
				errors.push(`Unknown provider configured: ${provider}`);
			} else if (
				provider &&
				model &&
				!loaded.providers.providers[provider]!.models.some((candidate) => candidate.id === model)
			) {
				errors.push(`Unknown model configured: ${provider}/${model}`);
			}
			// 逐条容错跳过的坏条目：不阻断加载，但 doctor 必须列出来让使用者能修
			for (const skip of loaded.skipped) {
				errors.push(`Skipped invalid config entry at ${skip.path}: ${skip.reason}`);
			}
			providers = Object.entries(loaded.providers.providers).map(([name, provider]) => ({
				name,
				available: providerHasConfiguredCredential(provider, this.#options.env ?? process.env),
				modelCount: provider.models.length,
			}));
			mcpServers = loaded.config.mcpServers.map((server) => ({
				name: server.name,
				type: server.type,
				enabled: !server.disabled,
			}));
		} catch (error) {
			errors.push(error instanceof Error ? error.message : "Configuration validation failed");
		}
		return {
			nodeVersion: process.version,
			configLoaded,
			providers,
			mcpServers,
			environment: await detectEnvironment(this.#options.env ? { env: this.#options.env } : {}),
			errors,
		};
	}

	/** 按指定项目配置解析当前激活供应商，密钥不会写入诊断或审计。 */
	async resolveProvider(projectRoot?: string) {
		const loaded = await this.#getConfig(projectRoot ? resolve(projectRoot) : "");
		return resolveActiveProvider(loaded.config, loaded.providers, {
			runCommand: runSecretCommand,
			...(this.#options.env ? { env: this.#options.env } : {}),
		});
	}

	/**
	 * 汇总会话消息、文件变更与 Shell 命令并保存 Markdown 报告。
	 * @param sessionId 目标会话 ID。
	 * @param summarize 自定义总结器；缺省时通过当前激活模型以独立请求生成总结。
	 * @throws 未配置激活模型且未提供总结器时抛出错误。
	 */
	async generateReport(sessionId: string, summarize?: (input: ReportInput) => Promise<string>): Promise<string> {
		return (await this.generateReportResult(sessionId, summarize)).text;
	}

	/**
	 * 与会话 generateReport 相同，但额外返回报告文件路径，供宿主直接打开。
	 */
	async generateReportResult(
		sessionId: string,
		summarize?: (input: ReportInput) => Promise<string>,
	): Promise<{ text: string; path: string }> {
		const session = await this.#sessions.open(sessionId);
		return this.#withSessionLease(session, () => this.#generateReportUnlocked(session, summarize));
	}

	async #generateReportUnlocked(
		session: Session,
		summarize?: (input: ReportInput) => Promise<string>,
	): Promise<{ text: string; path: string }> {
		const summarizer = summarize ?? (await this.#createModelSummarizer(resolve(session.meta.projectRoot)));
		const events = await session.events.read();
		const messages = events
			.filter((event) => event.type === "user.input" || event.type === "llm.response")
			.map((event): CanonicalMessage =>
				event.type === "user.input"
					? { role: "user", content: event.payload.text }
					: { role: "assistant", content: event.payload.text },
			);
		const fileChanges = events
			.filter((event) => event.type === "file.changed")
			.map((event) => ({ path: event.payload.path, op: event.payload.op }));
		const commands = events.flatMap((event) => {
			if (event.type !== "tool.call" || (event.payload.tool !== "bash" && event.payload.tool !== "powershell"))
				return [];
			const args = asRecordOrEmpty(event.payload.args);
			return typeof args.command === "string" ? [{ tool: event.payload.tool, command: args.command }] : [];
		});
		const report = await summarizer({ messages, fileChanges, commands });
		const reportPath = join(session.directory, "report.md");
		await mkdir(session.directory, { recursive: true });
		await writeFile(reportPath, report, { flag: "w" });
		return { text: report, path: reportPath };
	}

	/**
	 * 读取工作区信任状态与需要展示的资源清单。
	 * @param projectRoot 项目根目录。
	 * @returns required 是否存在需要信任的资源；decision true/false/null（null 待询问）；
	 *          files 信任页展示的配置/技能文件；skillDirectories 项目技能目录。
	 */
	async getWorkspaceTrust(
		projectRoot: string,
		roots?: readonly string[],
	): Promise<{
		readonly required: boolean;
		readonly decision: boolean | null;
		readonly files: readonly string[];
		readonly skillDirectories: readonly string[];
	}> {
		const global = await this.#getConfig("");
		const allRoots = uniqueWorkspaceRoots(projectRoot, roots);
		const allResources = await Promise.all(allRoots.map((root) => workspaceTrustResources(root)));
		const files = (
			await Promise.all(
				allResources.map(async (resources) => [
					...(resources.projectConfig === undefined ? [] : [resources.projectConfig]),
					...(resources.agentsFile === undefined ? [] : [resources.agentsFile]),
					...(resources.skillsDirectory === undefined ? [] : await trustPromptSkillFiles(resources.skillsDirectory)),
				]),
			)
		).flat();
		return {
			required: allResources.some(
				(resources) =>
					resources.projectConfig !== undefined ||
					resources.skillsDirectory !== undefined ||
					resources.agentsFile !== undefined,
			),
			decision: await resolveWorkspaceTrustForRoots(global.config, allRoots, this.#sessionTrust),
			files,
			skillDirectories: allResources
				.map((resources) => resources.skillsDirectory)
				.filter((directory): directory is string => directory !== undefined),
		};
	}

	/**
	 * 授予工作区信任。
	 * @param projectRoot 项目根目录。
	 * @param remember true 写入 config.toml 的 [trusts] 表；false 只对本次运行生效。
	 */
	async acceptWorkspaceTrust(projectRoot: string, remember: boolean, roots?: readonly string[]): Promise<void> {
		const normalized = uniqueWorkspaceRoots(projectRoot, roots).map((root) => normalizeProjectRoot(root));
		if (!remember) {
			for (const root of normalized) this.#sessionTrust.add(root);
			this.#loadedConfigs.clear();
			return;
		}
		await updateGlobalTrusts(
			{ set: Object.fromEntries(normalized.map((root) => [root, true])) },
			{ homeDir: this.#homeDir },
		);
		this.#loadedConfigs.clear();
	}

	/** 拒绝工作区信任并持久化（下次启动不再询问；项目配置与技能保持不生效）。 */
	async denyWorkspaceTrust(projectRoot: string, roots?: readonly string[]): Promise<void> {
		const normalized = uniqueWorkspaceRoots(projectRoot, roots).map((root) => normalizeProjectRoot(root));
		await updateGlobalTrusts(
			{ set: Object.fromEntries(normalized.map((root) => [root, false])) },
			{ homeDir: this.#homeDir },
		);
		this.#loadedConfigs.clear();
	}

	/**
	 * 列出可用技能：用户级技能总是可见；项目级技能仅在已信任时可见。
	 * @param projectRoot 项目根目录；省略时只列用户级技能。
	 */
	async listSkills(projectRoot?: string, roots?: readonly string[]): Promise<SkillSummary[]> {
		const allRoots = uniqueWorkspaceRoots(projectRoot, roots);
		const trusted =
			allRoots.length === 0
				? false
				: (await resolveWorkspaceTrustForRoots((await this.#getConfig("")).config, allRoots, this.#sessionTrust)) ===
					true;
		return collectSkills({
			homeDir: this.#homeDir,
			...(projectRoot === undefined ? {} : { projectRoot }),
			...(roots === undefined ? {} : { roots }),
			trusted,
		});
	}

	/** 用户级与项目级技能目录（技能页脚注展示实际扫描路径）。 */
	skillsDirectories(projectRoot?: string): {
		readonly user: string;
		readonly allUser: readonly string[];
		readonly project?: string;
	} {
		return {
			user: userSkillsDirectory(this.#homeDir),
			allUser: userSkillDirectories(this.#homeDir),
			...(projectRoot === undefined ? {} : { project: projectSkillsDirectory(projectRoot) }),
		};
	}

	/** 新建用户技能（仅 ~/.moros/skills 可写）。 */
	async createSkill(name: string, draft: SkillDraft): Promise<SkillSummary> {
		return createUserSkill(this.#homeDir, name, draft);
	}

	/** 更新用户技能的描述与正文；路径由调用方从 SkillSummary.path 传入，core 做目录约束校验。 */
	async updateSkill(skillPath: string, draft: SkillDraft): Promise<SkillSummary> {
		return updateUserSkill(this.#homeDir, skillPath, draft);
	}

	/** 删除用户技能（整个目录）。 */
	async deleteSkill(skillPath: string): Promise<void> {
		return deleteUserSkill(this.#homeDir, skillPath);
	}

	/** 读取技能完整文档，供编辑表单回填。 */
	async getSkillDocument(skillPath: string): Promise<SkillDocument> {
		return readSkillDocument(skillPath);
	}

	/** 从本地目录导入技能到 ~/.moros/skills。 */
	async importSkill(sourceDir: string): Promise<SkillSummary> {
		return importSkillFromFolder(this.#homeDir, sourceDir);
	}

	async #getConfig(projectRoot: string): Promise<LoadedConfig> {
		// 严格门控：未信任且项目存在需要信任的资源时，project.toml 不参与合并
		if (projectRoot !== "" && (await this.#isTrustGated(projectRoot))) {
			return this.#loadRawConfig();
		}
		return this.#loadRawConfig(projectRoot || undefined);
	}

	/** 删除会话前关闭它的事件写句柄；未持有租约时无操作。 */
	async #closeSessionEvents(sessionId: string): Promise<void> {
		await this.#sessionLeaseSessions
			.get(sessionId)
			?.events.close()
			.catch(() => undefined);
	}

	/** 运行路径是否被信任门控（doctor 等诊断直读不走这里）。 */
	async #isTrustGated(projectRoot: string): Promise<boolean> {
		if (!(await requiresWorkspaceTrust(projectRoot))) return false;
		const global = await this.#getConfig("");
		return (await resolveWorkspaceTrust(global.config, projectRoot, this.#sessionTrust)) !== true;
	}

	/**
	 * 解析一次运行所需的配置、激活供应商与请求模板。
	 *
	 * 会话内的模型、推理强度与审批覆盖在此合并；主循环与手动压缩共用这份结果，避免两处
	 * 各拼一遍配置而逐渐走样。
	 * @param session 目标会话；其项目根决定配置层与工作区信任。
	 * @param signal 供应商密钥解析使用的中止信号。
	 * @throws 没有激活供应商，或模型未声明正的上下文窗口时抛出。
	 */
	async #resolveRuntime(session: Session, signal?: AbortSignal) {
		const projectRoot = resolve(session.meta.projectRoot);
		const loaded = await this.#getConfig(projectRoot);
		const sessionId = session.meta.id;
		const override = this.#sessionModels.get(sessionId);
		// 覆盖可能指向已删除/重命名的供应商；失效时连档位一起清掉，本次运行回落配置默认。
		const model =
			override !== undefined && isRegisteredModel(loaded, override.provider, override.model) ? override : undefined;
		if (override !== undefined && model === undefined) {
			this.#sessionModels.delete(sessionId);
			this.#sessionEfforts.delete(sessionId);
		}
		const effort = this.#sessionEfforts.get(sessionId);
		const approval = this.#sessionApprovals.get(sessionId);
		const config: AppConfig = {
			...loaded.config,
			...(model ? { provider: model.provider, model: model.model } : {}),
			...(effort ? { reasoningEffort: effort } : {}),
			...(approval ? { approval } : {}),
		};
		const active = await resolveActiveProvider(config, loaded.providers, {
			runCommand: runSecretCommand,
			...(this.#options.env ? { env: this.#options.env } : {}),
			...(signal ? { signal } : {}),
		});
		if (!active) throw new Error("No active provider and model are configured");
		if (active.contextWindow <= 0) {
			throw new Error(`Model ${active.name}/${active.modelId} must define a positive contextWindow`);
		}
		const llm = this.#createLlmClient(config.retry);
		const request = this.#modelRequest(active, config);
		return {
			projectRoot,
			config,
			active,
			llm,
			request,
			compactor: await this.#createSummaryCompactor(config, loaded.providers, llm, session, request),
		};
	}

	/**
	 * 建立上下文压缩器：默认复用当前激活模型，`compaction.model` 可指定更便宜的模型。
	 * 摘要请求不带工具声明，也不进主会话上下文。
	 */
	async #createSummaryCompactor(
		config: AppConfig,
		providers: ProvidersFile,
		llm: LlmClient,
		session: Session,
		request: Omit<ModelRequest, "messages">,
	): Promise<ContextCompactor> {
		const target = await this.#summaryRequest(config, providers, request);
		return new ContextCompactor(
			config.compaction,
			{
				summarize: async (messages, signal) => {
					const response = await llm.complete(
						{
							...omitTools(target),
							messages: [
								{
									role: "system",
									content:
										"Summarize the conversation as durable project context. Include decisions with rationale, completed work, pending tasks, open risks, and relevant file paths. Preserve exact identifiers and paths. Do not invent facts. Keep the summary under 200 words.",
								},
								{ role: "user", content: JSON.stringify(messages) },
							],
						},
						signal ? { signal } : {},
					);
					return response.text;
				},
			},
			session.events,
		);
	}

	/**
	 * 摘要请求模板。
	 *
	 * `compact_model` 不填时复用会话模型；填写时支持 `modelId` 与 `provider/modelId`，
	 * 解析失败回退会话模型并告警。
	 */
	async #summaryRequest(
		config: AppConfig,
		providers: ProvidersFile,
		base: Omit<ModelRequest, "messages">,
	): Promise<Omit<ModelRequest, "messages">> {
		const model = config.compactModel;
		if (model === undefined) return base;
		const ref = parseModelRef(model, providers);
		const provider = ref.provider ?? config.provider;
		if (provider === undefined || ref.model.length === 0) return base;
		const active = await this.#resolveAuxProvider({ provider, model: ref.model }, config, providers, "Compaction");
		return active === undefined ? base : this.#modelRequest(active, config);
	}

	/** 创建带项目重试配置与注入依赖的 LLM 客户端。 */
	#createLlmClient(retry: { maxRetries: number; maxDelayMs: number }): LlmClient {
		return new LlmClient({
			retry,
			...(this.#options.fetch ? { fetch: this.#options.fetch } : {}),
			...(this.#options.env ? { env: this.#options.env } : {}),
			...(this.#options.monotonicNow ? { now: this.#options.monotonicNow } : {}),
			...(this.#options.random ? { random: this.#options.random } : {}),
			...(this.#options.sleep ? { sleep: this.#options.sleep } : {}),
		});
	}

	/**
	 * 构建基于当前激活模型的报告总结器；作为独立请求运行，不污染会话上下文。
	 * @throws 未配置激活供应商或密钥解析失败时抛出错误。
	 */
	async #createModelSummarizer(projectRoot: string): Promise<(input: ReportInput) => Promise<string>> {
		const loaded = await this.#getConfig(projectRoot);
		const active = await resolveActiveProvider(loaded.config, loaded.providers, {
			runCommand: runSecretCommand,
			...(this.#options.env ? { env: this.#options.env } : {}),
		});
		if (!active) throw new Error("No active provider and model are configured");
		const llm = this.#createLlmClient(loaded.config.retry);
		return async (input) => {
			const response = await llm.complete(
				{
					provider: active.name,
					model: active.modelId,
					api: active.api,
					baseUrl: active.baseUrl,
					apiKey: active.apiKey,
					...requestClientHeaders(active.headers, loaded.config.clientIdentity),
					proxyMode:
						loaded.config.proxyMode === "manual" && loaded.config.httpProxy === undefined
							? "direct"
							: loaded.config.proxyMode,
					...(loaded.config.proxyMode === "manual" && loaded.config.httpProxy
						? { httpProxy: loaded.config.httpProxy }
						: {}),
					timeoutMs: active.timeoutMs,
					maxTokens: active.maxTokens,
					reasoningEffort: loaded.config.reasoningEffort,
					messages: [
						{ role: "system", content: REPORT_SYSTEM_PROMPT },
						{ role: "user", content: JSON.stringify(input) },
					],
				},
				{},
			);
			return response.text;
		};
	}
}

/** 取消息数组里最后一条助手消息的纯文本；没有助手消息或正文为空时返回空串。 */
function lastAssistantText(messages: readonly CanonicalMessage[]): string {
	for (let index = messages.length - 1; index >= 0; index -= 1) {
		const message = messages[index];
		if (message?.role === "assistant") return typeof message.content === "string" ? message.content : "";
	}
	return "";
}

/**
 * 按客户端标识生成请求的 headers（仅作用于本次请求，不修改 provider.headers）。
 * - default：原样沿用解析后的 headers。有 UA 用配置的，没有则由 HttpTransport 补 Moros UA。
 * - 预设值：复制一份 headers 并覆盖 User-Agent（大小写不敏感的旧 UA 键先移除）。
 */
function requestClientHeaders(
	providerHeaders: Readonly<Record<string, string>>,
	identity: keyof typeof CLIENT_IDENTITIES,
): { readonly headers?: Record<string, string> } {
	if (identity === "default") {
		return Object.keys(providerHeaders).length > 0 ? { headers: { ...providerHeaders } } : {};
	}
	const headers: Record<string, string> = {};
	for (const [name, value] of Object.entries(providerHeaders)) {
		if (name.toLowerCase() !== "user-agent") headers[name] = value;
	}
	headers["User-Agent"] = CLIENT_IDENTITIES[identity];
	return { headers };
}

function providerHasConfiguredCredential(provider: ProviderConfig, env: NodeJS.ProcessEnv): boolean {
	const rawKey = provider.apiKey;
	if (rawKey) {
		const envMatch = /^\$\{([A-Za-z_][A-Za-z0-9_]*)\}$/.exec(rawKey);
		return envMatch ? Boolean(env[envMatch[1]!]) : true;
	}
	if (fallbackApiKey(provider.api, env) || isLocalEndpoint(provider.baseUrl)) return true;
	return Object.entries(provider.headers ?? {}).some(([name, value]) => {
		if (!/authorization|api.?key|token|secret|password/i.test(name)) return false;
		const envMatch = /^\$\{([A-Za-z_][A-Za-z0-9_]*)\}$/.exec(value);
		return envMatch ? Boolean(env[envMatch[1]!]) : value.length > 0;
	});
}

/** 主根与附加根合并去重：Windows 盘符大小写不区分，其余平台按路径原文。 */
function uniqueWorkspaceRoots(primary: string | undefined, extra?: readonly string[]): string[] {
	const result: string[] = [];
	const seen = new Set<string>();
	for (const root of [primary, ...(extra ?? [])]) {
		if (root === undefined) continue;
		const key = normalizeProjectRoot(root);
		if (seen.has(key)) continue;
		seen.add(key);
		result.push(resolve(root));
	}
	return result;
}

function omitTools<T extends { tools?: unknown }>(value: T): Omit<T, "tools"> {
	const result: Record<string, unknown> = { ...value };
	delete result.tools;
	return result as Omit<T, "tools">;
}

function asRecordOrEmpty(value: unknown): Record<string, unknown> {
	return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
}

/** 读取事件里的用量字段；缓存字段由协议可选，缺省按 0 计。 */
function usageOf(value: {
	inputTokens: number;
	outputTokens: number;
	cacheReadTokens?: number | undefined;
	cacheWriteTokens?: number | undefined;
}): { inputTokens: number; outputTokens: number; cacheReadTokens: number; cacheWriteTokens: number } {
	return {
		inputTokens: value.inputTokens,
		outputTokens: value.outputTokens,
		cacheReadTokens: value.cacheReadTokens ?? 0,
		cacheWriteTokens: value.cacheWriteTokens ?? 0,
	};
}
