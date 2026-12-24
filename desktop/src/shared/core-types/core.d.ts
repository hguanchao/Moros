import type { EventRecord, UserInputImage } from "./events/schema.ts";
import { type DiffResult } from "./diff/line-diff.ts";
import { type LoadedConfig } from "./config/loader.ts";
import { type ModelMetadata as CatalogModelMetadata } from "./config/model-catalog/metadata.ts";
import {
	type DiscoveredModel,
	type DiscoverModelsRequest,
	type TestModelRequest,
	type TestModelResult,
} from "./config/model-discovery.ts";
import { type ResolvedProvider } from "./config/resolve-providers.ts";
import { type ModelCapability, type ModelInputType } from "./config/schema.ts";
import { type ProviderDraft, type SettingsPatch, type SettingsSnapshot } from "./config/settings.ts";
import { createBuiltinTools, detectEnvironment } from "./tools/index.ts";
import { ToolPipeline, type RollbackPlan } from "./harness/pipeline.ts";
import { type HookEventName, type HookOutcome, type HookTriggerInput } from "./harness/hooks.ts";
import type { ApprovalDecision, ApprovalRequest, Mode, QuestionRequest, QuestionResult } from "./harness/types.ts";
import { type McpServerDraft } from "./mcp/config.ts";
import type { McpServerConfig, McpStatus } from "./mcp/types.ts";
import { type AgentLoopInput, type LoopResult } from "./loop/agent-loop.ts";
import type { ConversationEventsPage } from "./session/event-store.ts";
import { Session, type SessionMeta } from "./session/session-manager.ts";
import { type SessionImageInput } from "./session/image-file.ts";
import { type SessionExportResult } from "./session/session-export.ts";
import { type UserInstructionsSnapshot } from "./instructions.ts";
export type { SessionExportFormat, SessionExportResult } from "./session/session-export.ts";
import { type SnapshotFile } from "./session/snapshot-store.ts";
import type { ReasoningEffort } from "./llm/types.ts";
import { type SkillDocument, type SkillDraft, type SkillSummary } from "./skills.ts";
import { type SpecProgress, type SpecStage } from "./specs.ts";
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
	readonly providers: readonly {
		name: string;
		available: boolean;
		modelCount: number;
	}[];
	/** 已配置的 MCP server；doctor 只报告配置，不实际启动进程。 */
	readonly mcpServers: readonly {
		name: string;
		type: string;
		enabled: boolean;
	}[];
	readonly environment: Awaited<ReturnType<typeof detectEnvironment>>;
	readonly errors: readonly string[];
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
	readonly selected?: {
		readonly provider: string;
		readonly model: string;
	};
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
	/** 会话运行在内部任务工作区：系统提示词不披露工作区路径；项目会话不设置。 */
	readonly internalWorkspace?: boolean;
	/** 接收子代理实时进度（步数/耗时），不落盘。 */
	readonly onSubagent?: (progress: SubagentProgress) => void;
	/** 接收工具执行中的实时输出；不落盘，仅供界面展示。 */
	readonly onToolOutput?: (toolCallId: string, chunk: string) => void;
	/** 当前 AgentLoop 已将指定的运行中输入追加到事件流。 */
	readonly onInputConsumed?: (inputId: string) => void;
}
/** 子代理运行进度；界面卡片实时展示，结构化完成态另落 subagent.finished 事件。 */
export interface SubagentProgress {
	readonly toolCallId: string;
	readonly steps: number;
	readonly totalTokens: number;
	readonly elapsedMs: number;
}
/** 会话内审批档位覆盖；与 config.toml 的 approval 同一组值（ask|auto|yolo）。 */
export type ApprovalMode = "ask" | "auto" | "yolo";
/**
 * 应用层业务入口：组装配置、会话、LLM 与 Harness 服务。
 *
 * 所有外部依赖（`fetch`、`env`、时钟、随机数、审批回调、诊断回调）都可从 `CoreOptions`
 * 注入，因此它是 headless 的——不写终端、不读全局状态，测试里可以带假 LLM 跑完整会话。
 */
export declare class Core {
	#private;
	constructor(options?: CoreOptions);
	/** 加载并校验用户配置和供应商注册表；对外返回的供应商凭据一律脱敏。 */
	loadConfig(projectRoot?: string): Promise<LoadedConfig>;
	/** 创建一个项目会话；ADR-14 起会话恒为 creator 档（缺省由 SessionManager 兜底），不再恢复项目模式偏好。 */
	createSession(
		projectRoot: string,
		options?: {
			mode?: Mode;
			title?: string;
			id?: string;
			workspaceRoot?: string;
			/** 全部可访问的沙箱根；首个必须是 workspaceRoot（缺省时等于 projectRoot）。 */
			roots?: readonly string[];
		},
	): Promise<Session>;
	/**
	 * 恢复已存在的会话并校验事件流。
	 *
	 * 接受完整 ID 或唯一前缀：26 位 ULID 不便手输，前缀歧义时由 SessionManager 抛出
	 * 带候选列表的错误，不会擅自选一个会话。
	 */
	openSession(sessionId: string): Promise<Session>;
	/** Resolve a full session ID or unique prefix without reading the event stream. */
	resolveSessionId(sessionSpec: string): Promise<string>;
	/** Open an exact session ID without loading or repairing its event stream. */
	openSessionForMutation(sessionId: string): Promise<Session>;
	/** Refresh a session snapshot from disk while its write lease is held by this Core. */
	refreshSessionUnderLease(session: Session): Promise<void>;
	/** Read the editable user-level instructions file for the current Core home directory. */
	getUserInstructions(): Promise<UserInstructionsSnapshot>;
	/** Save user-level instructions if the previously read revision still matches. */
	saveUserInstructions(content: string, expectedRevision: string | null): Promise<UserInstructionsSnapshot>;
	/**
	 * 为当前实例长期持有会话租约：TUI 当前会话在整个界面期内独占写入。
	 *
	 * 已经持有同一个会话时是幂等的。冲突时抛 `SessionBusyError`；`force` 会忽略现存
	 * 租约强制接管（用于用户确认「在另一个窗口打开」之后）。
	 * @param session 目标会话。
	 * @param options force 强制接管。
	 */
	acquireSessionLease(
		session: Session,
		options?: {
			force?: boolean;
		},
	): Promise<void>;
	/** 释放会话租约；尚有写操作或后台任务时由最后一个使用者释放。 */
	releaseSessionLease(sessionId: string): Promise<void>;
	/** Return the event-stream handle bound to a lease owned by this Core, if any. */
	getSessionLeaseSession(sessionId: string): Session | undefined;
	/** 当前实例是否持有该会话租约。 */
	hasSessionLease(sessionId: string): boolean;
	/**
	 * 停止后台资源并释放全部租约：中止进行中的回合、清理心跳定时器。
	 * 宿主退出前必须调用；调用后仍可读取事件流，但新回合需要重新创建实例。
	 */
	dispose(): Promise<void>;
	/**
	 * 返回该项目最近活动的会话 ID；没有会话时返回 undefined。
	 * 顺序与 `listSessions` 一致（按最后活动时间升序），供 `--last` / 无参 `--resume` 使用。
	 */
	latestSessionId(projectRoot: string): Promise<string | undefined>;
	/**
	 * 订阅会话的实时事件流；回调在事件落盘后按追加次序送达。
	 * @param session 目标会话。
	 * @param listener 事件回调。
	 * @returns 取消订阅函数。
	 */
	subscribeEvents(session: Session, listener: (event: EventRecord) => void): () => void;
	/**
	 * 按序回读会话事件；与 subscribeEvents 组合可实现「先补历史、再跟实时」。
	 * @param session 目标会话。
	 * @param options 可选的 seq 范围过滤。
	 */
	readEvents(
		session: Session,
		options?: {
			fromSeq?: number;
			toSeq?: number;
		},
	): Promise<readonly EventRecord[]>;
	/**
	 * 分页回读会话事件，供界面向上翻历史。
	 * @param session 目标会话。
	 * @param options beforeSeq 上界（不含）与条数上限。
	 */
	readEventsPage(
		session: Session,
		options?: {
			beforeSeq?: number;
			limit?: number;
		},
	): Promise<readonly EventRecord[]>;
	/** 读取输入替换后的生效对话，事件仍使用原始 seq。 */
	readConversationEvents(session: Session): Promise<readonly EventRecord[]>;
	/** 先折叠整条对话，再按原始 seq 取 `beforeSeq` 之前最近的事件。 */
	readConversationEventsPage(
		session: Session,
		options?: {
			beforeSeq?: number;
			limit?: number;
		},
	): Promise<ConversationEventsPage>;
	/**
	 * 列出本地会话元数据，按最后活动时间升序（`updatedAt` 为事件流末条事件时间）；损坏目录被跳过。
	 * @param projectRoot 提供时只返回该项目的会话。
	 */
	listSessions(projectRoot?: string): Promise<SessionMeta[]>;
	/** List archived sessions across all project roots, filtering before applying pagination. */
	listArchivedSessionsPage(options?: {
		cursor?: number;
		limit?: number;
		query?: string;
		projectRoot?: string;
	}): Promise<{
		items: readonly SessionMeta[];
		projects: readonly string[];
		nextCursor?: number;
	}>;
	/**
	 * 分页列出会话：按最后活动时间倒序，支持关键词与归档过滤。
	 * @param projectRoot 工作区根目录。
	 * @param options cursor 偏移（上一页 nextCursor）、limit 1~100、query 标题关键词、includeArchived。
	 */
	listSessionsPage(
		projectRoot: string,
		options?: {
			cursor?: number;
			limit?: number;
			query?: string;
			includeArchived?: boolean;
		},
	): Promise<{
		items: readonly SessionMeta[];
		nextCursor?: number;
	}>;
	/**
	 * 修改会话标题（append-only 事件 + 列表投影）。
	 * @throws 标题为空或会话被其他窗口占用时抛出错误。
	 */
	renameSession(session: Session, title: string): Promise<void>;
	/** 归档或取消归档会话。 */
	archiveSession(session: Session, archived: boolean): Promise<void>;
	/** Restore an archived session after verifying its event-derived state under the write lease. */
	restoreArchivedSession(sessionSpec: string): Promise<Session>;
	/** Delete a session only if it remains archived while the session lease is held. */
	deleteArchivedSession(sessionSpec: string): Promise<Session>;
	/**
	 * 批量删除会话；单个失败不阻断其余删除。
	 * @param sessionIds 目标会话 ID 列表。
	 * @param options force 强制接管被其他窗口占用的会话。
	 * @returns 成功与失败清单。
	 */
	deleteSessions(
		sessionIds: readonly string[],
		options?: {
			force?: boolean;
		},
	): Promise<{
		deleted: readonly string[];
		failed: readonly {
			id: string;
			error: string;
		}[];
	}>;
	/**
	 * 清理从未产生对话活动的新建会话；目录随删除直接销毁，不进入会话列表。
	 * @param sessionId 目标会话 ID。
	 * @returns 是否确实清理；有活跃运行或已有对话活动时返回 false。
	 * @throws 会话不存在或事件流损坏（seq 不连续）时抛出错误。
	 */
	discardEmptySession(sessionId: string): Promise<boolean>;
	/**
	 * 删除会话：会话目录直接销毁，不可恢复。
	 * @throws 会话不存在或仍有活跃运行时抛出错误。
	 */
	deleteSession(sessionId: string): Promise<void>;
	/**
	 * 回滚会话最近一次文件变更（单步回滚）；回滚本身会追加反向快照，可再次回滚。
	 * @throws 会话无快照记录或快照对象损坏时抛出错误。
	 */
	rollbackStep(
		session: Session,
		options?: {
			readonly dryRun?: boolean;
		},
	): Promise<RollbackPlan>;
	/**
	 * 回滚整个会话的全部文件变更（整任务回滚）；回滚本身会追加反向快照，可再次回滚。
	 * @throws 会话无快照记录或快照对象损坏时抛出错误。
	 */
	rollbackTask(
		session: Session,
		options?: {
			readonly dryRun?: boolean;
		},
	): Promise<RollbackPlan>;
	/**
	 * 读取会话最近一个可恢复的检查点：最后一条 after/rollback 快照记录。
	 * @returns 检查点 id、事件序号、写入时间与涉及的文件；无记录时返回 undefined。
	 */
	latestCheckpoint(session: Session): Promise<
		| {
				id: string;
				seq: number;
				ts?: string;
				files: readonly SnapshotFile[];
		  }
		| undefined
	>;
	/** 列出所有可恢复检查点（按事件顺序）。 */
	listCheckpoints(session: Session): Promise<
		readonly {
			id: string;
			seq: number;
			ts?: string;
			phase: string;
			files: readonly SnapshotFile[];
		}[]
	>;
	/**
	 * 恢复到指定检查点：把该记录涉及文件的 before 状态写回，并追加反向快照与 rollback.done 事件。
	 * @param session 目标会话。
	 * @param id 检查点 id（快照记录 id）。
	 * @returns 恢复与删除的文件数。
	 * @throws 检查点不存在或快照对象损坏时抛出错误。
	 */
	restoreCheckpoint(
		session: Session,
		id: string,
		options?: {
			readonly dryRun?: boolean;
		},
	): Promise<{
		restored: number;
		removed: number;
	}>;
	/**
	 * 从源会话分叉出新会话（复制截止到 uptoSeq 的事件）；源会话不受影响。
	 * @param source 源会话。
	 * @param uptoSeq 复制到的事件序号；缺省复制全部。
	 * @returns 新会话与复制的事件条数。
	 */
	forkSession(
		source: Session,
		uptoSeq?: number,
	): Promise<{
		session: Session;
		copied: number;
	}>;
	/**
	 * 读取指定 seq 的文件变更快照内容，供端侧渲染 Diff 预览。
	 * @throws seq 对应事件不是 file.changed 或快照对象缺失时抛出错误。
	 */
	readFileChange(sessionId: string, seq: number): Promise<FileChangeContent>;
	/**
	 * 计算指定文件变更快照的行级 Diff，供界面 Diff 页渲染。
	 * 二进制与超大内容降级为整体替换，不抛错。
	 * @param sessionId 目标会话 ID。
	 * @param seq file.changed 事件序号。
	 */
	diffChange(sessionId: string, seq: number): Promise<FileChangeDiff>;
	/**
	 * 会话级变更汇总：按 path 去重的净变化（首个 before → 末个 after），批量计算增删行。
	 *
	 * 只读取一次事件流，避免逐文件调用 diffChange 带来的重复读取；单个文件的快照缺失
	 * 或损坏时跳过该文件，不影响整体统计。二进制/超大文件沿用 diffLines 的降级行为。
	 */
	changeStats(sessionId: string): Promise<ChangeStats>;
	/**
	 * 读取脱敏的模型目录与当前选择；不含密钥。
	 * @param projectRoot 配置解析的项目根目录；缺省时仅用全局层。
	 */
	listModels(projectRoot?: string): Promise<ModelCatalog>;
	/**
	 * 读取会话的当前模型选择：会话内 `/model` 覆盖优先，否则回退到配置选择。
	 * @throws 配置无效时抛出错误。
	 */
	getSelectedModel(session: Session): Promise<
		| {
				provider: string;
				model: string;
		  }
		| undefined
	>;
	/**
	 * 选择会话后续请求使用的推理强度；只作用于当前进程内的该会话，不写回配置文件。
	 * @param session 目标会话。
	 * @param effort Core 支持的推理档位之一。
	 * @throws 档位不在允许集合时抛出错误。
	 */
	selectEffort(session: Session, effort: ReasoningEffort): void;
	/** 读取会话内已切换的推理强度；未切换时返回 undefined，由配置默认值生效。 */
	getSelectedEffort(session: Session): ReasoningEffort | undefined;
	/**
	 * 选择会话后续工具调用使用的审批档位；仅作用于当前进程内的该会话，不写回配置文件。
	 * @param session 目标会话。
	 * @param mode ask | auto | yolo 三档之一。
	 * @throws 档位不在允许集合时抛出错误。
	 */
	setSessionApproval(session: Session, mode: ApprovalMode): void;
	/** 读取会话内已切换的审批档位；未切换时返回 undefined，由配置默认值生效。 */
	getSelectedApproval(session: Session): ApprovalMode | undefined;
	/** 手动触发生命周期 hooks；CLI 用它包住会话启动与结束。 */
	runHooks(event: HookEventName, input: HookTriggerInput): Promise<HookOutcome>;
	/**
	 * 打开或关闭会话的计划模式：只读叠加层，write/shell 工具直接拒绝，并注入 plan 工具。
	 * 仅作用于当前进程内的该会话，不写入会话元数据。
	 * @param session 目标会话。
	 * @param enabled 是否进入计划模式。
	 */
	setSessionPlan(session: Session, enabled: boolean): void;
	/** 会话当前是否处于计划模式。 */
	isSessionPlan(session: Session): boolean;
	/** 进入计划模式时的事件序号；用于只认这次激活之后提交的计划。 */
	planSinceSeq(session: Session): number | undefined;
	/**
	 * 批准当前待批准计划：把最后一次提交写成 Markdown 落盘，追加 `plan.approved` 事件并退出计划模式。
	 *
	 * 正文事实源是事件流（重启后仍可重放）；写盘成功才清状态。返回文档相对路径与实现指令，
	 * 指令由宿主作为下一条用户消息发出。
	 * @param session 目标会话。
	 * @returns 计划文档项目相对路径与交给模型的实现指令。
	 * @throws 没有进行中的 plan、会话忙或计划模式激活后尚无提交时抛出错误。
	 */
	approvePlan(session: Session): Promise<{
		path: string;
		prompt: string;
	}>;
	/**
	 * 开始一个新的 spec（规格驱动：需求 → 设计 → 任务逐段产出、逐段确认）。
	 *
	 * 只建立会话级状态并创建规格目录；首条产出由宿主把目标文本作为用户输入发起。
	 * @param session 目标会话。
	 * @param goal 规格目标（用户输入原文，用于派生目录名）。
	 * @returns 分配的规格目录名。
	 * @throws 目标为空、计划模式开启或已有进行中的 spec 时抛出错误。
	 */
	startSpec(
		session: Session,
		goal: string,
	): Promise<{
		slug: string;
	}>;
	/**
	 * 恢复既有 spec：从磁盘文档推断进行到的阶段并设置会话级状态。
	 * 三份文档齐备时不再进入编写叠加层，直接返回实现指令。
	 * @param session 目标会话。
	 * @param name 规格目录名（用户输入，先过形态校验）。
	 * @returns 规格目录名、阶段与交给模型的继续指令。
	 * @throws 名称非法、规格不存在、计划模式开启或已有进行中的 spec 时抛出错误。
	 */
	resumeSpec(
		session: Session,
		name: string,
	): Promise<{
		slug: string;
		stage: SpecProgress;
		prompt: string;
	}>;
	/** 离开 spec 编写叠加层；已批准的文档保留在磁盘上。返回此前是否有进行中的 spec。 */
	leaveSpec(session: Session): boolean;
	/** 会话当前进行中的 spec；未激活时返回 undefined。 */
	getActiveSpec(session: Session):
		| {
				readonly slug: string;
				readonly stage: SpecStage;
		  }
		| undefined;
	/**
	 * 批准当前阶段的规格文档：把最后一次提交的正文写入磁盘并推进阶段。
	 *
	 * 提交的事实源是事件流（重启后点击旧的提交卡也走同一条路径）；写盘成功才推进状态，
	 * 失败时阶段不动、可直接重试。tasks 之后进入实现：叠加层关闭，返回实现指令。
	 * @param session 目标会话。
	 * @returns 规格目录名、下一阶段（或 "implementation"）与交给模型的继续指令。
	 * @throws 没有进行中的 spec、会话忙或该阶段尚无提交时抛出错误。
	 */
	approveSpecStage(session: Session): Promise<{
		slug: string;
		nextStage: SpecProgress;
		prompt: string;
	}>;
	/**
	 * 为会话选择后续 runSession 使用的模型；仅作用于当前进程内的该会话，不写入配置文件。
	 * @throws 供应商或模型不在注册表中时抛出错误。
	 */
	selectModel(session: Session, provider: string, model: string): Promise<void>;
	/**
	 * 把全局默认模型选择写回 `~/.moros/config.toml`（provider 与 model 键）。
	 *
	 * 校验规则与 selectModel 一致：供应商与模型必须存在于注册表。会话内覆盖不受影响，
	 * 本次运行仍以会话选择优先；写回后失效配置缓存，后续读取立即可见，重启与新会话
	 * 都从这份默认开始。
	 * @throws 供应商或模型不在注册表中，或配置文件不可读/写回失败时抛出错误。
	 */
	setDefaultModel(provider: string, model: string): Promise<void>;
	/**
	 * 把全局默认推理强度写回 `~/.moros/config.toml`（reasoning_effort 键）。
	 *
	 * 会话内覆盖（selectEffort）不受影响；写回后失效配置缓存，重启与新会话都从这份
	 * 默认开始。仅 reasoning=true 的模型实际生效，与配置加载口径一致。
	 * @throws 档位不在允许集合，或配置文件不可读/写回失败时抛出错误。
	 */
	setDefaultEffort(effort: ReasoningEffort): Promise<void>;
	/**
	 * 返回脱敏的三层合并配置摘要，供 `/config` 等只读展示；不含密钥。
	 * @param projectRoot 配置解析的项目根目录；缺省时仅用全局层。
	 */
	getConfigSummary(projectRoot?: string): Promise<Record<string, unknown>>;
	/** 读取全局设置快照（密钥脱敏），供设置页渲染。 */
	getSettings(): Promise<SettingsSnapshot>;
	/**
	 * 写回全局设置补丁并失效配置缓存。
	 * @throws 补丁不合法或配置文件损坏时抛出错误。
	 */
	updateSettings(patch: SettingsPatch): Promise<SettingsSnapshot>;
	/** 读取供应商原始密钥表达式（`${ENV}` / `!command` 原样返回）。 */
	revealProviderSecret(name: string): Promise<string>;
	/**
	 * 读取供应商 `/models` 接口的可用模型；未提供 API Key 时复用已保存供应商的密钥。
	 * @throws Base URL/密钥缺失、供应商不存在、请求失败或响应无法解析时。
	 */
	discoverModels(input: DiscoverModelsRequest): Promise<readonly DiscoveredModel[]>;
	/**
	 * 按模型 ID 查询 models.dev 元数据用于回填表单。
	 * 优先读本地缓存，缓存过期时后台刷新；命中失败返回 null，不影响用户手填。
	 */
	lookupModelMetadata(id: string): Promise<CatalogModelMetadata | null>;
	/**
	 * 用当前表单中的供应商配置向指定模型发一条最小请求，验证连通性。
	 * 复用已保存供应商密钥（当未直接提供 apiKey 时）；不写入配置、不进入会话事件流。
	 * @returns 测试结果：成功时带回包预览，失败时带已脱敏的错误原因。
	 */
	testModel(input: TestModelRequest): Promise<TestModelResult>;
	/** 新增或更新供应商；`apiKey: "***"` 保留原密钥。 */
	upsertProvider(name: string, draft: ProviderDraft): Promise<SettingsSnapshot>;
	/** 删除供应商。 */
	deleteProvider(name: string): Promise<SettingsSnapshot>;
	/** 重命名供应商，保留原配置（含密钥与 headers）。 */
	renameProvider(from: string, to: string): Promise<SettingsSnapshot>;
	/**
	 * 校验并读取本地图片为会话附件输入；不缩放、不转码。
	 * @throws 文件缺失、格式不支持或边长超过 2000 像素时抛出错误。
	 */
	prepareImage(projectRoot: string, path: string): Promise<SessionImageInput>;
	/**
	 * 抓取网络图片并校验（用户显式粘贴/拖入 URL 时调用）。
	 * @param url http/https 图片地址。
	 * @returns 标准 Base64 数据、像素尺寸与来源 URL。
	 * @throws 目标为私网地址、HTTP 失败、超出体积或格式不受支持时抛出英文错误。
	 */
	prepareImageUrl(url: string): Promise<SessionImageInput>;
	/**
	 * 校验内存图片字节（粘贴/拖拽）；与文件入口同一套格式与尺寸规则。
	 * @param bytes PNG/JPEG/WebP/GIF 原始字节。
	 */
	prepareImageBytes(bytes: Buffer): SessionImageInput;
	/**
	 * 读取历史输入图片附件，供界面渲染对话记录。
	 * @param sessionId 目标会话 ID。
	 * @param attachmentId user.input 事件里记录的附件 ID。
	 * @returns 标准 Base64 数据与原始元数据。
	 * @throws 附件缺失或 ID 非法时抛出错误。
	 */
	readAttachment(
		sessionId: string,
		attachmentId: string,
	): Promise<{
		attachmentId: string;
		mediaType: UserInputImage["mediaType"];
		width: number;
		height: number;
		data: string;
	}>;
	/** 创建共享统一管线的工具执行器。 */
	createPipeline(options: {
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
	}): Promise<ToolPipeline>;
	/**
	 * 为项目准备 MCP 连接：装载配置并在后台启动全部启用的 server。
	 *
	 * 只做配置读取与启动，不等待握手；TUI 启动时先调用它，`mcpStatus` 立刻就有
	 * connecting 状态，首条消息前再由 `awaitMcpStartup` 做一次限时收口。
	 * @param projectRoot 项目根目录；MCP 配置只来自用户级 config.toml。
	 */
	prepareMcp(projectRoot: string, roots?: readonly string[]): Promise<void>;
	/** 限时等待 MCP 启动收口；没有配置 server 时立即返回。 */
	awaitMcpStartup(projectRoot: string, roots?: readonly string[]): Promise<void>;
	/** 当前项目的 MCP 连接状态；尚未准备时返回空数组。 */
	mcpStatus(projectRoot: string, roots?: readonly string[]): readonly McpStatus[];
	/**
	 * 手动重连一个 MCP server。
	 * @throws 没有配置任何 MCP server 或名称不存在时抛出。
	 */
	reconnectMcp(projectRoot: string, name: string, roots?: readonly string[]): Promise<string>;
	/** 检查全部 MCP 连接；没有配置时返回空数组。 */
	healthCheckMcp(projectRoot: string, roots?: readonly string[]): Promise<readonly string[]>;
	/**
	 * 新增或更新一个 MCP server：校验 → 写回 config.toml → 重建运行时连接。
	 * 写盘在缓存失效之前，失败时现有连接不受影响。
	 * @param name server 名（config.toml 的表名，只允许字母数字 - _）。
	 * @param draft 传输方式与参数；校验复用 parseMcpServers。
	 * @returns 规范化后的 server 配置（含推断的 type 与默认值）。
	 */
	upsertMcpServer(
		projectRoot: string,
		name: string,
		draft: McpServerDraft,
		roots?: readonly string[],
	): Promise<McpServerConfig>;
	/** 删除一个 MCP server：写回 config.toml 后重建运行时（删掉最后一个时状态自然为空）。 */
	removeMcpServer(projectRoot: string, name: string, roots?: readonly string[]): Promise<void>;
	/** 重新加载 MCP 配置并重建运行时连接（使用者手改 config.toml 后调用）。 */
	reloadMcp(projectRoot: string, roots?: readonly string[]): Promise<void>;
	/** 将消息投递到活跃会话的 AgentLoop；无可接收的运行时返回 false。 */
	enqueueSessionInput(sessionId: string, input: AgentLoopInput): boolean;
	/**
	 * 运行或恢复一个会话；工具调用始终通过 Harness 管线。
	 * @param session 目标会话及其 append-only 事件流。
	 * @param text 本次用户输入文本；可以为空但仍须提供图片时有效。
	 * @param options 取消信号与图片附件选项。
	 * @returns 会话完整规范消息及运行状态。
	 * @throws 配置无效、输入或替换目标无效、替换落盘前中止，或同会话已有运行时抛出错误。
	 */
	runSession(session: Session, text?: string, options?: RunSessionOptions): Promise<LoopResult>;
	/** 在当前模型或工具步骤结束后暂停指定会话。 */
	pauseSession(sessionId: string): void;
	/** 恢复指定会话的暂停 Loop。 */
	resumeSession(sessionId: string): void;
	/** 取消指定会话当前执行。 */
	abortSession(sessionId: string, reason?: unknown): void;
	/**
	 * 立即压缩会话上下文（/compact）：重放事件流、强制生成摘要并写入 compaction.done。
	 * 之后的新请求与重启后的恢复都会使用折叠后的上下文；原始事件流不动。
	 * @param session 目标会话。
	 * @param options 中止信号。
	 * @returns 压缩统计；上下文不足以压缩时 compacted 为 false。
	 * @throws 配置无效或模型缺少上下文窗口时抛出错误。
	 */
	compactSession(
		session: Session,
		options?: {
			readonly signal?: AbortSignal;
		},
	): Promise<{
		readonly compacted: boolean;
		readonly covered: number;
		readonly tokensBefore: number;
		readonly tokensAfter: number;
		readonly fromSeq: number;
		readonly toSeq: number;
		readonly summaryChars: number;
		readonly degraded: boolean;
	}>;
	/**
	 * 只读审查：在一次性标准模式会话里运行审查子代理，完成后删除该会话。
	 * @param projectRoot 项目根目录。
	 * @param prompt 审查范围/关注点；为空时使用缺省说明。
	 * @param options 中止信号与流式文本回调。
	 * @returns 审查报告文本与运行统计。
	 */
	reviewSession(
		projectRoot: string,
		prompt: string,
		options?: {
			readonly signal?: AbortSignal;
			readonly onText?: (text: string) => void;
			readonly onRetry?: () => void;
			readonly internalWorkspace?: boolean;
		},
	): Promise<{
		readonly report: string;
		readonly turns: number;
		readonly stopReason: "done" | "steps" | "aborted";
	}>;
	/** 校验事件并生成按事件顺序排列的回放数据。 */
	replay(sessionId: string): Promise<readonly EventRecord[]>;
	/**
	 * 导出会话为 JSON 结构化快照、Markdown 或自包含 HTML；按目标扩展名选格式。
	 * @param session 目标会话；导出只读其事件流，不追加、不改写。
	 * @param target 目标路径；相对路径基于项目根解析，缺省为 `<项目根>/moros-<sid>.md`。
	 * @returns 导出结果（经沙箱校验的绝对路径、格式、字节数、是否为新文件）。
	 * @throws 目标越出项目沙箱、落在保护目录、或写入失败时抛出错误。
	 */
	exportSession(
		session: Session,
		target?: string,
		options?: {
			allowOutsideSandbox?: boolean;
		},
	): Promise<SessionExportResult>;
	/**
	 * 聚合会话用量：上下文占用取最近一次请求的输入 token，缓存命中率取累计缓存读取 / 累计总输入。
	 * @param session 目标会话；只读事件流。
	 * @returns 可直接交给页脚显示的指标；无用量事件时各项为 0。
	 */
	getSessionMetrics(session: Session): Promise<SessionMetrics>;
	/**
	 * 按项目聚合跨会话审计记录；数据源是各会话的 append-only 事件流，不再维护第二份投影。
	 * @param projectRoot 项目根目录；只聚合该项目的会话。
	 * @param options grep 为可选正则，匹配整条记录的序列化文本。
	 * @returns 形如 `{ sid, seq, type, summary }` 的记录，按会话创建顺序与 seq 排列。
	 * @throws 正则无效或会话事件流损坏（seq 不连续、末行残缺）时抛出错误。
	 */
	readAudit(
		projectRoot: string,
		options?: {
			grep?: string;
		},
	): Promise<readonly Record<string, unknown>[]>;
	/** 生成项目范围的配置、供应商与本机依赖诊断。 */
	doctor(projectRoot?: string): Promise<DiagnosticReport>;
	/** 按指定项目配置解析当前激活供应商，密钥不会写入诊断或审计。 */
	resolveProvider(projectRoot?: string): Promise<ResolvedProvider | undefined>;
	/**
	 * 读取工作区信任状态与需要展示的资源清单。
	 * @param projectRoot 项目根目录。
	 * @returns required 是否存在需要信任的资源；decision true/false/null（null 待询问）；
	 *          files 信任页展示的配置/技能文件；skillDirectories 项目技能目录。
	 */
	getWorkspaceTrust(
		projectRoot: string,
		roots?: readonly string[],
	): Promise<{
		readonly required: boolean;
		readonly decision: boolean | null;
		readonly files: readonly string[];
		readonly skillDirectories: readonly string[];
	}>;
	/**
	 * 授予工作区信任。
	 * @param projectRoot 项目根目录。
	 * @param remember true 写入 config.toml 的 [trusts] 表；false 只对本次运行生效。
	 */
	acceptWorkspaceTrust(projectRoot: string, remember: boolean, roots?: readonly string[]): Promise<void>;
	/** 拒绝工作区信任并持久化（下次启动不再询问；项目配置与技能保持不生效）。 */
	denyWorkspaceTrust(projectRoot: string, roots?: readonly string[]): Promise<void>;
	/**
	 * 列出可用技能：用户级技能总是可见；项目级技能仅在已信任时可见。
	 * @param projectRoot 项目根目录；省略时只列用户级技能。
	 */
	listSkills(projectRoot?: string, roots?: readonly string[]): Promise<SkillSummary[]>;
	/** 用户级与项目级技能目录（技能页脚注展示实际扫描路径）。 */
	skillsDirectories(projectRoot?: string): {
		readonly user: string;
		readonly allUser: readonly string[];
		readonly project?: string;
	};
	/** 新建用户技能（仅 ~/.moros/skills 可写）。 */
	createSkill(name: string, draft: SkillDraft): Promise<SkillSummary>;
	/** 更新用户技能的描述与正文；路径由调用方从 SkillSummary.path 传入，core 做目录约束校验。 */
	updateSkill(skillPath: string, draft: SkillDraft): Promise<SkillSummary>;
	/** 删除用户技能（整个目录）。 */
	deleteSkill(skillPath: string): Promise<void>;
	/** 读取技能完整文档，供编辑表单回填。 */
	getSkillDocument(skillPath: string): Promise<SkillDocument>;
	/** 从本地目录导入技能到 ~/.moros/skills。 */
	importSkill(sourceDir: string): Promise<SkillSummary>;
}
