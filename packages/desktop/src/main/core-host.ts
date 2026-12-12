import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdir, rmdir } from "node:fs/promises";
import { basename, dirname, join, resolve } from "node:path";

import { clipboard, Notification, dialog, shell, type BrowserWindow } from "electron";

import {
	Core,
	MAX_IMAGE_BYTES_PER_REQUEST,
	MAX_IMAGES_PER_REQUEST,
	SessionBusyError,
	approvalScope,
	assertWorkspaceRoot,
	createApprovalBroker,
	createQuestionBroker,
	formatImageBytes,
	listDirectory,
	watchWorkspace,
	type ApprovalBroker,
	type ApprovalDecision,
	type ApprovalMode,
	type ApprovalRequest,
	type ChangeStats,
	type ConversationEventsPage,
	type DiagnosticReport,
	type DiscoveredModel,
	type DiscoverModelsRequest,
	type FileChangeDiff,
	type McpStatus,
	type ModelCatalog,
	type ProviderDraft,
	type QuestionAnswer,
	type QuestionRequest,
	type QuestionResult,
	type ReasoningEffort,
	type Session,
	type SessionExportResult,
	type TestModelRequest,
	type TestModelResult,
	type SessionImageInput,
	type SessionMeta,
	type SettingsPatch,
	type SettingsSnapshot,
	type SkillSummary,
	type SpecProgress,
	type WorkspaceEntry,
	type WorkspaceWatch,
} from "@moros/core";
import type { ModelMetadata as CatalogModelMetadata } from "@moros/core/config/model-catalog/metadata.ts";
import type { EventRecord } from "@moros/core/events/schema.ts";
import { resolveSandboxPath, unqualifyWorkspacePath } from "@moros/core/harness/path-sandbox.ts";
import { readTextFileAt, type ReadTextFileResult } from "@moros/core/workspace/files.ts";
import { normalizeProjectRoot } from "@moros/core/session/project-dir.ts";
import { VERSION } from "@moros/core/version.ts";
import {
	type AppSnapshot,
	type ApprovalCard,
	type AttachmentReadResult,
	type ChatLiveResult,
	type ChatReplaceUserMessageInput,
	type ChatSendInput,
	type ChatSendResult,
	type CheckpointView,
	type ConfigSummary,
	type FileChangeSummary,
	type GitBranches,
	type GitChange,
	type GitChangeDiff,
	type GitWorkspaceStatus,
	type GitCheckoutResult,
	type LiveState,
	type McpServerDetail,
	type McpServerDraftInput,
	type PickedAttachment,
	type PreparedImage,
	type QueueMessageEditContent,
	type QueueMessageEditInput,
	type QueueSendNowResult,
	type QueuedImage,
	type ProjectConfigView,
	type ProjectSelection,
	type ProjectSnapshot,
	type PushMessage,
	type RecentProject,
	type QueuedMessage,
	type ReviewResult,
	type SessionContext,
	type SessionCreateInput,
	type SessionListQuery,
	type SessionPage,
	type SessionView,
	type SkillDocumentResult,
	type SkillDraftInput,
	type TraceTurn,
	type WorkspaceTarget,
	type WorkspaceTrustView,
} from "../shared/contract.ts";
import { ProviderError } from "@moros/core/llm/retry.ts";
import { describeUserError } from "../shared/errors.ts";
import { classifyRunError, type RunErrorActions } from "../shared/run-error.ts";
import { DesktopGitError, checkoutGitBranch, gitWorkspaceDiff, gitWorkspaceStatus, listGitBranches } from "./_git.ts";
import {
	DesktopWorkspaceError,
	assertProjectDirectory,
	assertWorkspaceRoots,
	createProjectDirectory,
	createTaskWorkspace,
	validateProjectName,
} from "./_workspace.ts";
import { DesktopStore } from "./store.ts";
import { buildTrace } from "./trace.ts";

interface ActiveRun {
	readonly runId: string;
	readonly sessionId: string;
	readonly controller: AbortController;
	readonly startedAt: number;
	paused: boolean;
}

interface QueuedAttachment {
	readonly id: string;
	readonly image: SessionImageInput;
}

interface QueuedEntry {
	readonly id: string;
	readonly sessionId: string;
	readonly text: string;
	readonly images: readonly QueuedAttachment[];
	readonly state: "queued" | "sending";
	/** 重试条目：不落 user.input，上下文已在事件流里，失败后仍可继续重试。 */
	readonly retry?: true;
}

interface ReplacementCommit {
	readonly inputSeq: number;
	readonly onCommit: () => void;
	readonly onReject: (error: unknown) => void;
}

interface MutableLive {
	running: boolean;
	paused: boolean;
	runId: string | undefined;
	text: string;
	reasoning: string;
	readonly toolOutputs: Map<string, string>;
	startedAt: number | undefined;
}

interface PendingStream {
	readonly sessionId: string;
	readonly runId: string;
	readonly kind: "text" | "reasoning" | "tool";
	readonly toolCallId?: string;
	text: string;
	timer?: NodeJS.Timeout;
}

const MAX_QUEUE = 20;
const STREAM_FLUSH_MS = 40;
const MAX_PREPARED_IMAGES = 32;
const PREPARED_IMAGE_TTL_MS = 30 * 60 * 1_000;
const MAX_WARNINGS = 50;
const MAX_PREVIEW_CHARS = 24_000;

export interface DesktopHostOptions {
	readonly userDataDir: string;
	/** 任务根所在的文档目录（Electron 的 app.getPath("documents")）。 */
	readonly documentsDir: string;
	readonly getWindow: () => BrowserWindow | undefined;
	readonly push: (message: PushMessage) => void;
	/** 测试注入；缺省使用真实 Core。 */
	readonly homeDir?: string;
}

/**
 * 桌面端的主进程宿主：持有 Core、当前项目/会话、运行队列与审批队列。
 *
 * 渲染进程只能经 IPC 触达这里的方法；所有权限、沙箱、路径校验仍在 Core。
 * 一个窗口同一时刻只跑一轮对话，切换会话不会中止后台轮次；发送行为按队列串行。
 */
export class DesktopSessionBusyError extends Error {
	constructor() {
		super("会话正在运行或排队，无法执行此操作");
		this.name = "DesktopSessionBusyError";
	}
}

export class DesktopHost {
	readonly #store: DesktopStore;
	readonly #getWindow: () => BrowserWindow | undefined;
	readonly #pushMessage: (message: PushMessage) => void;
	readonly #homeDir: string | undefined;
	readonly #taskRoot: string;
	// 桌面端是交互式界面：审批卡等待用户决定，不设自动拒绝超时（0 = 关闭）；
	// 放弃等待的出口是「停止回合」——中止信号会让挂起的审批按取消收尾。
	readonly #broker: ApprovalBroker = createApprovalBroker({ timeoutMs: 0 });
	// 提问卡：桌面端由用户回答，不自动超时；「停止回合」走中止信号收尾。
	readonly #questionBroker = createQuestionBroker({ timeoutMs: 0 });
	#workspaceOperation: Promise<void> = Promise.resolve();

	#core: Core | undefined;
	#projectRoot: string | undefined;
	/** 当前工作区的全部可读写根；主根始终是 #projectRoot。 */
	#roots: readonly string[] = [];
	/** 最近一次读取到的界面语言偏好；供原生对话框等主进程文案使用。 */
	#languageChoice: "auto" | "zh-CN" | "en" = "auto";
	#current: Session | undefined;
	#sessions = new Map<string, Session>();
	#subscriptions = new Map<string, { readonly session: Session; readonly unsubscribe: () => void }>();
	#createdSessionIds = new Set<string>();
	#readOnlyIds = new Set<string>();
	/** 「上传文件」本次运行内挑过的外部文件（归一化绝对路径）；发送时读取内联的白名单。 */
	#pickedFiles = new Set<string>();
	#metas: SessionMeta[] = [];
	#catalog: ModelCatalog = { providers: [] };
	#warnings: string[] = [];

	#watcher: WorkspaceWatch | undefined;
	/** 每会话一个运行槽位：会话是并发的最小单位（对齐 DSH/opencode 的 per-session 调度）。 */
	#runs = new Map<string, ActiveRun>();
	#runPromises = new Map<string, Promise<void>>();
	#starting = new Set<string>();
	#mutatingSessions = new Set<string>();
	#sessionMutationQueues = new Map<string, Promise<void>>();
	#queues = new Map<string, QueuedEntry[]>();
	#live = new Map<string, MutableLive>();
	#streams = new Map<string, PendingStream>();
	#preparedImages = new Map<string, { image: SessionImageInput; preview: PreparedImage; createdAt: number }>();
	#viewVersion = 0;
	#reviewing = false;
	#disposed = false;

	private constructor(store: DesktopStore, taskRoot: string, options: DesktopHostOptions) {
		this.#store = store;
		this.#taskRoot = taskRoot;
		this.#getWindow = options.getWindow;
		this.#pushMessage = options.push;
		this.#homeDir = options.homeDir;
	}

	/**
	 * 打开桌面本地状态并建立稳定任务根，不创建或恢复会话。
	 * @param options userDataDir/documentsDir 必须是绝对路径；homeDir 仍只控制 Core 存储。
	 * @returns 尚未初始化工作区的宿主；退出时必须 await dispose()。
	 * @throws DesktopWorkspaceError 默认任务目录无法建立或校验时。
	 * @example const host = await DesktopHost.create({ userDataDir, documentsDir, getWindow, push });
	 */
	static async create(options: DesktopHostOptions): Promise<DesktopHost> {
		const taskRoot = await createTaskWorkspace(options.documentsDir);
		const store = await DesktopStore.open(options.userDataDir);
		return new DesktopHost(store, taskRoot, options);
	}

	async rememberWindow(
		bounds: { x: number; y: number; width: number; height: number } | undefined,
		maximized: boolean,
	): Promise<void> {
		await this.#store.rememberWindow(bounds, maximized);
	}

	windowBounds(): { x: number; y: number; width: number; height: number } | undefined {
		return this.#store.windowBounds();
	}

	windowMaximized(): boolean {
		return this.#store.isMaximized();
	}

	/** 持久化侧栏宽度；渲染层拖拽结束后调用，返回钳制后的实际值。 */
	async setSidebarWidth(width: number): Promise<number> {
		const clamped = await this.#store.setSidebarWidth(width);
		this.#push({ type: "sidebar-width", width: clamped });
		return clamped;
	}

	/** 持久化右侧面板宽度；渲染层拖拽结束后调用，返回钳制后的实际值。 */
	async setPanelWidth(width: number): Promise<number> {
		const clamped = await this.#store.setPanelWidth(width);
		this.#push({ type: "panel-width", width: clamped });
		return clamped;
	}

	/**
	 * 建立初始工作区并返回应用快照。
	 * 首次启动始终落在内部任务根的新建任务页：最近项目只保留在侧栏列表，
	 * 不自动打开其工作区或恢复旧会话；已打开的工作区仅刷新快照，避免打断当前任务。
	 */
	async initialize(): Promise<AppSnapshot> {
		return this.#withWorkspace(async () => {
			let project: ProjectSnapshot | undefined;
			if (this.#projectRoot !== undefined) {
				// appState 也是刷新入口；picker-only 更新最近项目不能使它跳到另一个执行根。
				project = await this.projectSnapshot();
			} else {
				project = await this.#prepareWorkspace({ kind: "tasks" });
			}

			return {
				version: VERSION,
				platform: process.platform,
				taskRoot: this.#taskRoot,
				recentProjects: this.#recentProjects(),
				sidebarWidth: this.#store.sidebarWidth(),
				panelWidth: this.#store.panelWidth(),
				pinnedSessionIds: this.#store.pinnedSessionIds(),
				project,
			};
		});
	}

	async openProjectDialog(): Promise<ProjectSnapshot | null> {
		const window = this.#getWindow();
		const result = await showOpenDialog(window, {
			title: (await this.#english()) ? "Open project" : "打开项目",
			properties: ["openDirectory"],
		});
		if (result.canceled || result.filePaths.length === 0) return null;
		const path = result.filePaths[0];
		if (path === undefined) return null;
		return this.openProject(path);
	}

	async openProject(input: string, roots?: readonly string[]): Promise<ProjectSnapshot> {
		return this.#withWorkspace(() => this.#openProject(input, roots));
	}

	/**
	 * 原生选择并登记项目，不打开 Core、不激活历史、不打断运行。
	 * @returns canonical 项目引用与最近项目；用户取消时返回 null，状态不变。
	 * @throws DesktopWorkspaceError 选择无效目录或内部任务根时。
	 * @example const selection = await host.selectProjectDialog();
	 */
	async selectProjectDialog(): Promise<ProjectSelection | null> {
		const result = await showOpenDialog(this.#getWindow(), {
			title: (await this.#english()) ? "Choose project" : "选择项目",
			properties: ["openDirectory"],
		});
		const input = result.filePaths[0];
		if (result.canceled || input === undefined) return null;
		const root = await assertProjectDirectory(input, this.#taskRoot);
		await this.#rememberProject(root);
		return { project: { root, name: basename(root) }, recentProjects: this.#recentProjects() };
	}

	/**
	 * 在用户原生选择的父目录中新建文件夹并登记；不覆盖、不初始化 Git、不切 Core。
	 * @param name 单段项目名称，非法名称在弹出对话框前拒绝。
	 * @returns 新项目引用及最近项目；取消返回 null 且不创建目录。
	 * @throws DesktopWorkspaceError 名称非法、已有同名路径或目录无法访问时。
	 * @example const selection = await host.createProjectDialog("my-project");
	 */
	async createProjectDialog(name: string): Promise<ProjectSelection | null> {
		validateProjectName(name);
		const result = await showOpenDialog(this.#getWindow(), {
			title: (await this.#english()) ? "Choose parent folder for the new project" : "选择新项目的父目录",
			properties: ["openDirectory"],
		});
		const parent = result.filePaths[0];
		if (result.canceled || parent === undefined) return null;
		const root = await createProjectDirectory(parent, name, this.#taskRoot);
		await this.#rememberProject(root);
		return { project: { root, name: basename(root) }, recentProjects: this.#recentProjects() };
	}

	/** 选择并校验本地目录，可一次多选；不登记、不创建，仅用于新建工作区的源文件夹。 */
	async pickDirectory(): Promise<readonly string[] | null> {
		const result = await showOpenDialog(this.#getWindow(), {
			title: (await this.#english()) ? "Choose folders" : "选择本地文件夹",
			properties: ["openDirectory", "multiSelections"],
		});
		if (result.canceled || result.filePaths.length === 0) return null;
		return await assertWorkspaceRoots(result.filePaths, this.#taskRoot);
	}

	/** 把已有本地目录登记为工作区，不创建子目录。 */
	async registerProject(root: string, name?: string, roots?: readonly string[]): Promise<ProjectSelection> {
		const canonical = await assertProjectDirectory(root, this.#taskRoot);
		const allRoots = roots === undefined ? [canonical] : await assertWorkspaceRoots(roots, this.#taskRoot, canonical);
		await this.#rememberProject(canonical, allRoots);
		return {
			project: { root: canonical, name: name?.trim() || basename(canonical), roots: allRoots },
			recentProjects: this.#recentProjects(),
		};
	}

	/**
	 * 准备草稿的明确执行根，不恢复或创建会话；同根保留现有运行/队列。
	 * @param target tasks 使用内部稳定目录，project 使用经校验的明确 root。
	 * @returns 目标工作区的信任、模型和完整快照，供首次发送检查。
	 * @throws DesktopWorkspaceError 跨根时有运行/队列（workspace-busy）或目录无效时。
	 * @example const project = await host.prepareWorkspace({ kind: "tasks" });
	 */
	async prepareWorkspace(target: WorkspaceTarget): Promise<ProjectSnapshot> {
		return this.#withWorkspace(() => this.#prepareWorkspace(target));
	}

	/**
	 * 读取目标工作区生效的默认配置（project > global，经过信任门控）；只读，不切换工作区。
	 * 新建任务页据此显示项目默认模型/档位，避免与实际建出的会话不一致。
	 */
	async workspaceDefaults(target: WorkspaceTarget): Promise<ProjectConfigView> {
		const root = await this.#resolveTarget(target);
		return toProjectConfigView(await this.#requiredCore().getConfigSummary(root));
	}

	/**
	 * 查询已登记项目的本地分支；非 Git 仓库返回空列表。
	 * @param root 最近项目中的目录，不接受任意路径或任务根。
	 * @returns 分支名与当前分支；detached HEAD 时 current 缺省。
	 * @throws DesktopWorkspaceError 目录未登记或不可访问时。
	 * @example const { branches, current } = await host.gitBranches(project.root);
	 */
	async gitBranches(root: string): Promise<GitBranches> {
		const projectRoot = await this.#knownProjectRoot(root);
		return listGitBranches(projectRoot);
	}

	/** 只读查询工作区全部根的 Git 状态；多根时给每条变更标注所属根。 */
	async gitWorkspaceStatus(root: string): Promise<GitWorkspaceStatus> {
		const workspace = await this.#workspaceForRoot(root);
		const statuses = await Promise.all(workspace.roots.map((item) => gitWorkspaceStatus(item)));
		const multi = workspace.roots.length > 1;
		const merge = (group: keyof GitWorkspaceStatus): GitChange[] =>
			statuses.flatMap((status, index) =>
				status[group].map((change) => ({
					...change,
					...(multi ? { root: workspace.roots[index] as string } : {}),
				})),
			);
		return { staged: merge("staged"), unstaged: merge("unstaged"), untracked: merge("untracked") };
	}

	/** 只读查询单个文件的 Git 工作区 Diff，与会话快照 Diff 相互独立。 */
	async gitWorkspaceDiff(root: string, group: GitChangeDiff["group"], path: string): Promise<GitChangeDiff> {
		return gitWorkspaceDiff(await this.#knownProjectRoot(root), group, path);
	}

	/**
	 * 首次发送前切换分支；同一工作区正在运行任务时拒绝，避免改动执行中的目录。
	 * @param root 最近项目中的目录。
	 * @param branch 分支选择器提供的本地分支名，必须仍存在于 refs/heads。
	 * @returns 切换到的分支。
	 * @throws DesktopWorkspaceError 目录未登记或工作区忙时；DesktopGitError 脏工作区或切换失败时。
	 * @example await host.checkoutBranch(project.root, "feature/login");
	 */
	async checkoutBranch(root: string, branch: string): Promise<GitCheckoutResult> {
		const projectRoot = await this.#knownProjectRoot(root);
		// 分支切换会改写该工作区的文件树：只要这个根里有任务在跑（无论是否正在查看它）就拒绝
		if (this.#hasWorkInRoot(projectRoot)) {
			throw new DesktopWorkspaceError("workspace-busy", "当前工作区正在执行任务，暂时无法切换分支");
		}
		const workspace = await this.#workspaceForRoot(root);
		if (workspace.roots.length > 1) {
			const statuses = await Promise.all(workspace.roots.map((item) => gitWorkspaceStatus(item)));
			if (statuses.some((status) => status.staged.length + status.unstaged.length + status.untracked.length > 0)) {
				throw new DesktopGitError("worktree-dirty", "工作区已有未提交改动，请先提交或暂存后再切换分支。");
			}
		}
		return checkoutGitBranch(projectRoot, branch);
	}

	/** 已登记工作区中包含该目录的条目；主根与附加根都允许，防止渲染层传入任意路径。 */
	async #workspaceForRoot(input: string): Promise<{ root: string; requested: string; roots: readonly string[] }> {
		let root: string;
		try {
			root = await assertWorkspaceRoot(input);
		} catch (error) {
			throw new DesktopWorkspaceError("invalid-project", "项目目录不可访问", { cause: error });
		}
		const project = this.#store
			.recentProjects()
			.find((entry) =>
				(entry.roots ?? [entry.root]).some((item) => normalizeProjectRoot(item) === normalizeProjectRoot(root)),
			);
		if (project === undefined) throw new DesktopWorkspaceError("invalid-project", "项目尚未登记，请重新选择");
		return { root: project.root, requested: root, roots: project.roots ?? [project.root] };
	}

	/** Git 接口只接受已登记工作区中的目录，并返回实际请求的那个根。 */
	async #knownProjectRoot(input: string): Promise<string> {
		return (await this.#workspaceForRoot(input)).requested;
	}

	/**
	 * 在系统文件管理器中打开已登记项目目录；不切换执行工作区。
	 * @param root 最近项目中的目录，不接受任意路径或任务根。
	 * @throws DesktopWorkspaceError 目录未登记或打开失败时。
	 */
	async openProjectFolder(root: string): Promise<void> {
		const projectRoot = await this.#knownProjectRoot(root);
		const failure = await shell.openPath(projectRoot);
		if (failure.length > 0) throw new DesktopWorkspaceError("open-folder-failed", "无法打开项目文件夹");
	}

	/** 复制右侧面板产物路径到剪贴板；只接受短文本。 */
	async copyText(text: string): Promise<void> {
		if (text.length === 0 || text.length > 4096) throw new Error("Invalid clipboard text");
		await clipboard.writeText(text);
	}

	/** 在当前项目内校验相对路径后，在系统文件管理器中定位该文件。 */
	async revealWorkspaceFile(path: string): Promise<void> {
		const roots = this.workspaceRoots();
		let absolute: string;
		try {
			absolute = await resolveSandboxPath(roots, unqualifyWorkspacePath(roots, path));
		} catch (error) {
			throw new DesktopWorkspaceError("open-folder-failed", "文件路径不在当前项目内", { cause: error });
		}
		shell.showItemInFolder(absolute);
	}

	/** 在文件管理器中打开任务组会话自己的任务目录（仅任务会话有独立目录）。 */
	async openSessionWorkspace(id: string): Promise<void> {
		const session = await this.#sessionFor(id);
		const workspace = session.meta.workspaceRoot;
		if (workspace === undefined || normalizeProjectRoot(dirname(workspace)) !== normalizeProjectRoot(this.#taskRoot)) {
			throw new DesktopWorkspaceError("open-folder-failed", "该会话没有独立任务目录");
		}
		const failure = await shell.openPath(workspace);
		if (failure.length > 0) throw new DesktopWorkspaceError("open-folder-failed", "无法打开任务文件夹");
	}

	/** 在已登记项目根目录打开系统终端；子进程独立运行，不阻塞主进程。 */
	async openTerminal(root: string): Promise<void> {
		const projectRoot = await this.#knownProjectRoot(root);
		const platform = process.platform;
		let command: string;
		let args: string[];
		if (platform === "win32") {
			command = "cmd.exe";
			args = ["/K", `cd /d "${projectRoot}"`];
		} else if (platform === "darwin") {
			command = "open";
			args = ["-a", "Terminal", projectRoot];
		} else {
			command = "xdg-open";
			args = [projectRoot];
		}
		const child = spawn(command, args, { cwd: projectRoot, detached: true, windowsHide: false, stdio: "ignore" });
		child.on("error", () => {
			// 终端启动失败只记录诊断，不阻断 UI（已通过 #knownProjectRoot 校验路径合法）。
			console.warn(`[moros] 无法打开终端: ${command}`);
		});
		child.unref();
	}

	/** 复制已登记项目的规范路径到剪贴板；不切换执行工作区。 */
	async copyProjectPath(root: string): Promise<void> {
		const projectRoot = await this.#knownProjectRoot(root);
		clipboard.writeText(projectRoot);
	}

	/**
	 * 从最近工作区列表移除；不删除目录或会话，也不影响当前仍在使用的工作区。
	 * @param root 最近工作区中的目录；允许目录已失效，以便清理陈旧记录。
	 * @returns 更新后的最近工作区列表。
	 * @throws DesktopWorkspaceError 未登记时。
	 */
	async forgetProject(root: string): Promise<readonly RecentProject[]> {
		const matching = this.#store
			.recentProjects()
			.find((project) => normalizeProjectRoot(project.root) === normalizeProjectRoot(root));
		if (matching === undefined) throw new DesktopWorkspaceError("invalid-project", "工作区尚未登记");
		await this.#store.forgetProject(matching.root);
		return this.#recentProjects();
	}

	async projectSnapshot(): Promise<ProjectSnapshot> {
		return this.#projectSnapshot(this.#current);
	}

	async listSessions(query: SessionListQuery): Promise<SessionPage> {
		const core = this.#requiredCore();
		const root = query.target === undefined ? this.#requiredProject() : await this.#resolveTarget(query.target);
		const page = await core.listSessionsPage(root, {
			...(query.query === undefined ? {} : { query: query.query }),
			...(query.includeArchived === undefined ? {} : { includeArchived: query.includeArchived }),
			...(query.cursor === undefined ? {} : { cursor: query.cursor }),
			...(query.limit === undefined ? {} : { limit: query.limit }),
		});
		return {
			items: page.items,
			...(page.nextCursor === undefined ? {} : { nextCursor: page.nextCursor }),
		};
	}

	async listArchivedSessions(query: {
		query?: string;
		projectRoot?: string;
		cursor?: number;
		limit?: number;
	}): Promise<{ items: readonly SessionMeta[]; projects: readonly string[]; nextCursor?: number }> {
		return this.#settingsCore().listArchivedSessionsPage(query);
	}

	async restoreArchivedSession(id: string): Promise<void> {
		await this.#withSessionMutation(id, async (session) => {
			const core = this.#requiredCore();
			const restored = await core.restoreArchivedSession(session.meta.id);
			this.#sessions.set(session.meta.id, restored);
			if (this.#current?.meta.id === session.meta.id) this.#current = restored;
			await this.#refreshMetas();
			this.#pushMeta(session.meta.id);
			this.#push({ type: "sessions-changed" });
			await this.#pushViewIfCurrent(session.meta.id);
		});
	}

	async deleteArchivedSession(id: string): Promise<void> {
		await this.#withSessionMutation(id, async (session) => {
			const core = this.#requiredCore();
			const deletedSessionId = session.meta.id;
			await core.deleteArchivedSession(deletedSessionId);
			try {
				await this.#store.unpinSessions([deletedSessionId]);
			} catch (error) {
				console.warn(`[moros] Deleted session ${deletedSessionId}, but could not clear its pin: ${messageOf(error)}`);
			}
			this.#sessions.delete(deletedSessionId);
			this.#readOnlyIds.delete(deletedSessionId);
			this.#createdSessionIds.delete(deletedSessionId);
			this.#live.delete(deletedSessionId);
			this.#dropSubscription(deletedSessionId);
			this.#queues.delete(deletedSessionId);
			this.#pushQueue(deletedSessionId);
			const wasCurrent = this.#current?.meta.id === deletedSessionId;
			if (wasCurrent) this.#current = undefined;
			await this.#refreshMetas();
			this.#push({ type: "sessions-changed" });
			this.#push({ type: "session-pins", ids: this.#store.pinnedSessionIds() });
			if (wasCurrent) {
				const latest = this.#metas.filter((meta) => !meta.archived).at(-1);
				if (latest !== undefined) {
					const context = await this.#activateSession(latest.id);
					this.#push({ type: "session-activated", view: context.session });
				} else this.#push({ type: "session-cleared", sessionId: deletedSessionId });
			}
		});
	}

	/**
	 * 在 input.target 下创建会话并应用会话级草稿选项，不修改全局默认配置。
	 * @param input 必填 target；可覆盖模型、推理强度、审批和计划模式。
	 * @returns 同一执行根的 ProjectSnapshot 与 SessionView。
	 * @throws 目标无效、工作区忙或选项失败时；失败的新会话会删除并释放租约。
	 * @example const context = await host.createSession({ target: { kind: "tasks" }, plan: true });
	 */
	async createSession(input: SessionCreateInput): Promise<SessionContext> {
		return this.#withWorkspace(() => this.#createSession(input));
	}

	/**
	 * 按持久化会话归属跨根激活；只有此入口可改变归属，其他会话动作仍受当前根校验。
	 * @param id 已存在会话的 ID（或 Core 支持的唯一前缀）。
	 * @returns 正确工作区与会话；租约冲突沿用只读行为。
	 * @throws 会话/根无效，或跨根时另一任务仍在运行（workspace-busy）。
	 * @example const context = await host.activateSession(sessionId);
	 */
	async activateSession(id: string): Promise<SessionContext> {
		return this.#withWorkspace(() => this.#activateSession(id));
	}

	async renameSession(id: string, title: string): Promise<void> {
		await this.#withSessionMutation(id, async (session) => {
			this.#assertSessionInProject(session);
			const core = this.#requiredCore();
			await core.renameSession(session, title);
			await core.refreshSessionUnderLease(session);
			await this.#refreshMetas();
			this.#pushMeta(session.meta.id);
			this.#push({ type: "sessions-changed" });
			await this.#pushViewIfCurrent(session.meta.id);
		});
	}

	async archiveSession(id: string, archived: boolean): Promise<void> {
		await this.#withSessionMutation(id, async (session) => {
			this.#assertSessionInProject(session);
			const core = this.#requiredCore();
			await core.archiveSession(session, archived);
			await core.refreshSessionUnderLease(session);
			await this.#refreshMetas();
			this.#pushMeta(session.meta.id);
			this.#push({ type: "sessions-changed" });
			await this.#finishArchiveView(id, archived);
		});
	}

	/**
	 * 归档收尾：归档当前会话时清空视图回新建任务页；非当前会话或取消归档则继续刷新当前视图。
	 * 与删除当前会话一致，空闲时释放租约与订阅，避免归档会话仍占用视图资源。
	 */
	async #finishArchiveView(id: string, archived: boolean): Promise<void> {
		if (!archived || this.#current?.meta.id !== id) {
			await this.#pushViewIfCurrent(id);
			return;
		}
		await this.#releaseIfIdle(id);
		this.#dropSubscriptionIfIdle(id);
		this.#current = undefined;
		this.#push({ type: "session-cleared", sessionId: id });
	}

	async deleteSessions(
		ids: readonly string[],
	): Promise<{ deleted: readonly string[]; failed: readonly { id: string; error: string }[] }> {
		return this.#withWorkspace(() => this.#deleteSessions(ids));
	}

	async #deleteSessions(
		ids: readonly string[],
	): Promise<{ deleted: readonly string[]; failed: readonly { id: string; error: string }[] }> {
		const core = this.#requiredCore();
		const allowed: string[] = [];
		const rejected: { id: string; error: string }[] = [];
		for (const id of ids) {
			try {
				if (this.#hasPendingWork(id)) throw new Error("Session is running or has queued messages");
				const session = await this.#sessionFor(id);
				if (this.#hasPendingWork(session.meta.id)) throw new Error("Session is running or has queued messages");
				allowed.push(session.meta.id);
			} catch (error) {
				rejected.push({ id, error: messageOf(error) });
			}
		}
		const results = await Promise.all(
			allowed.map(async (id) => {
				try {
					await this.#withSessionMutation(id, async () => {
						await core.deleteSession(id);
					});
					return { id, deleted: true as const };
				} catch (error) {
					return { id, deleted: false as const, error: messageOf(error) };
				}
			}),
		);
		const result = {
			deleted: results.flatMap((item) => (item.deleted ? [item.id] : [])),
			failed: results.flatMap((item) => (item.deleted ? [] : [{ id: item.id, error: item.error }])),
		};
		const deletedSet = new Set(result.deleted);
		if (deletedSet.size > 0) await this.#store.unpinSessions(result.deleted);
		const currentId = this.#current?.meta.id;
		const clearedId = currentId !== undefined && deletedSet.has(currentId) ? currentId : undefined;
		for (const id of result.deleted) {
			this.#queues.delete(id);
			this.#sessions.delete(id);
			this.#readOnlyIds.delete(id);
			this.#createdSessionIds.delete(id);
			this.#live.delete(id);
			this.#dropSubscription(id);
			this.#pushQueue(id);
			if (this.#current?.meta.id === id) this.#current = undefined;
		}
		await this.#refreshMetas();
		this.#push({ type: "sessions-changed" });
		if (deletedSet.size > 0) this.#push({ type: "session-pins", ids: this.#store.pinnedSessionIds() });
		if (clearedId !== undefined) {
			const latest = this.#metas.filter((meta) => !meta.archived).at(-1);
			if (latest !== undefined) {
				const context = await this.#activateSession(latest.id);
				this.#push({ type: "session-activated", view: context.session });
			} else {
				this.#push({ type: "session-cleared", sessionId: clearedId });
			}
		}
		return { deleted: result.deleted, failed: [...rejected, ...result.failed] };
	}

	/**
	 * 明确目标根内的重命名；不切换工作区，目标须与会话归属一致。
	 */
	async renameSessionInTarget(id: string, title: string, target: WorkspaceTarget): Promise<void> {
		await this.#withSessionMutation(id, async (session) => {
			const targetRoot = await this.#resolveTarget(target);
			if (normalizeProjectRoot(session.meta.projectRoot) !== normalizeProjectRoot(targetRoot)) {
				throw new Error("Session does not belong to the requested target");
			}
			const core = this.#requiredCore();
			await core.renameSession(session, title);
			await core.refreshSessionUnderLease(session);
			await this.#refreshMetas();
			this.#pushMeta(session.meta.id);
			this.#push({ type: "sessions-changed" });
			await this.#pushViewIfCurrent(session.meta.id);
		});
	}

	/** 明确目标根内的归档/取消归档；不切换工作区。 */
	async archiveSessionInTarget(id: string, archived: boolean, target: WorkspaceTarget): Promise<void> {
		await this.#withSessionMutation(id, async (session) => {
			const targetRoot = await this.#resolveTarget(target);
			if (normalizeProjectRoot(session.meta.projectRoot) !== normalizeProjectRoot(targetRoot)) {
				throw new Error("Session does not belong to the requested target");
			}
			const core = this.#requiredCore();
			await core.archiveSession(session, archived);
			await core.refreshSessionUnderLease(session);
			await this.#refreshMetas();
			this.#pushMeta(session.meta.id);
			this.#push({ type: "sessions-changed" });
			await this.#finishArchiveView(id, archived);
		});
	}

	/**
	 * 明确目标根内的批量删除；当前根沿用现有会话回退，其它根只清理缓存。
	 */
	async deleteSessionsInTarget(
		ids: readonly string[],
		target: WorkspaceTarget,
	): Promise<{ deleted: readonly string[]; failed: readonly { id: string; error: string }[] }> {
		const targetRoot = await this.#resolveTarget(target);
		const isCurrent =
			this.#projectRoot !== undefined && normalizeProjectRoot(this.#projectRoot) === normalizeProjectRoot(targetRoot);
		if (isCurrent) return this.#withWorkspace(() => this.#deleteSessions(ids));

		const allowed: string[] = [];
		const rejected: { id: string; error: string }[] = [];
		for (const id of ids) {
			try {
				const session = await this.#sessionForTarget(id, target);
				allowed.push(session.meta.id);
			} catch (error) {
				rejected.push({ id, error: messageOf(error) });
			}
		}
		const core = this.#requiredCore();
		const results = await Promise.all(
			allowed.map(async (id) => {
				try {
					await this.#withSessionMutation(id, async (session) => {
						if (normalizeProjectRoot(session.meta.projectRoot) !== normalizeProjectRoot(targetRoot)) {
							throw new Error("Session does not belong to the requested target");
						}
						await core.deleteSession(id);
					});
					return { id, deleted: true as const };
				} catch (error) {
					return { id, deleted: false as const, error: messageOf(error) };
				}
			}),
		);
		const deletedIds = results.flatMap((result) => (result.deleted ? [result.id] : []));
		const failed = results
			.flatMap((result) => (result.deleted ? [] : [{ id: result.id, error: result.error }]))
			.concat(rejected);
		if (deletedIds.length > 0) {
			try {
				await this.#store.unpinSessions(deletedIds);
			} catch (error) {
				console.warn(`[moros] Deleted sessions, but could not clear pins: ${messageOf(error)}`);
			}
		}
		for (const id of deletedIds) {
			this.#sessions.delete(id);
			this.#readOnlyIds.delete(id);
			this.#createdSessionIds.delete(id);
			this.#live.delete(id);
			this.#dropSubscription(id);
		}
		await this.#refreshMetas();
		this.#push({ type: "sessions-changed" });
		if (deletedIds.length > 0) this.#push({ type: "session-pins", ids: this.#store.pinnedSessionIds() });
		return { deleted: deletedIds, failed };
	}

	/** 设置或取消侧栏置顶；只接受完整会话 ID，不切换工作区。 */
	async pinSession(id: string, pinned: boolean): Promise<readonly string[]> {
		const session = await this.#requiredCore().openSession(id);
		if (session.meta.id !== id) throw new Error("A full session ID is required");
		const ids = await this.#store.setPinned(id, pinned);
		this.#push({ type: "session-pins", ids });
		return ids;
	}

	/**
	 * 按明确目标根解析会话，并校验归属一致；不依赖当前工作区。
	 */
	async #sessionForTarget(id: string, target: WorkspaceTarget): Promise<Session> {
		const core = this.#settingsCore();
		const targetRoot = await this.#resolveTarget(target);
		const sessionId = await core.resolveSessionId(id);
		const session = core.getSessionLeaseSession(sessionId) ?? (await core.openSessionForMutation(sessionId));
		if (normalizeProjectRoot(session.meta.projectRoot) !== normalizeProjectRoot(targetRoot)) {
			throw new Error("Session does not belong to the requested target");
		}
		return session;
	}

	async forkSession(id: string, uptoSeq?: number): Promise<SessionView> {
		return this.#withWorkspace(async () => {
			const core = this.#requiredCore();
			const source = await this.#sessionFor(id);
			if (this.#hasPendingWork(source.meta.id)) throw new Error("A turn is running in this session");
			const forked = await core.forkSession(source, uptoSeq);
			this.#sessions.set(forked.session.meta.id, forked.session);
			this.#createdSessionIds.add(forked.session.meta.id);
			const context = await this.#activateSession(forked.session.meta.id);
			await this.#refreshMetas();
			this.#push({ type: "sessions-changed" });
			return context.session;
		});
	}

	async exportSession(id: string): Promise<SessionExportResult | null> {
		const core = this.#requiredCore();
		const session = await this.#sessionFor(id);
		const window = this.#getWindow();
		const result = await showSaveDialog(window, {
			title: (await this.#english()) ? "Export session" : "导出会话",
			defaultPath: join(session.meta.projectRoot, `moros-${session.meta.id}.md`),
			filters: [
				{ name: "Markdown", extensions: ["md"] },
				{ name: "JSON", extensions: ["json"] },
				{ name: "HTML", extensions: ["html"] },
			],
		});
		if (result.canceled || result.filePath === undefined) return null;
		return core.exportSession(session, result.filePath, { allowOutsideSandbox: true });
	}

	async replaySession(id: string): Promise<readonly EventRecord[]> {
		const session = await this.#sessionFor(id);
		return this.#requiredCore().readEvents(session);
	}

	async eventsPage(id: string, beforeSeq?: number, limit?: number): Promise<ConversationEventsPage> {
		const core = this.#requiredCore();
		const session = await this.#sessionFor(id);
		return core.readConversationEventsPage(session, {
			...(beforeSeq === undefined ? {} : { beforeSeq }),
			...(limit === undefined ? {} : { limit }),
		});
	}

	/**
	 * 对某条 llm.response 事件写入点赞/点踩反馈。
	 * 先校验 targetSeq 确实指向一条 llm.response，避免渲染层伪造反馈到任意事件。
	 */
	async messageFeedback(sessionId: string, targetSeq: number, rating: "up" | "down" | "none"): Promise<void> {
		const core = this.#requiredCore();
		const session = await this.#sessionFor(sessionId);
		const events = await core.readEvents(session);
		const target = events.find((event) => event.seq === targetSeq);
		if (target?.type !== "llm.response") throw new Error(`Feedback target is not a response: ${targetSeq}`);
		await session.append({ type: "message.feedback", payload: { targetSeq, rating } });
	}

	async sessionChanges(id?: string): Promise<readonly FileChangeSummary[]> {
		const core = this.#requiredCore();
		const session = id === undefined ? this.#requireCurrent() : await this.#sessionFor(id);
		const events = await core.readEvents(session);
		const changes: FileChangeSummary[] = [];
		for (const event of events) {
			if (event.type === "file.changed") {
				changes.push({ seq: event.seq, path: event.payload.path, op: event.payload.op, ts: event.ts });
			}
		}
		return changes.slice(-500);
	}

	/** 会话级净变更统计（按文件去重），供对话区摘要条展示。 */
	async changeStats(id: string): Promise<ChangeStats> {
		return this.#requiredCore().changeStats(id);
	}

	async checkpoint(): Promise<CheckpointView | null> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		const latest = await core.latestCheckpoint(session);
		if (latest === undefined) return null;
		return {
			id: latest.id,
			seq: latest.seq,
			...(latest.ts === undefined ? {} : { ts: latest.ts }),
			files: latest.files.map((file) => ({ path: file.path, op: file.op })),
		};
	}

	async rollbackStep(): Promise<void> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		if (this.#hasPendingWork(session.meta.id)) throw new Error("A turn is running; wait for it to finish");
		await core.rollbackStep(session);
		await this.#pushViewIfCurrent(session.meta.id);
	}

	/** 撤销本次会话的全部文件改动（整任务回滚）。 */
	async rollbackTask(): Promise<void> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		if (this.#hasPendingWork(session.meta.id)) throw new Error("A turn is running; wait for it to finish");
		await core.rollbackTask(session);
		await this.#pushViewIfCurrent(session.meta.id);
	}

	async restoreCheckpoint(id: string): Promise<{ restored: number; removed: number }> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		if (this.#hasPendingWork(session.meta.id)) throw new Error("A turn is running; wait for it to finish");
		const result = await core.restoreCheckpoint(session, id);
		await this.#pushViewIfCurrent(session.meta.id);
		return result;
	}

	async compactSession(): Promise<{
		compacted: boolean;
		covered: number;
		tokensBefore: number;
		tokensAfter: number;
		degraded: boolean;
	}> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		if (this.#hasPendingWork(session.meta.id)) throw new Error("A turn is already running");
		const result = await core.compactSession(session);
		await this.#pushViewIfCurrent(session.meta.id);
		return {
			compacted: result.compacted,
			covered: result.covered,
			tokensBefore: result.tokensBefore,
			tokensAfter: result.tokensAfter,
			degraded: result.degraded,
		};
	}

	async reviewSession(prompt: string): Promise<ReviewResult> {
		const core = this.#requiredCore();
		const root = this.#requiredProject();
		if (this.#reviewing) throw new Error("A review is already running");
		if (this.#reviewing) throw new Error("A review is already running");
		this.#reviewing = true;
		const runId = randomUUID();
		const sessionId = this.#current?.meta.id ?? "";
		this.#push({ type: "review", sessionId, runId, state: "running" });
		try {
			const result = await core.reviewSession(root, prompt, {
				...(normalizeProjectRoot(root) === normalizeProjectRoot(this.#taskRoot) ? { internalWorkspace: true } : {}),
			});
			this.#push({ type: "review", sessionId, runId, state: "done", report: result.report });
			return result;
		} catch (error) {
			this.#push({
				type: "review",
				sessionId,
				runId,
				state: "error",
				error: describeUserError(error, this.#errorLocale()),
			});
			throw error;
		} finally {
			this.#reviewing = false;
		}
	}

	async send(input: ChatSendInput): Promise<ChatSendResult> {
		return this.#withWorkspace(() => this.#send(input));
	}

	/**
	 * 重试最近一次失败的运行：不追加用户输入，由事件流恢复上下文后重新请求模型。
	 * 错误条上的「重试」走这里；与发送一样受会话状态与信任校验约束。
	 */
	retry(): Promise<void> {
		return this.#withWorkspace(async () => {
			const session = this.#requireCurrent();
			const sessionId = session.meta.id;
			if (this.#hasPendingWork(sessionId)) throw new Error("Session is running or has queued messages");
			if (this.#reviewing) throw new Error("A review is running; wait for it to finish");
			if (this.#readOnlyIds.has(sessionId)) throw new Error("Session is read-only: it is open in another window");
			const trust = await this.#readTrust();
			if (trust.required && trust.decision === null) {
				throw new Error("Workspace trust is required before sending a message");
			}
			// 空文本 entry：AgentLoop 不落 user.input，直接恢复上下文重发请求。
			await this.#startRun({ id: randomUUID(), sessionId, text: "", images: [], state: "queued", retry: true });
		});
	}

	/** 运行以 error 收尾：推送错误条消息、结构化失败信息与可执行动作。 */
	#pushRunError(
		sessionId: string,
		runId: string,
		failure: { readonly error: unknown; readonly status?: number; readonly errorType?: string },
		actions: RunErrorActions,
		source: "llm" | "run",
	): void {
		this.#push({
			type: "run",
			sessionId,
			runId,
			state: "error",
			error: describeUserError(failure.error, this.#errorLocale()),
			...(failure.status === undefined ? {} : { errorStatus: failure.status }),
			...(failure.errorType === undefined ? {} : { errorType: failure.errorType }),
			errorSource: source,
			errorActions: actions,
		});
	}

	replaceUserMessage(input: ChatReplaceUserMessageInput): Promise<void> {
		// 工作区队列只等到回合启动；IPC 则等到替换消息落盘，不等模型回复。
		return new Promise<void>((resolve, reject) => {
			void this.#withWorkspace(async () => {
				const entry = await this.#prepareChatEntry(input);
				if (this.#hasPendingWork(entry.sessionId)) throw new DesktopSessionBusyError();
				await this.#startRun(entry, {
					inputSeq: input.inputSeq,
					onCommit: () => {
						for (const id of input.imageIds ?? []) this.#preparedImages.delete(id);
						resolve();
					},
					onReject: reject,
				});
			}).catch(reject);
		});
	}

	async #prepareChatEntry(input: ChatSendInput): Promise<QueuedEntry> {
		const session = this.#requireCurrent();
		if (input.sessionId !== session.meta.id) throw new Error("The active session changed; send again");
		if (this.#mutatingSessions.has(session.meta.id)) throw new Error("Session is being updated; try again shortly");
		if (this.#reviewing) throw new Error("A review is running; wait for it to finish");
		if (this.#readOnlyIds.has(session.meta.id)) throw new Error("Session is read-only: it is open in another window");
		const trust = await this.#readTrust();
		if (trust.required && trust.decision === null) {
			throw new Error("Workspace trust is required before sending a message");
		}
		const text = input.text.trim();
		const imageIds = input.imageIds ?? [];
		if (text.length === 0 && imageIds.length === 0) throw new Error("Message is empty");
		this.#prunePreparedImages();
		const images = imageIds.map((id) => {
			const entry = this.#preparedImages.get(id);
			if (entry === undefined) throw new Error("An attached image has expired; attach it again");
			return { id: randomUUID(), image: entry.image };
		});
		const totalBytes = images.reduce((sum, image) => sum + Buffer.byteLength(image.image.data, "base64"), 0);
		if (images.length > MAX_IMAGES_PER_REQUEST) {
			throw new Error(`Too many images: ${images.length}; the maximum per message is ${MAX_IMAGES_PER_REQUEST}`);
		}
		if (totalBytes > MAX_IMAGE_BYTES_PER_REQUEST) {
			throw new Error(
				`Images total ${formatImageBytes(totalBytes)}; the maximum is ${formatImageBytes(MAX_IMAGE_BYTES_PER_REQUEST)}`,
			);
		}

		return { id: randomUUID(), sessionId: session.meta.id, text, images, state: "queued" };
	}

	async #send(input: ChatSendInput): Promise<ChatSendResult> {
		const entry = await this.#prepareChatEntry(input);
		const { sessionId } = entry;
		// 会话是并发的最小单位：同会话排队串行，不同会话立即并行启动
		if (this.#mutatingSessions.has(sessionId)) throw new Error("Session is being updated; try again shortly");
		const queued = this.#runs.has(sessionId) || this.#starting.has(sessionId);
		if (queued) {
			const entries = this.#queues.get(sessionId) ?? [];
			if (entries.length >= MAX_QUEUE) {
				throw new Error(`Queue is full (${MAX_QUEUE})`);
			}
			this.#enqueueQueue(entry);
			this.#pushQueue(sessionId);
		} else {
			await this.#startRun(entry);
		}
		for (const id of input.imageIds ?? []) this.#preparedImages.delete(id);
		return { queued };
	}

	abort(): void {
		// 停止按钮属于当前会话：并行多任务时只停当前会话的回合，不影响其他会话
		const sessionId = this.#current?.meta.id;
		if (sessionId === undefined) return;
		const run = this.#runs.get(sessionId);
		if (run === undefined) return;
		// 先让 Core 以 user 原因中止：AgentLoop 只认首个中止原因，事件流据此区分
		// 「用户停止」与「外部中断」。随后再中止宿主 signal，兜住 Core 已收尾的情况。
		try {
			this.#requiredCore().abortSession(sessionId, "user");
		} catch {
			// Loop 已收尾时没有可中止对象；外部 signal 仍能停掉这一轮。
		}
		run.controller.abort("user");
	}

	liveState(sessionId?: string): ChatLiveResult {
		const id = sessionId ?? this.#requireCurrent().meta.id;
		return {
			sessionId: id,
			live: this.#liveState(id),
			queued: this.#queueSnapshot(id),
		};
	}

	clearQueue(): void {
		// 队列按会话隔离；清空只影响当前会话，后台会话的排队消息不能被顺手丢弃。
		const session = this.#current;
		if (session === undefined) return;
		if (this.#readOnlyIds.has(session.meta.id)) {
			throw new Error("Session is read-only: it is open in another window");
		}
		const entries = this.#queues.get(session.meta.id) ?? [];
		const remaining = entries.filter((entry) => entry.state === "sending");
		if (remaining.length === 0) this.#queues.delete(session.meta.id);
		else this.#queues.set(session.meta.id, remaining);
		this.#pushQueue(session.meta.id);
	}

	queueItem(sessionId: string, id: string): QueueMessageEditContent {
		this.#requireQueueSession(sessionId);
		const entry = this.#findQueuedEntry(sessionId, id);
		return {
			id: entry.id,
			text: entry.text,
			images: entry.images.map(({ id: imageId, image }) => ({
				...toQueuedImage(imageId, image),
				dataUrl: `data:${image.mediaType};base64,${image.data}`,
			})),
		};
	}

	editQueueItem(input: QueueMessageEditInput): void {
		this.#requireQueueSession(input.sessionId);
		const entries = this.#queues.get(input.sessionId) ?? [];
		const index = entries.findIndex((entry) => entry.id === input.id && entry.state === "queued");
		if (index < 0) throw new Error("Queued message is no longer editable");
		const existing = entries[index]!;
		if (input.text.trim().length === 0 && input.images.length === 0) throw new Error("Message is empty");
		if (input.images.length > MAX_IMAGES_PER_REQUEST) {
			throw new Error(`Too many images: ${input.images.length}; the maximum is ${MAX_IMAGES_PER_REQUEST}`);
		}
		this.#prunePreparedImages();
		const used = new Set<string>();
		const images = input.images.map((reference): QueuedAttachment => {
			if (used.has(`${reference.type}:${reference.id}`)) throw new Error("Duplicate image in queued message");
			used.add(`${reference.type}:${reference.id}`);
			if (reference.type === "existing") {
				const attachment = existing.images.find((image) => image.id === reference.id);
				if (attachment === undefined) throw new Error("Queued image is no longer available");
				return attachment;
			}
			const prepared = this.#preparedImages.get(reference.id);
			if (prepared === undefined) throw new Error("An attached image has expired; attach it again");
			return { id: randomUUID(), image: prepared.image };
		});
		const totalBytes = images.reduce((sum, attachment) => sum + Buffer.byteLength(attachment.image.data, "base64"), 0);
		if (totalBytes > MAX_IMAGE_BYTES_PER_REQUEST) {
			throw new Error(
				`Images total ${formatImageBytes(totalBytes)}; the maximum is ${formatImageBytes(MAX_IMAGE_BYTES_PER_REQUEST)}`,
			);
		}
		const updated = [...entries];
		updated[index] = { ...existing, text: input.text.trim(), images };
		this.#queues.set(input.sessionId, updated);
		this.#pushQueue(input.sessionId);
	}

	deleteQueueItem(sessionId: string, id: string): void {
		this.#requireQueueSession(sessionId);
		const entries = this.#queues.get(sessionId) ?? [];
		const index = entries.findIndex((entry) => entry.id === id && entry.state === "queued");
		if (index < 0) throw new Error("Queued message is no longer deletable");
		entries.splice(index, 1);
		if (entries.length === 0) this.#queues.delete(sessionId);
		this.#pushQueue(sessionId);
	}

	reorderQueue(sessionId: string, ids: readonly string[]): void {
		this.#requireQueueSession(sessionId);
		const entries = this.#queues.get(sessionId) ?? [];
		const sending = entries.filter((entry) => entry.state === "sending");
		const queued = entries.filter((entry) => entry.state === "queued");
		if (ids.length !== queued.length || new Set(ids).size !== ids.length) throw new Error("Invalid queue order");
		const byId = new Map(queued.map((entry) => [entry.id, entry]));
		const reordered = ids.map((id) => {
			const entry = byId.get(id);
			if (entry === undefined) throw new Error("Invalid queue order");
			return entry;
		});
		const next = [...sending, ...reordered];
		if (next.length === 0) this.#queues.delete(sessionId);
		else this.#queues.set(sessionId, next);
		this.#pushQueue(sessionId);
	}

	async sendQueueItemNow(sessionId: string, id: string): Promise<QueueSendNowResult> {
		this.#requireQueueSession(sessionId);
		const entries = this.#queues.get(sessionId) ?? [];
		const index = entries.findIndex((entry) => entry.id === id && entry.state === "queued");
		if (index < 0) throw new Error("Queued message is no longer available");
		const entry = entries[index]!;
		const running = this.#runs.has(sessionId);
		if (running) {
			const accepted = this.#requiredCore().enqueueSessionInput(sessionId, {
				id: entry.id,
				text: entry.text,
				images: entry.images.map(({ image }) => image),
			});
			if (accepted) {
				entries.splice(index, 1);
				entries.unshift({ ...entry, state: "sending" });
				this.#pushQueue(sessionId);
				return { state: "inserted" };
			}
		}
		if (this.#starting.has(sessionId) || running) {
			entries.splice(index, 1);
			entries.unshift(entry);
			this.#pushQueue(sessionId);
			return { state: "queued" };
		}
		entries.splice(index, 1);
		if (entries.length === 0) this.#queues.delete(sessionId);
		this.#pushQueue(sessionId);
		try {
			await this.#startRun(entry);
			return { state: "started" };
		} catch (error) {
			// 启动失败时回到原来位置，不让一次失败的「立即发送」改变队列顺序。
			const remaining = this.#queues.get(sessionId) ?? [];
			remaining.splice(Math.min(index, remaining.length), 0, entry);
			this.#queues.set(sessionId, remaining);
			this.#pushQueue(sessionId);
			throw error;
		}
	}

	respondApproval(id: string, decision: ApprovalDecision): void {
		this.#broker.respond(id, decision);
	}

	respondUserQuestion(id: string, answers: readonly QuestionAnswer[]): void {
		this.#questionBroker.respond(id, answers);
	}

	declineUserQuestion(id: string): void {
		this.#questionBroker.decline(id);
	}

	/** 文件面板与附件读取的根：任务会话用自己分配的任务目录，其它会话用视图工作区根。 */
	workspaceRoot(): string {
		return this.#current?.meta.workspaceRoot ?? this.#requiredProject();
	}

	/** 文件操作的全部沙箱根：任务会话沿用其独立任务目录，普通会话用工作区登记的全部根。 */
	workspaceRoots(): readonly string[] {
		return (
			this.#current?.meta.roots ??
			(this.#current?.meta.workspaceRoot === undefined ? this.#roots : [this.workspaceRoot()])
		);
	}

	async workspaceList(path: string, includeHidden?: boolean): Promise<readonly WorkspaceEntry[]> {
		return listDirectory(this.workspaceRoots(), path, includeHidden === undefined ? {} : { includeHidden });
	}

	async diff(seq: number): Promise<FileChangeDiff> {
		return this.#requiredCore().diffChange(this.#requireCurrent().meta.id, seq);
	}

	async trace(sessionId?: string): Promise<readonly TraceTurn[]> {
		const core = this.#requiredCore();
		const session = sessionId === undefined ? this.#requireCurrent() : await this.#sessionFor(sessionId);
		return buildTrace(await core.readEvents(session));
	}

	async settings(): Promise<SettingsSnapshot> {
		const snapshot = await this.#requiredCore().getSettings();
		this.#languageChoice = snapshot.config.ui.language;
		return snapshot;
	}

	async userInstructions(): Promise<Awaited<ReturnType<Core["getUserInstructions"]>>> {
		return this.#settingsCore().getUserInstructions();
	}

	async saveUserInstructions(content: string, expectedRevision: string | null) {
		return this.#settingsCore().saveUserInstructions(content, expectedRevision);
	}

	async updateSettings(patch: SettingsPatch): Promise<SettingsSnapshot> {
		const core = this.#requiredCore();
		// 设置补丁也能改默认模型（草稿期选择走这里）；写前按注册表校验，避免写入幽灵引用。
		if (patch.provider !== undefined || patch.model !== undefined) {
			if (patch.provider === undefined || patch.model === undefined) {
				throw new Error("provider and model must be updated together");
			}
			const catalog = await core.listModels(this.#projectRoot ?? "");
			const provider = catalog.providers.find((entry) => entry.name === patch.provider);
			if (provider === undefined) throw new Error(`Unknown provider: ${patch.provider}`);
			if (!provider.models.some((entry) => entry.id === patch.model)) {
				throw new Error(`Unknown model: ${patch.provider}/${patch.model}`);
			}
		}
		const snapshot = await core.updateSettings(patch);
		this.#languageChoice = snapshot.config.ui.language;
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
		return snapshot;
	}

	async upsertProvider(name: string, draft: ProviderDraft): Promise<SettingsSnapshot> {
		const snapshot = await this.#requiredCore().upsertProvider(name, draft);
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
		return snapshot;
	}

	async deleteProvider(name: string): Promise<SettingsSnapshot> {
		const snapshot = await this.#requiredCore().deleteProvider(name);
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
		return snapshot;
	}

	async renameProvider(from: string, to: string): Promise<SettingsSnapshot> {
		const snapshot = await this.#requiredCore().renameProvider(from, to);
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
		return snapshot;
	}

	async revealSecret(name: string): Promise<string> {
		return this.#requiredCore().revealProviderSecret(name);
	}

	async discoverModels(input: DiscoverModelsRequest): Promise<readonly DiscoveredModel[]> {
		return this.#requiredCore().discoverModels(input);
	}

	async testModel(input: TestModelRequest): Promise<TestModelResult> {
		return this.#requiredCore().testModel(input);
	}

	async lookupModelMetadata(id: string): Promise<CatalogModelMetadata | null> {
		return this.#requiredCore().lookupModelMetadata(id);
	}

	async models(): Promise<ModelCatalog> {
		await this.#refreshCatalog();
		return this.#catalog;
	}

	async configSummary(): Promise<ConfigSummary> {
		const summary = await this.#requiredCore().getConfigSummary(this.#requiredProject());
		return summary as unknown as ConfigSummary;
	}

	async selectModel(provider: string, model: string): Promise<void> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		const catalog = await core.listModels(this.#requiredProject());
		const providerEntry = catalog.providers.find((entry) => entry.name === provider);
		if (!providerEntry?.models.some((entry) => entry.id === model)) {
			throw new Error(`Unknown model: ${provider}/${model}`);
		}
		const previous = await core.getSelectedModel(session);
		await core.selectModel(session, provider, model);
		// 同步写回全局默认：重启或新建任务都从这次选择开始；已有会话的会话级选择不受影响。
		if (await this.#saveDefault(session.meta.id, core.setDefaultModel(provider, model))) {
			await this.#pushSettings();
		}
		const next = { provider, model };
		const changed = previous === undefined || previous.provider !== provider || previous.model !== model;
		if (changed) {
			// 运行中切换的模型在下一轮才生效；标记该事件以便分隔线延后到下一轮显示。
			const appliesNextTurn = this.#hasPendingWork(session.meta.id);
			await session.append({
				type: "model.changed",
				payload: {
					from: previous === undefined ? "默认模型" : this.#modelLabel(catalog, previous),
					to: this.#modelLabel(catalog, next),
					fromModel: previous === undefined ? "" : `${previous.provider}/${previous.model}`,
					toModel: `${provider}/${model}`,
					appliesNextTurn,
				},
			});
		}
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(session.meta.id);
	}

	/** 在模型目录中解析模型显示名：优先 name，无则回退模型 ID。 */
	#modelLabel(catalog: ModelCatalog, ref: { provider: string; model: string }): string {
		return (
			catalog.providers.find((entry) => entry.name === ref.provider)?.models.find((entry) => entry.id === ref.model)
				?.name ?? ref.model
		);
	}

	async selectEffort(effort: ReasoningEffort): Promise<void> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		core.selectEffort(session, effort);
		// 同 selectModel：选择同时成为全局默认，重启后新任务沿用；已有会话仍是各自的选择。
		if (await this.#saveDefault(session.meta.id, core.setDefaultEffort(effort))) {
			await this.#pushSettings();
		}
		await this.#pushViewIfCurrent(session.meta.id);
	}

	/**
	 * 写回全局默认失败只提示、不抛出：选择已经在本会话生效，配置写不进去不该把切换回滚成失败。
	 * @param sessionId 提示落点会话。
	 * @param operation 配置写回任务。
	 * @returns 是否写回成功；成功后调用方刷新 renderer 的设置快照。
	 */
	async #saveDefault(sessionId: string, operation: Promise<void>): Promise<boolean> {
		try {
			await operation;
			return true;
		} catch (error) {
			const detail = messageOf(error);
			this.#inlineNotice(
				sessionId,
				"warn",
				this.#errorLocale() === "en"
					? `Could not save the default model settings: ${detail}`
					: `无法保存默认模型设置：${detail}`,
			);
			return false;
		}
	}

	/** 推送最新设置快照：会话切换写回默认后，草稿默认值/设置页不能继续用旧配置。 */
	async #pushSettings(): Promise<void> {
		try {
			this.#push({ type: "settings", settings: await this.#requiredCore().getSettings() });
		} catch (error) {
			console.warn(`[moros] Could not refresh settings: ${messageOf(error)}`);
		}
	}

	async selectApproval(mode: ApprovalMode): Promise<void> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		const sessionId = session.meta.id;
		core.setSessionApproval(session, mode);
		// 切到完全访问：即时放行当前会话挂起的审批卡，避免它继续阻塞运行；
		// 后续工具调用已由 setPolicy 切到 yolo，不再弹卡。
		if (mode === "yolo") this.#broker.allowSession(sessionId);
		await this.#pushViewIfCurrent(sessionId);
	}

	async setPlan(enabled: boolean): Promise<boolean> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		core.setSessionPlan(session, enabled);
		await this.#pushViewIfCurrent(session.meta.id);
		return core.isSessionPlan(session);
	}

	/** 开始一个 spec：只建立会话级状态并创建目录；首条产出由界面把目标作为用户消息发出。 */
	async specStart(goal: string): Promise<{ slug: string }> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		const result = await core.startSpec(session, goal);
		await this.#pushViewIfCurrent(session.meta.id);
		return result;
	}

	/** 恢复既有 spec：从磁盘推断阶段；返回的指令由界面作为下一条用户消息发出。 */
	async specResume(name: string): Promise<{ slug: string; stage: SpecProgress; prompt: string }> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		const result = await core.resumeSpec(session, name);
		await this.#pushViewIfCurrent(session.meta.id);
		return result;
	}

	/** 离开 spec 编写叠加层；已批准的文档保留在磁盘上。 */
	async specLeave(): Promise<void> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		core.leaveSpec(session);
		await this.#pushViewIfCurrent(session.meta.id);
	}

	/** 批准当前计划：内核落盘为 Markdown 并退出计划模式；返回的指令由界面作为下一条用户消息发出。 */
	async planApprove(): Promise<{ path: string; prompt: string }> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		const result = await core.approvePlan(session);
		await this.#pushViewIfCurrent(session.meta.id);
		return result;
	}

	/** 批准当前阶段：内核落盘并推进；返回的指令由界面作为下一条用户消息发出。 */
	async specApprove(): Promise<{ slug: string; nextStage: SpecProgress; prompt: string }> {
		const core = this.#requiredCore();
		const session = this.#requireCurrent();
		const result = await core.approveSpecStage(session);
		await this.#pushViewIfCurrent(session.meta.id);
		return result;
	}

	async skills(): Promise<readonly SkillSummary[]> {
		return this.#requiredCore().listSkills(this.#requiredProject(), this.#roots);
	}

	/**
	 * 新增或更新用户技能：path 省略时新建（draft.name 为目录名），传入时更新该路径的技能。
	 * 写操作前检查工作区是否有回合在飞，避免运行中技能清单变化。
	 */
	async upsertSkill(draft: SkillDraftInput, path?: string): Promise<SkillSummary> {
		this.#assertNoPendingWork();
		const core = this.#requiredCore();
		return path === undefined
			? core.createSkill(draft.name, { description: draft.description, body: draft.body })
			: core.updateSkill(path, { description: draft.description, body: draft.body });
	}

	async removeSkill(path: string): Promise<void> {
		this.#assertNoPendingWork();
		await this.#requiredCore().deleteSkill(path);
	}

	async skillDetail(path: string): Promise<SkillDocumentResult> {
		return this.#requiredCore().getSkillDocument(path);
	}

	/** 弹出原生目录选择器，把选中的技能目录导入 ~/.moros/skills；取消返回 null。 */
	async importSkill(): Promise<SkillSummary | null> {
		this.#assertNoPendingWork();
		const result = await showOpenDialog(this.#getWindow(), {
			title: (await this.#english())
				? "Choose skill directory (must contain SKILL.md)"
				: "选择技能目录（需含 SKILL.md）",
			properties: ["openDirectory"],
		});
		if (result.canceled || result.filePaths[0] === undefined) return null;
		return this.#requiredCore().importSkill(result.filePaths[0]);
	}

	async trustAccept(remember: boolean): Promise<WorkspaceTrustView> {
		const core = this.#requiredCore();
		const root = this.#requiredProject();
		await core.acceptWorkspaceTrust(root, remember, this.#roots);
		try {
			await core.prepareMcp(root, this.#roots);
		} catch (error) {
			console.warn(`[moros] Could not start MCP servers: ${messageOf(error)}`);
		}
		const trust = await this.#readTrust();
		this.#push({ type: "trust", trust });
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
		return trust;
	}

	async trustDeny(): Promise<WorkspaceTrustView> {
		const core = this.#requiredCore();
		const root = this.#requiredProject();
		await core.denyWorkspaceTrust(root, this.#roots);
		const trust = await this.#readTrust();
		this.#push({ type: "trust", trust });
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
		return trust;
	}

	mcpStatus(): readonly McpStatus[] {
		return this.#requiredCore().mcpStatus(this.#requiredProject(), this.#roots);
	}

	async mcpReconnect(name: string): Promise<string> {
		return this.#requiredCore().reconnectMcp(this.#requiredProject(), name, this.#roots);
	}

	async mcpHealth(): Promise<readonly string[]> {
		return this.#requiredCore().healthCheckMcp(this.#requiredProject(), this.#roots);
	}

	/** 当前工作区是否有回合在飞；有则拒绝改 MCP/Skills 配置，避免运行中能力面不一致。 */
	#assertNoPendingWork(): void {
		const root = this.#requiredProject();
		if (this.#hasWorkInRoot(root))
			throw new Error("A turn is running; wait for it to finish before changing MCP servers or skills");
	}

	async upsertMcpServer(name: string, draft: McpServerDraftInput): Promise<McpServerDetail> {
		this.#assertNoPendingWork();
		const core = this.#requiredCore();
		const config = await core.upsertMcpServer(this.#requiredProject(), name, draft, this.#roots);
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
		// 详情只回填表单暴露的字段；高级项由 writer 编辑时原位保留。
		return config.type === "stdio"
			? { name: config.name, type: "stdio", command: config.command ?? "", args: config.args, env: config.env }
			: { name: config.name, type: config.type, url: config.url ?? "", headers: config.headers };
	}

	async removeMcpServer(name: string): Promise<void> {
		this.#assertNoPendingWork();
		await this.#requiredCore().removeMcpServer(this.#requiredProject(), name, this.#roots);
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
	}

	async reloadMcp(): Promise<void> {
		this.#assertNoPendingWork();
		await this.#requiredCore().reloadMcp(this.#requiredProject(), this.#roots);
		await this.#refreshCatalog();
		await this.#pushViewIfCurrent(this.#current?.meta.id);
	}

	async mcpServerDetail(name: string): Promise<McpServerDetail | null> {
		// 完整字段只在 core 的已解析配置里；configSummary 只有 name/type/enabled，回填会得到空表单。
		const loaded = await this.#requiredCore().loadConfig(this.#requiredProject());
		const config = loaded.config.mcpServers.find((server) => server.name === name);
		if (config === undefined) return null;
		// 表单未覆盖的高级项（timeout/disabled）由 core writer 在 upsert 时原位保留。
		return config.type === "stdio"
			? { name, type: "stdio", command: config.command ?? "", args: config.args, env: config.env }
			: { name, type: config.type, url: config.url ?? "", headers: config.headers };
	}

	async prepareImageFromDialog(): Promise<PreparedImage | null> {
		const window = this.#getWindow();
		const result = await showOpenDialog(window, {
			title: (await this.#english()) ? "Attach image" : "附加图片",
			properties: ["openFile"],
			filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif"] }],
		});
		if (result.canceled || result.filePaths.length === 0) return null;
		const path = result.filePaths[0];
		if (path === undefined) return null;
		const image = await this.#requiredCore().prepareImage(this.workspaceRoot(), path);
		return this.#rememberImage(image);
	}

	async prepareImageFromBytes(bytes: Uint8Array, mediaType?: string): Promise<PreparedImage> {
		if (bytes.byteLength === 0) throw new Error("Image is empty");
		if (bytes.byteLength > MAX_IMAGE_BYTES_PER_REQUEST) {
			throw new Error(`Image is too large; the maximum is ${formatImageBytes(MAX_IMAGE_BYTES_PER_REQUEST)}`);
		}
		const buffer = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
		const image = this.#requiredCore().prepareImageBytes(buffer);
		if (mediaType !== undefined && image.mediaType !== mediaType) {
			throw new Error(`Unsupported image type: ${mediaType}`);
		}
		return this.#rememberImage(image);
	}

	/**
	 * 「上传文件」：系统对话框挑任意文件。
	 *
	 * 图片按附件预处理；其余文件只登记路径（本次运行内有效的白名单，供发送时读取内联），
	 * 由渲染层插入 @ 引用 chip。工作区外的读取权限只到「使用者亲自挑过」这一层。
	 */
	async filesPick(): Promise<PickedAttachment | null> {
		const window = this.#getWindow();
		const result = await showOpenDialog(window, {
			title: (await this.#english()) ? "Add file" : "添加文件",
			properties: ["openFile"],
		});
		if (result.canceled || result.filePaths.length === 0) return null;
		const path = result.filePaths[0];
		if (path === undefined) return null;
		if (/\.(png|jpe?g|webp|gif)$/i.test(path)) {
			// 对话框给的是绝对路径，工作区根只参与相对路径解析；新建任务页尚未绑定
			// 项目时不能让图片上传被「No project is open」挡住。
			const root = this.#current?.meta.workspaceRoot ?? this.#projectRoot ?? process.cwd();
			const image = await this.#requiredCore().prepareImage(root, path);
			return { kind: "image", image: this.#rememberImage(image) };
		}
		this.#pickedFiles.add(resolve(path));
		return { kind: "file", path, name: basename(path) };
	}

	/** 读取本次运行内挑选过的外部文件；白名单是唯一入口，重启后自然失效。 */
	async readPickedFile(path: string): Promise<ReadTextFileResult> {
		if (!this.#pickedFiles.has(resolve(path))) {
			throw new Error("File was not picked in this session; pick it again to attach it");
		}
		return readTextFileAt(path, path);
	}

	/** 工作区文件浏览器点击图片：沙箱校验后按附件预处理。 */
	async prepareWorkspaceImage(path: string): Promise<PreparedImage> {
		const roots = this.workspaceRoots();
		const absolute = await resolveSandboxPath(roots, unqualifyWorkspacePath(roots, path));
		const image = await this.#requiredCore().prepareImage(roots[0] ?? this.workspaceRoot(), absolute);
		return this.#rememberImage(image);
	}

	/** 读取历史消息中的图片附件，供对话流渲染缩略图。会话归属由 #sessionFor 校验。 */
	async readAttachment(sessionId: string, attachmentId: string): Promise<AttachmentReadResult> {
		await this.#sessionFor(sessionId);
		const result = await this.#requiredCore().readAttachment(sessionId, attachmentId);
		return {
			attachmentId: result.attachmentId,
			mediaType: result.mediaType,
			width: result.width,
			height: result.height,
			dataUrl: `data:${result.mediaType};base64,${result.data}`,
		};
	}

	/** 本机环境诊断（不启动 MCP 进程），供设置页展示。 */
	async doctor(): Promise<DiagnosticReport> {
		return this.#requiredCore().doctor(this.#requiredProject());
	}

	/** 生成会话变更报告：用本地模板总结，不发起额外的模型请求。 */
	async sessionReport(sessionId: string): Promise<{ text: string; path: string }> {
		await this.#sessionFor(sessionId);
		const english = await this.#english();
		return this.#requiredCore().generateReportResult(sessionId, async ({ messages, fileChanges, commands }) => {
			const lines: string[] = english
				? ["# Session change report", "", "## Conversation summary", ""]
				: ["# 会话变更报告", "", "## 对话摘要", ""];
			for (const message of messages.slice(-12)) {
				const text =
					typeof message.content === "string" ? message.content : english ? "[multiple parts]" : "[多段内容]";
				lines.push(`- **${message.role}**：${text.replaceAll("\n", " ").slice(0, 200)}`);
			}
			lines.push("", english ? "## File changes" : "## 文件变更", "");
			if (fileChanges.length === 0) lines.push(english ? "- None" : "- 无");
			else for (const change of fileChanges) lines.push(`- ${change.op} ${change.path}`);
			lines.push("", english ? "## Commands run" : "## 执行命令", "");
			if (commands.length === 0) lines.push(english ? "- None" : "- 无");
			else for (const command of commands) lines.push(`- \`${command.tool}\`: ${command.command.slice(0, 200)}`);
			return lines.join("\n");
		});
	}

	/** 按项目聚合审计记录；grep 为正则字符串，由 Core 负责匹配。 */
	async auditQuery(grep?: string): Promise<readonly Record<string, unknown>[]> {
		return this.#requiredCore().readAudit(this.#requiredProject(), grep === undefined ? {} : { grep });
	}

	async openExternal(url: string): Promise<void> {
		const parsed = new URL(url);
		if (parsed.protocol !== "http:" && parsed.protocol !== "https:")
			throw new Error("Only HTTP(S) links can be opened");
		await shell.openExternal(parsed.href);
	}

	async dispose(): Promise<void> {
		if (this.#disposed) return;
		this.#disposed = true;
		this.#broker.denyAll();
		for (const run of this.#runs.values()) run.controller.abort(new Error("Application is shutting down"));
		try {
			await this.#workspaceOperation;
			await this.#teardownProject();
		} finally {
			// 草稿附件跨工作区保留，但最终退出不能继续占用主进程内存。
			this.#preparedImages.clear();
		}
	}

	// 工作区切换与发送准备按顺序执行；等待的是创建/租约/信任检查，不是后台整轮任务。
	/** 该会话是否有在飞、正在启动或排队的工作。 */
	#hasPendingWork(sessionId: string): boolean {
		return (
			this.#runs.has(sessionId) ||
			this.#starting.has(sessionId) ||
			this.#mutatingSessions.has(sessionId) ||
			(this.#queues.get(sessionId)?.length ?? 0) > 0
		);
	}

	async #withSessionMutation<T>(sessionSpec: string, operation: (session: Session) => Promise<T>): Promise<T> {
		const core = this.#settingsCore();
		const sessionId = await core.resolveSessionId(sessionSpec);
		const previous = this.#sessionMutationQueues.get(sessionId) ?? Promise.resolve();
		let release!: () => void;
		const queued = new Promise<void>((resolve) => {
			release = resolve;
		});
		const tail = previous.then(() => queued);
		this.#sessionMutationQueues.set(sessionId, tail);
		await previous.catch(() => undefined);
		try {
			if (this.#hasPendingWork(sessionId)) throw new DesktopSessionBusyError();
			this.#mutatingSessions.add(sessionId);
			if (this.#runs.has(sessionId) || this.#starting.has(sessionId)) throw new DesktopSessionBusyError();

			const session = await core.openSessionForMutation(sessionId);
			const hadLease = core.hasSessionLease(sessionId);
			const leasedSession = hadLease ? core.getSessionLeaseSession(sessionId) : undefined;
			if (hadLease && leasedSession === undefined) throw new Error("Session lease is unavailable");
			if (!hadLease) await core.acquireSessionLease(session);
			try {
				if (
					this.#runs.has(sessionId) ||
					this.#starting.has(sessionId) ||
					(this.#queues.get(sessionId)?.length ?? 0) > 0
				) {
					throw new DesktopSessionBusyError();
				}
				const mutationSession = leasedSession ?? session;
				const cachedBefore = this.#sessions.get(sessionId);
				await core.refreshSessionUnderLease(mutationSession);
				if (mutationSession.meta.id !== sessionId) throw new Error("A full session ID is required");
				const result = await operation(mutationSession);
				// 操作可能替换缓存句柄（归档恢复返回新 Session）；以缓存里的最新句柄为准。
				const cachedAfter = this.#sessions.get(sessionId);
				const authoritative = cachedAfter !== cachedBefore ? (cachedAfter ?? mutationSession) : mutationSession;
				if (this.#sessions.has(sessionId) && cachedAfter === cachedBefore) {
					this.#sessions.set(sessionId, authoritative);
				}
				if (this.#current?.meta.id === sessionId) this.#current = authoritative;
				// ensureSubscribed 会识别句柄变化并重挂订阅，避免事件流换成新实例后丢事件。
				if (this.#subscriptions.has(sessionId)) this.#ensureSubscribed(authoritative);
				return result;
			} finally {
				if (!hadLease) await core.releaseSessionLease(sessionId);
			}
		} finally {
			this.#mutatingSessions.delete(sessionId);
			release();
			if (this.#sessionMutationQueues.get(sessionId) === tail) this.#sessionMutationQueues.delete(sessionId);
		}
	}

	/** 某个工作区是否有在飞、正在启动或排队的任务（按会话归属的 projectRoot 判定）。 */
	#hasWorkInRoot(root: string): boolean {
		const normalized = normalizeProjectRoot(root);
		const inRoot = (sessionId: string): boolean => {
			const session = this.#sessions.get(sessionId);
			return session !== undefined && normalizeProjectRoot(session.meta.projectRoot) === normalized;
		};
		return (
			[...this.#runs.keys()].some(inRoot) ||
			[...this.#starting].some(inRoot) ||
			[...this.#queues.entries()].some(([sessionId, entries]) => inRoot(sessionId) && entries.length > 0)
		);
	}

	#enqueueQueue(entry: QueuedEntry): void {
		const entries = this.#queues.get(entry.sessionId) ?? [];
		entries.push(entry);
		this.#queues.set(entry.sessionId, entries);
	}

	#queueSnapshot(sessionId: string): QueuedMessage[] {
		return (this.#queues.get(sessionId) ?? []).map((entry) => toQueuedMessage(entry, entry.state));
	}

	#requireQueueSession(sessionId: string): Session {
		const session = this.#requireCurrent();
		if (session.meta.id !== sessionId) throw new Error("The active session changed; try again");
		if (this.#readOnlyIds.has(sessionId)) throw new Error("Session is read-only: it is open in another window");
		return session;
	}

	#findQueuedEntry(sessionId: string, id: string): QueuedEntry {
		const entry = this.#queues.get(sessionId)?.find((candidate) => candidate.id === id && candidate.state === "queued");
		if (entry === undefined) throw new Error("Queued message is no longer available");
		return entry;
	}

	#consumeInjectedInput(sessionId: string, id: string): void {
		const entries = this.#queues.get(sessionId);
		if (entries === undefined) return;
		const remaining = entries.filter((entry) => entry.id !== id || entry.state !== "sending");
		if (remaining.length === 0) this.#queues.delete(sessionId);
		else this.#queues.set(sessionId, remaining);
		this.#pushQueue(sessionId);
	}

	#restoreInjectedInputs(sessionId: string): void {
		const entries = this.#queues.get(sessionId);
		if (entries === undefined || !entries.some((entry) => entry.state === "sending")) return;
		this.#queues.set(
			sessionId,
			entries.map((entry) => (entry.state === "sending" ? { ...entry, state: "queued" } : entry)),
		);
		this.#pushQueue(sessionId);
	}

	#takeQueue(sessionId: string): QueuedEntry | undefined {
		const entries = this.#queues.get(sessionId);
		if (entries === undefined) return undefined;
		const index = entries.findIndex((entry) => entry.state === "queued");
		if (index < 0) return undefined;
		const next = entries.splice(index, 1)[0];
		if (entries.length === 0) this.#queues.delete(sessionId);
		return next;
	}

	#withWorkspace<T>(operation: () => Promise<T>): Promise<T> {
		const result = this.#workspaceOperation.then(() => {
			if (this.#disposed) throw new Error("Application is shutting down");
			return operation();
		});
		// 失败仍由 result 返回给调用方；队尾恢复可用，后续请求才能重试。
		this.#workspaceOperation = result.then(
			() => undefined,
			() => undefined,
		);
		return result;
	}

	#recentProjects(): readonly RecentProject[] {
		return this.#store
			.recentProjects()
			.filter((project) => normalizeProjectRoot(project.root) !== normalizeProjectRoot(this.#taskRoot));
	}

	async #rememberProject(root: string, roots?: readonly string[]): Promise<void> {
		if (normalizeProjectRoot(root) === normalizeProjectRoot(this.#taskRoot)) return;
		await this.#store.rememberProject(root, basename(root), roots).catch((error: unknown) => {
			console.warn(`[moros] Could not save the recent project list: ${messageOf(error)}`);
		});
	}

	async #resolveTarget(target: WorkspaceTarget): Promise<string> {
		if (target.kind === "project") return assertProjectDirectory(target.root, this.#taskRoot);
		try {
			const root = await assertWorkspaceRoot(this.#taskRoot);
			if (normalizeProjectRoot(root) !== normalizeProjectRoot(this.#taskRoot)) {
				throw new Error("The tasks workspace directory changed");
			}
			return root;
		} catch (error) {
			throw new DesktopWorkspaceError("task-workspace-error", "The default tasks workspace is not accessible", {
				cause: error,
			});
		}
	}

	/** 解析明确目标的主根与全部可读写根；任务目标只有内部任务根。 */
	async #resolveWorkspace(target: WorkspaceTarget): Promise<{ root: string; roots: readonly string[] }> {
		const root = await this.#resolveTarget(target);
		if (target.kind === "tasks") return { root, roots: [root] };
		const roots = await assertWorkspaceRoots(target.roots ?? [target.root], this.#taskRoot, root);
		return { root, roots };
	}

	async #openProject(input: string, roots?: readonly string[]): Promise<ProjectSnapshot> {
		const primary = await assertProjectDirectory(input, this.#taskRoot);
		const resolvedRoots = roots === undefined ? [primary] : await assertWorkspaceRoots(roots, this.#taskRoot, primary);
		const root = primary;
		const previousRoot = this.#projectRoot;
		const previousRoots = this.#roots;
		const previousSessionId = this.#current?.meta.id;
		if (!(await this.#switchWorkspace(root, resolvedRoots))) return this.projectSnapshot();
		try {
			await this.#rememberProject(root, resolvedRoots);
			const page = await this.#requiredCore().listSessionsPage(root, { limit: 1, includeArchived: false });
			const latest = page.items[0];
			if (latest !== undefined) return (await this.#activateSession(latest.id)).project;
			return await this.projectSnapshot();
		} catch (error) {
			// 打开失败把视图退回原工作区与原会话；Core 与后台任务不动（不回滚也不销毁）。
			await this.#restoreWorkspaceState(previousRoot, previousRoots, previousSessionId);
			throw error;
		}
	}

	async #prepareWorkspace(target: WorkspaceTarget): Promise<ProjectSnapshot> {
		const { root, roots } = await this.#resolveWorkspace(target);
		await this.#switchWorkspace(root, roots);
		await this.#rememberProject(root, roots);
		return this.projectSnapshot();
	}

	/**
	 * 切换「正在查看的工作区」。Core 全程复用：会话自带 projectRoot，租约、沙箱与 MCP
	 * 都按会话走，运行中的任务在后台继续并行——切换只影响视图、watcher 与列表过滤，
	 * 不再销毁运行时（对齐 DSH per-session cwd / ZCode 多 app-server 的隔离模型）。
	 * @returns 是否发生了切换（同根幂等返回 false）。
	 */
	async #switchWorkspace(root: string, roots?: readonly string[]): Promise<boolean> {
		const nextRoots = roots ?? [root];
		const same = (left: readonly string[], right: readonly string[]): boolean =>
			left.length === right.length &&
			left.every((item, index) => normalizeProjectRoot(item) === normalizeProjectRoot(right[index] ?? ""));
		if (
			this.#core !== undefined &&
			this.#projectRoot !== undefined &&
			normalizeProjectRoot(this.#projectRoot) === normalizeProjectRoot(root) &&
			same(this.#roots, nextRoots)
		) {
			return false;
		}
		this.#watcher?.close();
		this.#watcher = undefined;
		const previousRoot = this.#projectRoot;
		this.#projectRoot = root;
		this.#roots = nextRoots;
		this.#warnings = [];
		// 跨工作区切换时清掉属于旧集合的当前会话；后台运行不受影响
		if (
			this.#current !== undefined &&
			!same(this.#current.meta.roots ?? [this.#current.meta.workspaceRoot ?? this.#current.meta.projectRoot], nextRoots)
		) {
			this.#current = undefined;
		}
		// 旧根里空闲会话的租约随视图切换释放；运行中/排队的保留（任务在后台继续）
		if (previousRoot !== undefined) {
			const normalizedPrevious = normalizeProjectRoot(previousRoot);
			for (const [id, session] of this.#sessions) {
				if (normalizeProjectRoot(session.meta.projectRoot) !== normalizedPrevious) continue;
				if (this.#hasPendingWork(id)) continue;
				if (this.#core?.hasSessionLease(id) === true) await this.#core.releaseSessionLease(id);
			}
		}
		if (this.#core === undefined) this.#settingsCore();
		this.#startWatcher(nextRoots);
		try {
			await this.#requiredCore().prepareMcp(root, nextRoots);
		} catch (error) {
			console.warn(`[moros] Could not start MCP servers: ${messageOf(error)}`);
		}
		await this.#refreshMetas();
		await this.#refreshCatalog();
		return true;
	}

	async #projectSnapshot(current: Session | undefined): Promise<ProjectSnapshot> {
		const core = this.#requiredCore();
		const root = this.#requiredProject();
		const trust = await this.#readTrust();
		const models = await core.listModels(root).catch(() => this.#catalog);
		this.#catalog = models;
		const skills = await core.listSkills(root, this.#roots).catch(() => []);
		const mcp = core.mcpStatus(root, this.#roots);
		const summary = await core.getConfigSummary(root).catch(() => undefined);
		const config = toProjectConfigView(summary);
		const session = current === undefined ? undefined : await this.#buildView(current);
		const target: WorkspaceTarget =
			normalizeProjectRoot(root) === normalizeProjectRoot(this.#taskRoot)
				? { kind: "tasks" }
				: { kind: "project", root, ...(this.#roots.length > 1 ? { roots: this.#roots } : {}) };
		return {
			root,
			roots: this.#roots,
			name: basename(root),
			target,
			recentProjects: this.#recentProjects(),
			trust,
			config,
			models,
			skills,
			mcp,
			warnings: [...this.#warnings],
			...(session === undefined ? {} : { session }),
		};
	}

	async #sessionContext(session: Session): Promise<SessionContext> {
		const project = await this.#projectSnapshot(undefined);
		const view = await this.#buildView(session);
		return { project: { ...project, session: view }, session: view };
	}

	async #createSession(input: SessionCreateInput): Promise<SessionContext> {
		const { root, roots } = await this.#resolveWorkspace(input.target);
		// 任务组：每个任务分配独立文件目录；projectRoot 仍是任务组容器（配置/分组/信任边界）。
		const workspaceRoot = input.target.kind === "tasks" ? await this.#allocateTaskWorkspace() : undefined;
		await this.#switchWorkspace(root, roots);
		await this.#rememberProject(root, roots);
		const core = this.#requiredCore();
		const previous = this.#current;
		let session: Session;
		try {
			session = await core.createSession(root, workspaceRoot === undefined ? { roots } : { workspaceRoot });
		} catch (error) {
			// 会话没建出来时任务目录里不会有文件，直接回收空目录。
			await this.#removeEmptyTaskWorkspace(workspaceRoot);
			throw error;
		}
		const id = session.meta.id;
		this.#createdSessionIds.add(id);
		try {
			await core.acquireSessionLease(session);
			if (input.model !== undefined) await core.selectModel(session, input.model.provider, input.model.model);
			if (input.effort !== undefined) core.selectEffort(session, input.effort);
			if (input.approval !== undefined) core.setSessionApproval(session, input.approval);
			if (input.plan !== undefined) core.setSessionPlan(session, input.plan);
			await this.#refreshMetas();
			// 选项及快照均成功后才提交当前会话，避免失败草稿顶掉原来会话。
			const context = await this.#sessionContext(session);
			if (previous !== undefined) {
				await this.#discardIfEmpty(previous.meta.id);
				await this.#releaseIfIdle(previous.meta.id);
				this.#dropSubscriptionIfIdle(previous.meta.id);
			}
			await this.#refreshMetas();
			this.#sessions.set(id, session);
			this.#current = session;
			this.#readOnlyIds.delete(id);
			this.#ensureSubscribed(session);
			this.#push({ type: "sessions-changed" });
			this.#push({ type: "project", project: context.project });
			this.#push({ type: "session-view", view: context.session });
			return context;
		} catch (error) {
			if (this.#current?.meta.id === id) {
				this.#current = previous !== undefined && this.#sessions.has(previous.meta.id) ? previous : undefined;
			}
			this.#sessions.delete(id);
			this.#readOnlyIds.delete(id);
			this.#dropSubscription(id);
			try {
				await core.deleteSession(id);
				this.#createdSessionIds.delete(id);
			} catch (cleanupError) {
				throw new AggregateError([error, cleanupError], "Could not clean up the failed new session");
			} finally {
				await core.releaseSessionLease(id);
			}
			await this.#removeEmptyTaskWorkspace(workspaceRoot);
			await this.#refreshMetas().catch((refreshError: unknown) =>
				console.warn(`[moros] Could not refresh sessions: ${messageOf(refreshError)}`),
			);
			throw error;
		}
	}

	/** 分配一个任务文件目录：任务根下的 `<yyyymmdd-HHmmss>-<rand4>`，与会话记录一一对应。 */
	async #allocateTaskWorkspace(): Promise<string> {
		const now = new Date();
		const pad = (value: number): string => String(value).padStart(2, "0");
		const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
		const directory = join(this.#taskRoot, `${stamp}-${randomUUID().slice(0, 4)}`);
		await mkdir(directory, { recursive: true });
		return directory;
	}

	/**
	 * 清理失败/空草稿任务的文件目录：只删任务根下的空目录，
	 * 有文件时保留（用户数据不自动删除）。
	 */
	async #removeEmptyTaskWorkspace(directory: string | undefined): Promise<void> {
		if (directory === undefined) return;
		if (normalizeProjectRoot(dirname(directory)) !== normalizeProjectRoot(this.#taskRoot)) return;
		await rmdir(directory).catch(() => undefined);
	}

	async #activateSession(id: string): Promise<SessionContext> {
		if (this.#current?.meta.id === id) {
			this.#assertSessionInProject(this.#current);
			return this.#sessionContext(this.#current);
		}
		// 只有显式激活可先读取持久化归属；切根后仍经 #sessionFor 做边界验证。
		const candidate = await this.#requiredCore().openSession(id);
		const root = await assertWorkspaceRoot(candidate.meta.projectRoot);
		if (normalizeProjectRoot(candidate.meta.projectRoot) !== normalizeProjectRoot(root)) {
			throw new DesktopWorkspaceError("invalid-project", "The session workspace directory changed");
		}
		const previousRoot = this.#projectRoot;
		const previousRoots = this.#roots;
		const previousSessionId = this.#current?.meta.id;
		const sessionRoots =
			candidate.meta.roots ?? (candidate.meta.workspaceRoot === undefined ? [root] : [candidate.meta.workspaceRoot]);
		let session: Session | undefined;
		try {
			await this.#switchWorkspace(root, sessionRoots);
			await this.#rememberProject(root, sessionRoots);
			const previous = this.#current;
			session = await this.#sessionFor(candidate.meta.id);
			await this.#acquireLease(session);
			const context = await this.#sessionContext(session);
			if (previous !== undefined) {
				await this.#discardIfEmpty(previous.meta.id);
				await this.#releaseIfIdle(previous.meta.id);
				this.#dropSubscriptionIfIdle(previous.meta.id);
			}
			this.#current = session;
			this.#ensureSubscribed(session);
			this.#push({ type: "project", project: context.project });
			this.#push({ type: "session-view", view: context.session });
			return context;
		} catch (error) {
			if (session !== undefined) await this.#releaseIfIdle(session.meta.id);
			// 切根或校验失败时回到原工作区与原会话，避免主进程与渲染层状态分叉。
			await this.#restoreWorkspaceState(previousRoot, previousRoots, previousSessionId);
			throw error;
		}
	}

	/** 切换失败时把视图退回原工作区与原会话；二次失败只记日志，不覆盖原始错误。 */
	async #restoreWorkspaceState(
		previousRoot: string | undefined,
		previousRoots: readonly string[],
		previousSessionId: string | undefined,
	): Promise<void> {
		if (
			previousRoot !== undefined &&
			(this.#projectRoot === undefined ||
				normalizeProjectRoot(this.#projectRoot) !== normalizeProjectRoot(previousRoot) ||
				!this.#roots.every(
					(root, index) => normalizeProjectRoot(root) === normalizeProjectRoot(previousRoots[index] ?? ""),
				))
		) {
			await this.#switchWorkspace(previousRoot, previousRoots).catch(() => undefined);
		}
		const previous = previousSessionId === undefined ? undefined : this.#sessions.get(previousSessionId);
		this.#current = previous;
		if (previous === undefined) return;
		try {
			this.#push({ type: "session-view", view: await this.#buildView(previous) });
		} catch (error) {
			console.warn(`[moros] Could not restore the previous session view: ${messageOf(error)}`);
		}
	}

	async #teardownProject(): Promise<void> {
		this.#broker.denyAll();
		for (const run of this.#runs.values()) run.controller.abort(new Error("Project is closing"));
		const pendingRuns = [...this.#runPromises.values()];
		if (pendingRuns.length > 0) {
			await Promise.race([Promise.allSettled(pendingRuns), delay(3_000)]);
		}
		this.#watcher?.close();
		this.#watcher = undefined;
		for (const entry of this.#subscriptions.values()) entry.unsubscribe();
		this.#subscriptions.clear();
		for (const timer of this.#streams.values()) {
			if (timer.timer !== undefined) clearTimeout(timer.timer);
		}
		this.#streams.clear();
		this.#live.clear();
		this.#queues.clear();
		this.#runs.clear();
		this.#runPromises.clear();
		this.#starting.clear();
		this.#reviewing = false;
		this.#prunePreparedImages();
		this.#readOnlyIds.clear();
		try {
			if (this.#core !== undefined) {
				const core = this.#core;
				for (const id of [...this.#createdSessionIds]) {
					await core.discardEmptySession(id).catch((error: unknown) => {
						console.warn(`[moros] Could not clean up an empty session: ${messageOf(error)}`);
					});
				}
				await core.dispose();
			}
		} finally {
			this.#core = undefined;
			this.#projectRoot = undefined;
			this.#roots = [];
			this.#current = undefined;
			this.#sessions.clear();
			this.#createdSessionIds.clear();
			this.#metas = [];
			this.#catalog = { providers: [] };
			this.#viewVersion++;
		}
	}

	#startWatcher(roots: readonly string[]): void {
		this.#watcher?.close();
		this.#watcher = watchWorkspace(roots, (paths) => this.#push({ type: "workspace", paths }), {
			onError: (error) => console.warn(`[moros] Workspace watcher failed: ${messageOf(error)}`),
		});
	}

	async #startRun(entry: QueuedEntry, replacement?: ReplacementCommit): Promise<void> {
		if (this.#disposed) {
			if (replacement !== undefined) throw new Error("Desktop host is closed");
			return;
		}
		const sessionId = entry.sessionId;
		this.#starting.add(sessionId);
		try {
			const core = this.#requiredCore();
			const session = await this.#sessionFor(entry.sessionId);
			if (!core.hasSessionLease(session.meta.id)) {
				try {
					await core.acquireSessionLease(session);
					this.#readOnlyIds.delete(session.meta.id);
				} catch (error) {
					if (error instanceof SessionBusyError) {
						this.#readOnlyIds.add(session.meta.id);
						throw error;
					}
					throw error;
				}
			}
			if (this.#readOnlyIds.has(session.meta.id)) throw new Error("Session is read-only: it is open in another window");
			this.#ensureSubscribed(session);

			const runId = randomUUID();
			const controller = new AbortController();
			const live = this.#liveFor(session.meta.id);
			live.running = true;
			live.paused = false;
			live.runId = runId;
			live.text = "";
			live.reasoning = "";
			live.toolOutputs.clear();
			live.startedAt = Date.now();
			this.#runs.set(session.meta.id, {
				runId,
				sessionId: session.meta.id,
				controller,
				startedAt: live.startedAt,
				paused: false,
			});
			this.#push({ type: "run", sessionId: session.meta.id, runId, state: "running" });
			this.#pushQueue(session.meta.id);
			this.#runPromises.set(session.meta.id, this.#run(entry, session, runId, controller, replacement));
		} finally {
			this.#starting.delete(sessionId);
		}
	}

	async #run(
		entry: QueuedEntry,
		session: Session,
		runId: string,
		controller: AbortController,
		replacement?: ReplacementCommit,
	): Promise<void> {
		const core = this.#requiredCore();
		const sessionId = session.meta.id;
		const live = this.#liveFor(sessionId);
		// 内部任务工作区的会话不向模型披露路径；项目会话照常注入 ## Workspace
		const isTaskSession = normalizeProjectRoot(session.meta.projectRoot) === normalizeProjectRoot(this.#taskRoot);
		let outcome: "ok" | "aborted" | "error" | "rejected" = "ok";
		let committed = false;
		try {
			const result = await core.runSession(session, entry.text, {
				signal: controller.signal,
				...(isTaskSession ? { internalWorkspace: true } : {}),
				...(entry.images.length > 0 ? { images: entry.images.map(({ image }) => image) } : {}),
				...(replacement === undefined
					? {}
					: {
							replacesInputSeq: replacement.inputSeq,
							onInputCommitted: () => {
								committed = true;
								replacement.onCommit();
							},
						}),
				onInputConsumed: (inputId) => this.#consumeInjectedInput(sessionId, inputId),
				onText: (delta) => {
					live.text += delta;
					this.#enqueueStream({
						sessionId,
						runId,
						kind: "text",
						text: delta,
					});
				},
				onReasoning: (delta) => {
					live.reasoning += delta;
					this.#enqueueStream({
						sessionId,
						runId,
						kind: "reasoning",
						text: delta,
					});
				},
				onRetry: () => {
					live.text = "";
					live.reasoning = "";
					this.#dropStreams(runId);
					this.#push({ type: "retry", sessionId, runId });
				},
				onWarning: (message) => this.#inlineNotice(sessionId, "warn", message),
				onToolOutput: (toolCallId, chunk) => {
					live.toolOutputs.set(toolCallId, (live.toolOutputs.get(toolCallId) ?? "") + chunk);
					this.#enqueueStream({
						sessionId,
						runId,
						kind: "tool",
						toolCallId,
						text: chunk,
					});
				},
				onSubagent: (progress) => {
					this.#push({
						type: "subagent",
						sessionId,
						runId,
						progress: {
							toolCallId: progress.toolCallId,
							steps: progress.steps,
							totalTokens: progress.totalTokens,
							elapsedMs: progress.elapsedMs,
						},
					});
				},
			});
			if (replacement !== undefined && !committed) throw new Error("The edited message was not saved");
			// LLM 请求失败由 AgentLoop 写入 error 事件并随 LoopResult 返回，不抛异常：
			// 这里补齐运行状态与错误条，前端才能显示重试/切换模型入口。
			if (result.error !== undefined) {
				outcome = "error";
				const info = result.errorInfo;
				this.#pushRunError(
					sessionId,
					runId,
					{
						error: result.error,
						...(info?.status === undefined ? {} : { status: info.status }),
						...(info?.errorType === undefined ? {} : { errorType: info.errorType }),
					},
					classifyRunError({
						message: result.error,
						...(info?.status === undefined ? {} : { status: info.status }),
						...(info?.errorType === undefined ? {} : { errorType: info.errorType }),
					}),
					"llm",
				);
			}
		} catch (error) {
			const aborted = controller.signal.aborted || isAbortError(error);
			if (replacement !== undefined && !committed) {
				// 还没替换历史，只向输入框报错，保留编辑草稿和待发送图片。
				replacement.onReject(error);
				outcome = "rejected";
			} else if (aborted) {
				outcome = "aborted";
			} else {
				outcome = "error";
				// 抛出的错误多发生在 user.input 落盘前（配置/模型/租约），重试无法补回
				// 原消息，只保留关闭入口；重试条目或已替换落盘的运行上下文都在事件流里，可以重试。
				const status = error instanceof ProviderError ? error.status : undefined;
				const errorType = error instanceof ProviderError ? error.errorType : undefined;
				this.#pushRunError(
					sessionId,
					runId,
					{
						error,
						...(status === undefined ? {} : { status }),
						...(errorType === undefined ? {} : { errorType }),
					},
					{
						retry: entry.retry === true || committed,
						switchModel: false,
					},
					"run",
				);
			}
		} finally {
			this.#flushSessionStreams(sessionId);
			this.#restoreInjectedInputs(sessionId);
			if (this.#runs.get(sessionId)?.runId === runId) this.#runs.delete(sessionId);
			this.#runPromises.delete(sessionId);
			live.running = false;
			live.paused = false;
			live.text = "";
			live.reasoning = "";
			live.toolOutputs.clear();
			live.runId = undefined;
			live.startedAt = undefined;
			await this.#refreshMetas().catch((error: unknown) =>
				console.warn(`[moros] Could not refresh sessions: ${messageOf(error)}`),
			);
			this.#pushMeta(sessionId);
			await this.#pushViewIfCurrent(sessionId).catch(() => undefined);
			this.#pushQueue(sessionId);
			if (outcome !== "error") {
				this.#push({ type: "run", sessionId, runId, state: "idle" });
			}
			if (outcome !== "rejected") await this.#notifyRunFinished(sessionId, outcome === "error");
			void this.#drainQueue(sessionId);
		}
	}

	/** 只排空指定会话的队列：并行模型下每个会话独立续跑自己的排队消息。 */
	#drainQueue(sessionId: string): void {
		if (this.#disposed) return;
		const next = this.#takeQueue(sessionId);
		if (next === undefined) return;
		this.#pushQueue(sessionId);
		void this.#startRun(next).catch((error: unknown) => {
			this.#inlineNotice(sessionId, "error", messageOf(error));
			this.#pushQueue(sessionId);
			void this.#drainQueue(sessionId);
		});
	}

	async #sessionFor(id: string): Promise<Session> {
		const core = this.#settingsCore();
		const sessionId = await core.resolveSessionId(id);
		const leased = core.getSessionLeaseSession(sessionId);
		const existing = leased ?? this.#sessions.get(sessionId);
		if (existing !== undefined) {
			this.#assertSessionInProject(existing);
			return existing;
		}
		const session = await core.openSession(sessionId);
		this.#assertSessionInProject(session);
		this.#sessions.set(sessionId, session);
		return session;
	}

	/** 除显式激活先切工作区外，事件、导出与删除都不得跨出当前根边界。 */
	#assertSessionInProject(session: Session): void {
		const project = this.#requiredProject();
		if (normalizeProjectRoot(session.meta.projectRoot) !== normalizeProjectRoot(project)) {
			throw new Error(`Session ${session.meta.id} belongs to another project`);
		}
	}

	async #acquireLease(session: Session): Promise<void> {
		const core = this.#requiredCore();
		try {
			await core.acquireSessionLease(session);
			this.#readOnlyIds.delete(session.meta.id);
		} catch (error) {
			if (error instanceof SessionBusyError) {
				this.#readOnlyIds.add(session.meta.id);
				console.warn(`[moros] Session ${session.meta.id} is open in another window; this window is read-only.`);
				return;
			}
			throw error;
		}
	}

	async #releaseIfIdle(id: string): Promise<void> {
		if (this.#hasPendingWork(id)) return;
		const core = this.#core;
		if (core === undefined) return;
		if (core.hasSessionLease(id)) await core.releaseSessionLease(id);
	}

	async #discardIfEmpty(id: string): Promise<void> {
		if (!this.#createdSessionIds.has(id)) return;
		if (this.#hasPendingWork(id)) return;
		const core = this.#core;
		if (core === undefined) return;
		try {
			const workspaceRoot = this.#sessions.get(id)?.meta.workspaceRoot;
			const removed = await core.discardEmptySession(id);
			if (!removed) return;
			this.#createdSessionIds.delete(id);
			this.#sessions.delete(id);
			this.#readOnlyIds.delete(id);
			this.#dropSubscription(id);
			await this.#removeEmptyTaskWorkspace(workspaceRoot);
		} catch (error) {
			console.warn(`[moros] Could not clean up an empty session: ${messageOf(error)}`);
		}
	}

	#ensureSubscribed(session: Session): void {
		const id = session.meta.id;
		const existing = this.#subscriptions.get(id);
		if (existing?.session === session) return;
		// 同一会话可能换了事件流句柄（归档恢复、刷新后替换）；旧订阅收不到新句柄的事件。
		if (existing !== undefined) {
			existing.unsubscribe();
			this.#subscriptions.delete(id);
		}
		const unsubscribe = this.#requiredCore().subscribeEvents(session, (event) => {
			this.#flushSessionStreams(id);
			this.#push({ type: "event", sessionId: id, event });
			this.#observeEvent(id, event);
		});
		this.#subscriptions.set(id, { session, unsubscribe });
	}

	#dropSubscriptionIfIdle(id: string): void {
		if (this.#hasPendingWork(id)) return;
		this.#dropSubscription(id);
	}

	#dropSubscription(id: string): void {
		const entry = this.#subscriptions.get(id);
		if (entry === undefined) return;
		entry.unsubscribe();
		this.#subscriptions.delete(id);
	}

	#observeEvent(sessionId: string, event: EventRecord): void {
		const live = this.#live.get(sessionId);
		if (live !== undefined) {
			if (event.type === "llm.request" || event.type === "llm.response") {
				live.text = "";
				live.reasoning = "";
			}
			if (event.type === "tool.result") {
				live.toolOutputs.delete(event.payload.toolCallId);
			}
		}
		if (event.type === "session.renamed" || event.type === "session.archived") {
			void this.#refreshMetas()
				.then(() => {
					this.#pushMeta(sessionId);
					this.#push({ type: "sessions-changed" });
				})
				.catch(() => undefined);
		}
	}

	#requestApproval(request: ApprovalRequest, sessionId: string, signal?: AbortSignal): Promise<ApprovalDecision> {
		const card = toApprovalCard(request, sessionId);
		this.#push({ type: "approval", card });
		return this.#broker.request(request, signal, sessionId).finally(() => {
			this.#push({ type: "approval-cleared", id: request.id });
		});
	}

	#requestUserInput(request: QuestionRequest, sessionId: string, signal?: AbortSignal): Promise<QuestionResult> {
		this.#push({
			type: "question",
			card: {
				id: request.id,
				sessionId,
				questions: request.questions,
				requestedAt: new Date().toISOString(),
			},
		});
		return this.#questionBroker.request(request, signal, sessionId).finally(() => {
			this.#push({ type: "question-cleared", id: request.id });
		});
	}

	async #readTrust(): Promise<WorkspaceTrustView> {
		const core = this.#requiredCore();
		const root = this.#requiredProject();
		try {
			return await core.getWorkspaceTrust(root, this.#roots);
		} catch (error) {
			console.warn(`[moros] Could not read workspace trust: ${messageOf(error)}`);
			// 读不到结论时按「需要确认」处理，宁可挡住发送也不默认信任。
			return { required: true, decision: null, files: [], skillDirectories: [] };
		}
	}

	async #refreshMetas(): Promise<void> {
		const core = this.#core;
		if (core === undefined || this.#projectRoot === undefined) return;
		this.#metas = await core.listSessions(this.#projectRoot);
	}

	async #refreshCatalog(): Promise<void> {
		const core = this.#core;
		if (core === undefined || this.#projectRoot === undefined) return;
		this.#catalog = await core.listModels(this.#projectRoot);
	}

	#metaFor(session: Session): SessionMeta {
		return this.#metas.find((meta) => meta.id === session.meta.id) ?? session.meta;
	}

	#pushMeta(id: string): void {
		const meta = this.#metas.find((entry) => entry.id === id);
		if (meta !== undefined) this.#push({ type: "session-updated", meta });
	}

	async #buildView(session: Session): Promise<SessionView> {
		const core = this.#requiredCore();
		// 用 getConfigSummary 而不是 loadConfig：前者走工作区信任门控，未信任时 project.toml
		// 不参与合并，视图展示的模型/档位/审批与实际运行口径一致。
		const summary = await core.getConfigSummary(this.#requiredProject());
		const [selected, metrics] = await Promise.all([core.getSelectedModel(session), core.getSessionMetrics(session)]);
		const fallback = this.#catalog.selected;
		const configuredProvider = typeof summary.provider === "string" ? summary.provider : undefined;
		const configuredModel = typeof summary.model === "string" ? summary.model : undefined;
		const configuredEffort =
			typeof summary.reasoningEffort === "string" ? (summary.reasoningEffort as ReasoningEffort) : "off";
		const configuredApproval = typeof summary.approval === "string" ? (summary.approval as ApprovalMode) : "ask";
		const model =
			selected ??
			fallback ??
			(configuredProvider !== undefined &&
			configuredModel !== undefined &&
			configuredProvider.length > 0 &&
			configuredModel.length > 0
				? { provider: configuredProvider, model: configuredModel }
				: undefined);
		const planSinceSeq = core.planSinceSeq(session);
		return {
			meta: this.#metaFor(session),
			readOnly: this.#readOnlyIds.has(session.meta.id),
			running: this.#runs.has(session.meta.id),
			...(model === undefined ? {} : { model }),
			effort: core.getSelectedEffort(session) ?? configuredEffort,
			approval: core.getSelectedApproval(session) ?? configuredApproval,
			plan: core.isSessionPlan(session),
			...(planSinceSeq === undefined ? {} : { planSinceSeq }),
			spec: core.getActiveSpec(session) ?? null,
			metrics,
			live: this.#liveState(session.meta.id),
			queued: this.#queueSnapshot(session.meta.id).length,
		};
	}

	async #pushView(session: Session): Promise<void> {
		const version = ++this.#viewVersion;
		try {
			const view = await this.#buildView(session);
			if (version !== this.#viewVersion) return;
			if (this.#current?.meta.id !== session.meta.id) return;
			this.#push({ type: "session-view", view });
		} catch (error) {
			console.warn(`[moros] Could not refresh session state: ${messageOf(error)}`);
		}
	}

	async #pushViewIfCurrent(id: string | undefined): Promise<void> {
		if (id === undefined) return;
		if (this.#current?.meta.id !== id) return;
		await this.#pushView(this.#requireCurrent());
	}

	#liveState(sessionId: string): LiveState {
		const live = this.#live.get(sessionId);
		if (live === undefined) {
			return { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} };
		}
		return {
			running: live.running,
			paused: live.paused,
			...(live.runId === undefined ? {} : { runId: live.runId }),
			text: live.text,
			reasoning: live.reasoning,
			toolOutputs: Object.fromEntries(live.toolOutputs),
			...(live.startedAt === undefined ? {} : { startedAt: live.startedAt }),
		};
	}

	#liveFor(sessionId: string): MutableLive {
		const existing = this.#live.get(sessionId);
		if (existing !== undefined) return existing;
		const live: MutableLive = {
			running: false,
			paused: false,
			runId: undefined,
			text: "",
			reasoning: "",
			toolOutputs: new Map(),
			startedAt: undefined,
		};
		this.#live.set(sessionId, live);
		return live;
	}

	#enqueueStream(input: {
		sessionId: string;
		runId: string;
		kind: "text" | "reasoning" | "tool";
		toolCallId?: string;
		text: string;
	}): void {
		const key = `${input.sessionId}:${input.runId}:${input.kind}:${input.toolCallId ?? ""}`;
		const existing = this.#streams.get(key);
		if (existing !== undefined) {
			existing.text += input.text;
			return;
		}
		const pending: PendingStream = { ...input };
		pending.timer = setTimeout(() => this.#flushStream(key), STREAM_FLUSH_MS);
		this.#streams.set(key, pending);
	}

	#flushStream(key: string): void {
		const pending = this.#streams.get(key);
		if (pending === undefined) return;
		this.#streams.delete(key);
		if (pending.timer !== undefined) clearTimeout(pending.timer);
		if (pending.text.length === 0) return;
		if (pending.kind === "tool") {
			if (pending.toolCallId === undefined) return;
			this.#push({
				type: "tool-output",
				sessionId: pending.sessionId,
				runId: pending.runId,
				toolCallId: pending.toolCallId,
				delta: pending.text,
			});
			return;
		}
		this.#push({
			type: "stream",
			sessionId: pending.sessionId,
			runId: pending.runId,
			kind: pending.kind,
			delta: pending.text,
		});
	}

	#flushSessionStreams(sessionId: string): void {
		for (const [key, pending] of [...this.#streams]) {
			if (pending.sessionId === sessionId) this.#flushStream(key);
		}
	}

	#dropStreams(runId: string): void {
		for (const [key, pending] of [...this.#streams]) {
			if (pending.runId !== runId) continue;
			if (pending.timer !== undefined) clearTimeout(pending.timer);
			this.#streams.delete(key);
		}
	}

	#pushQueue(sessionId: string): void {
		this.#push({ type: "queue", sessionId, items: this.#queueSnapshot(sessionId) });
	}

	#rememberImage(image: SessionImageInput): PreparedImage {
		// 异步 URL/文件选择可能在 dispose 后才完成，不能重新填充已释放的池。
		if (this.#disposed) throw new Error("Application is shutting down");
		this.#prunePreparedImages();
		if (this.#preparedImages.size >= MAX_PREPARED_IMAGES) {
			const oldest = [...this.#preparedImages.entries()].sort(
				(left, right) => left[1].createdAt - right[1].createdAt,
			)[0];
			if (oldest !== undefined) this.#preparedImages.delete(oldest[0]);
		}
		const id = randomUUID();
		const preview: PreparedImage = {
			id,
			mediaType: image.mediaType,
			width: image.width,
			height: image.height,
			bytes: Buffer.byteLength(image.data, "base64"),
			dataUrl: `data:${image.mediaType};base64,${image.data}`,
		};
		this.#preparedImages.set(id, { image, preview, createdAt: Date.now() });
		return preview;
	}

	#prunePreparedImages(): void {
		const cutoff = Date.now() - PREPARED_IMAGE_TTL_MS;
		for (const [id, entry] of this.#preparedImages) {
			if (entry.createdAt < cutoff) this.#preparedImages.delete(id);
		}
	}

	async #notifyRunFinished(sessionId: string, failed: boolean): Promise<void> {
		const core = this.#core;
		if (core === undefined) return;
		let mode: "auto" | "bell" | "desktop" | "off" = "auto";
		let english = false;
		try {
			const settings = await core.getSettings();
			mode = settings.config.ui.notify;
			english =
				settings.config.ui.language === "en" || (settings.config.ui.language === "auto" && !systemPrefersChinese());
		} catch {
			return;
		}
		if (mode === "off") return;
		const window = this.#getWindow();
		const focused = window?.isFocused() ?? false;
		if (mode === "auto" && focused) return;
		if (mode === "bell") {
			shell.beep();
			return;
		}
		if (!Notification.isSupported()) return;
		const meta = this.#metas.find((entry) => entry.id === sessionId);
		const title = meta?.title ?? sessionId;
		const notification = new Notification({
			title: "Moros Harness",
			body: english
				? failed
					? `Session "${title}" failed`
					: `Session "${title}" finished`
				: failed
					? `会话 ${title} 执行失败`
					: `会话 ${title} 已完成`,
		});
		notification.on("click", () => {
			const target = this.#getWindow();
			if (target !== undefined) {
				if (target.isMinimized()) target.restore();
				target.show();
				target.focus();
			}
		});
		notification.show();
	}

	#push(message: PushMessage): void {
		if (this.#disposed) return;
		try {
			this.#pushMessage(message);
		} catch {
			// 窗口已销毁时推送失败不影响主进程状态；下一次打开会重新拉取快照。
		}
	}

	/** 会话级警告/错误写入对话流内联提示，不再弹浮动消息。 */
	#inlineNotice(sessionId: string, tone: "warn" | "error", text: string): void {
		this.#push({ type: "inline-notice", sessionId, tone, text });
	}

	#requiredCore(): Core {
		if (this.#core === undefined) throw new Error("No project is open");
		return this.#core;
	}

	/** 原生对话框/通知等主进程文案是否使用英文；auto 跟随系统语言。 */
	async #english(): Promise<boolean> {
		return this.#errorLocale() === "en";
	}

	/** 主进程推送错误文案时使用的语言；与界面语言保持一致。 */
	#errorLocale(): "zh-CN" | "en" {
		if (this.#languageChoice === "en") return "en";
		if (this.#languageChoice === "zh-CN") return "zh-CN";
		return systemPrefersChinese() ? "zh-CN" : "en";
	}

	#settingsCore(): Core {
		if (this.#core !== undefined) return this.#core;
		this.#core = new Core({
			requestApproval: (request, sessionId, signal) => this.#requestApproval(request, sessionId, signal),
			requestUserInput: (request, sessionId, signal) => this.#requestUserInput(request, sessionId, signal),
			onWarning: (message) => {
				this.#warnings = [...this.#warnings.slice(-(MAX_WARNINGS - 1)), message];
				// 会话标题是后台装饰性任务，失败只留诊断，不打断对话；下回合会自动重试。
				if (message.startsWith("Session title generation")) return;
				// 空 AGENTS.md 是正常状态，不进入对话。
				if (message.startsWith("Skipped empty instruction file")) return;
				const sessionId = this.#current?.meta.id;
				if (sessionId !== undefined)
					this.#inlineNotice(sessionId, "warn", describeUserError(message, this.#errorLocale()));
			},
			hostKind: "desktop",
			...(this.#homeDir === undefined ? {} : { homeDir: this.#homeDir }),
		});
		return this.#core;
	}

	#requiredProject(): string {
		if (this.#projectRoot === undefined) throw new Error("No project is open");
		return this.#projectRoot;
	}

	#requireCurrent(): Session {
		if (this.#current === undefined) throw new Error("No session is active");
		return this.#current;
	}
}

/** 主进程没有渲染层的 navigator；用 ICU 默认 locale 判断系统语言。 */
function systemPrefersChinese(): boolean {
	return Intl.DateTimeFormat().resolvedOptions().locale.toLowerCase().startsWith("zh");
}

function toQueuedImage(id: string, image: SessionImageInput): QueuedImage {
	return {
		id,
		mediaType: image.mediaType,
		width: image.width,
		height: image.height,
		bytes: Buffer.byteLength(image.data, "base64"),
	};
}

/** 把配置摘要转成工作区默认配置视图；缺省/非法值回落到 off/ask。 */
function toProjectConfigView(summary: Record<string, unknown> | undefined): ProjectConfigView {
	return {
		...(typeof summary?.provider === "string" && summary.provider.length > 0 ? { provider: summary.provider } : {}),
		...(typeof summary?.model === "string" && summary.model.length > 0 ? { model: summary.model } : {}),
		reasoningEffort:
			typeof summary?.reasoningEffort === "string" ? (summary.reasoningEffort as ReasoningEffort) : "off",
		approval: typeof summary?.approval === "string" ? (summary.approval as ApprovalMode) : "ask",
	};
}

function toQueuedMessage(entry: QueuedEntry, state: QueuedMessage["state"]): QueuedMessage {
	const images = entry.images.map(({ id, image }) => toQueuedImage(id, image));
	return { id: entry.id, text: entry.text, imageCount: images.length, images, state };
}

function toApprovalCard(request: ApprovalRequest, sessionId: string): ApprovalCard {
	const raw = typeof request.args === "string" ? request.args : (JSON.stringify(request.args, null, 2) ?? "");
	const summary = `${request.tool} · ${oneLine(raw, 140)}`;
	const preview = raw.length > MAX_PREVIEW_CHARS ? `${raw.slice(0, MAX_PREVIEW_CHARS)}…` : raw;
	let saveShort: string | undefined;
	try {
		saveShort = approvalScope(request.tool, request.args).label;
	} catch {
		saveShort = undefined;
	}
	return {
		id: request.id,
		sessionId,
		tool: request.tool,
		risk: request.risk,
		reason: request.reason,
		summary,
		preview,
		...(saveShort === undefined ? {} : { saveShort }),
		requestedAt: new Date().toISOString(),
	};
}

function oneLine(text: string, limit: number): string {
	const clean = text.replaceAll(/\s+/g, " ").trim();
	return clean.length <= limit ? clean : `${clean.slice(0, limit - 1)}…`;
}

function messageOf(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

function isAbortError(error: unknown): boolean {
	return error instanceof Error && (error.name === "AbortError" || /aborted/i.test(error.message));
}

function delay(ms: number): Promise<void> {
	return new Promise((resolve) => {
		const timer = setTimeout(resolve, ms);
		timer.unref();
	});
}

function showOpenDialog(
	window: BrowserWindow | undefined,
	options: Electron.OpenDialogOptions,
): Promise<Electron.OpenDialogReturnValue> {
	return window === undefined ? dialog.showOpenDialog(options) : dialog.showOpenDialog(window, options);
}

function showSaveDialog(
	window: BrowserWindow | undefined,
	options: Electron.SaveDialogOptions,
): Promise<Electron.SaveDialogReturnValue> {
	return window === undefined ? dialog.showSaveDialog(options) : dialog.showSaveDialog(window, options);
}
