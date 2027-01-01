import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { ConversationEventsPage, EventRecord } from "@moros/core";
import type { DiscoveredModel, DiscoverModelsRequest } from "@moros/core";
import type { ModelMetadata as CatalogModelMetadata } from "@moros/core";
import type { TestModelRequest, TestModelResult } from "@moros/core";
import type { ApprovalMode, DiagnosticReport, FileChangeDiff } from "@moros/core";
import type { QuestionAnswer } from "@moros/core";
import type { ReasoningEffort } from "@moros/core";
import type { SessionExportResult } from "@moros/core";
import type { SkillSummary } from "@moros/core";
import type { ProviderDraft, SettingsPatch, SettingsSnapshot } from "@moros/core";
import type { ReadTextFileResult } from "@moros/core";

import {
	PUSH_CHANNEL,
	type ArchivedSessionsQuery,
	type AttachmentReadResult,
	type ChangeStats,
	type ChatLiveResult,
	type ChatReplaceUserMessageInput,
	type ChatSendInput,
	type ChatSendResult,
	type CheckpointView,
	type DesktopBridge,
	type FileChangeSummary,
	type GitBranches,
	type GitChangeDiff,
	type GitCheckoutResult,
	type GitWorkspaceStatus,
	type McpServerDetail,
	type McpServerDraftInput,
	type ProjectConfigView,
	type ProjectSelection,
	type ProjectSnapshot,
	type PushMessage,
	type QueueMessageEditContent,
	type QueueMessageEditInput,
	type QueueSendNowResult,
	type RecentProject,
	type ReviewResult,
	type RpcError,
	type RpcResult,
	type SessionContext,
	type SessionCreateInput,
	type SessionListQuery,
	type SessionView,
	type TerminalDataChunk,
	type TerminalExitInfo,
	type TerminalSessionInfo,
	type BrowserBounds,
	type PreparedImage,
	type PickedAttachment,
	type SkillDocumentResult,
	type SkillDraftInput,
	type TraceTurn,
	type UserInstructionsSnapshot,
	type WorkspaceTarget,
	type WorkspaceTrustView,
} from "../shared/contract.ts";

const NOT_IMPLEMENTED = "not-implemented";

type InvokeArgs = Record<string, unknown>;

function toRpcError(error: unknown): RpcError {
	if (typeof error === "object" && error !== null) {
		const { message, code } = error as { message?: unknown; code?: unknown };
		if (typeof message === "string") {
			return typeof code === "string" ? { code, message } : { message };
		}
	}
	return { message: typeof error === "string" ? error : String(error) };
}

async function invokeCommand<T>(command: string, args?: InvokeArgs): Promise<RpcResult<T>> {
	try {
		const value = args === undefined ? await invoke<T>(command) : await invoke<T>(command, args);
		return { ok: true, value };
	} catch (error) {
		return { ok: false, error: toRpcError(error) };
	}
}

function subscribeEvent<T>(channel: string, listener: (payload: T) => void): () => void {
	let unlisten: UnlistenFn | undefined;
	let disposed = false;
	void listen<T>(channel, (event) => {
		listener(event.payload);
	})
		.then((stop) => {
			if (disposed) stop();
			else unlisten = stop;
		})
		.catch((error: unknown) => {
			console.warn(`[moros] 无法订阅宿主事件：${toRpcError(error).message}`);
		});
	return () => {
		disposed = true;
		unlisten?.();
		unlisten = undefined;
	};
}

function subscribePush(listener: (message: PushMessage) => void): () => void {
	let unlisten: UnlistenFn | undefined;
	let disposed = false;
	void listen<PushMessage>(PUSH_CHANNEL, (event) => {
		listener(event.payload);
	})
		.then((stop) => {
			if (disposed) stop();
			else unlisten = stop;
		})
		.catch((error: unknown) => {
			console.warn(`[moros] 无法订阅宿主事件：${toRpcError(error).message}`);
		});
	return () => {
		disposed = true;
		unlisten?.();
		unlisten = undefined;
	};
}

function bytesToBase64(bytes: Uint8Array): string {
	const chunkSize = 0x8000;
	let binary = "";
	for (let offset = 0; offset < bytes.length; offset += chunkSize) {
		binary += String.fromCharCode(...bytes.subarray(offset, offset + chunkSize));
	}
	return btoa(binary);
}

function notImplemented(method: string): Promise<RpcResult<never>> {
	return Promise.resolve({
		ok: false,
		error: { code: NOT_IMPLEMENTED, message: `桌面命令尚未迁移：${method}` },
	});
}

const implemented = {
	appState: () => invokeCommand("app_state"),
	openProjectDialog: () => invokeCommand<ProjectSnapshot | null>("open_project_dialog"),
	openProject: (path: string, roots?: readonly string[]) =>
		invokeCommand<ProjectSnapshot>("open_project", roots === undefined ? { path } : { path, roots }),
	selectProjectDialog: () => invokeCommand<ProjectSelection | null>("select_project_dialog"),
	createProjectDialog: (name: string) => invokeCommand<ProjectSelection | null>("create_project_dialog", { name }),
	pickDirectory: () => invokeCommand<readonly string[] | null>("pick_directory"),
	registerProject: (root: string, name?: string, roots?: readonly string[]) =>
		invokeCommand<ProjectSelection>("register_project", {
			root,
			...(name === undefined ? {} : { name }),
			...(roots === undefined ? {} : { roots }),
		}),
	openProjectFolder: (root: string) => invokeCommand<void>("open_project_folder", { root }),
	openTerminal: (root: string) => invokeCommand<void>("open_terminal", { root }),
	terminalOpen: (root: string, cwd: string | undefined, cols: number, rows: number) =>
		invokeCommand<TerminalSessionInfo>("terminal_open", { root, cwd: cwd ?? null, cols, rows }),
	terminalWrite: (id: string, data: string) => invokeCommand<void>("terminal_write", { id, data }),
	terminalResize: (id: string, cols: number, rows: number) =>
		invokeCommand<void>("terminal_resize", { id, cols, rows }),
	terminalKill: (id: string) => invokeCommand<void>("terminal_kill", { id }),
	onTerminalData: (handler: (chunk: TerminalDataChunk) => void) => subscribeEvent("moros:terminal-data", handler),
	onTerminalExit: (handler: (info: TerminalExitInfo) => void) => subscribeEvent("moros:terminal-exit", handler),
	browserOpen: (url: string, bounds: BrowserBounds) => invokeCommand<void>("browser_open", { url, ...bounds }),
	browserNavigate: (url: string) => invokeCommand<void>("browser_navigate", { url }),
	browserBack: () => invokeCommand<void>("browser_back"),
	browserForward: () => invokeCommand<void>("browser_forward"),
	browserReload: () => invokeCommand<void>("browser_reload"),
	browserSetBounds: (bounds: BrowserBounds) => invokeCommand<void>("browser_set_bounds", { ...bounds }),
	browserSetVisible: (visible: boolean) => invokeCommand<void>("browser_set_visible", { visible }),
	browserClose: () => invokeCommand<void>("browser_close"),
	onBrowserUrl: (handler: (info: { readonly url: string }) => void) => subscribeEvent("moros:browser-url", handler),
	copyProjectPath: (root: string) => invokeCommand<void>("copy_project_path", { root }),
	forgetProject: (root: string) => invokeCommand<readonly RecentProject[]>("forget_project", { root }),
	prepareWorkspace: (target: WorkspaceTarget) => invokeCommand<ProjectSnapshot>("prepare_workspace", { target }),
	gitBranches: (root: string) => invokeCommand<GitBranches>("git_branches", { root }),
	gitWorkspaceStatus: (root: string) => invokeCommand<GitWorkspaceStatus>("git_workspace_status", { root }),
	gitWorkspaceDiff: (root: string, group: GitChangeDiff["group"], path: string) =>
		invokeCommand<GitChangeDiff>("git_workspace_diff", { root, group, path }),
	gitCheckout: (root: string, branch: string) => invokeCommand<GitCheckoutResult>("git_checkout", { root, branch }),
	copyText: (text: string) => invokeCommand<void>("copy_text", { text }),
	revealWorkspaceFile: (path: string) => invokeCommand<void>("reveal_workspace_file", { path }),
	openExternal: (url: string) => invokeCommand<void>("open_external", { url }),
	settingsGet: () => invokeCommand("settings_get"),
	settingsUpdate: (patch: SettingsPatch) => invokeCommand<SettingsSnapshot>("settings_update", { patch }),
	settingsUpsertProvider: (name: string, draft: ProviderDraft) =>
		invokeCommand<SettingsSnapshot>("settings_upsert_provider", { name, draft }),
	settingsDeleteProvider: (name: string) => invokeCommand<SettingsSnapshot>("settings_delete_provider", { name }),
	settingsRenameProvider: (from: string, to: string) =>
		invokeCommand<SettingsSnapshot>("settings_rename_provider", { from, to }),
	settingsRevealSecret: (name: string) => invokeCommand<string>("settings_reveal_secret", { name }),
	settingsLookupModelMetadata: (id: string) =>
		invokeCommand<CatalogModelMetadata | null>("settings_lookup_model_metadata", { id }),
	settingsDiscoverModels: (input: DiscoverModelsRequest) =>
		invokeCommand<readonly DiscoveredModel[]>("settings_discover_models", { input }),
	userInstructionsGet: () => invokeCommand<UserInstructionsSnapshot>("user_instructions_get"),
	userInstructionsSave: (content: string, expectedRevision: string | null) =>
		invokeCommand<UserInstructionsSnapshot>("user_instructions_save", { content, expectedRevision }),
	modelsList: () => invokeCommand("models_list"),
	configSummary: () => invokeCommand("config_summary"),
	skillsList: () => invokeCommand("skills_list"),
	skillUpsert: (draft: SkillDraftInput, path?: string) =>
		invokeCommand<SkillSummary>("skill_upsert", path === undefined ? { draft } : { draft, path }),
	skillRemove: (path: string) => invokeCommand<void>("skill_remove", { path }),
	skillDetail: (path: string) => invokeCommand<SkillDocumentResult>("skill_detail", { path }),
	skillImport: () => invokeCommand<SkillSummary | null>("skill_import"),
	trustAccept: (remember: boolean) => invokeCommand<WorkspaceTrustView>("trust_accept", { remember }),
	trustDeny: () => invokeCommand<WorkspaceTrustView>("trust_deny"),
	doctor: () => invokeCommand<DiagnosticReport>("doctor"),
	auditQuery: (grep?: string) =>
		invokeCommand<readonly Record<string, unknown>[]>("audit_query", grep === undefined ? {} : { grep }),
	diffGet: (seq: number) => invokeCommand<FileChangeDiff>("diff_get", { seq }),
	traceGet: (sessionId?: string) =>
		invokeCommand<readonly TraceTurn[]>("trace_get", sessionId === undefined ? {} : { sessionId }),
	settingsTestModel: (input: TestModelRequest) => invokeCommand<TestModelResult>("settings_test_model", { input }),
	sessionSelectModel: (provider: string, model: string) =>
		invokeCommand<void>("session_select_model", { provider, model }),
	sessionSelectEffort: (effort: ReasoningEffort) => invokeCommand<void>("session_select_effort", { effort }),
	sessionSelectApproval: (mode: ApprovalMode) => invokeCommand<void>("session_select_approval", { mode }),
	sessionSetPlan: (enabled: boolean) => invokeCommand<boolean>("session_set_plan", { enabled }),
	sessionPlanApprove: () => invokeCommand<{ path: string; prompt: string }>("session_plan_approve"),
	sessionSpecStart: (goal: string) => invokeCommand<{ slug: string }>("session_spec_start", { goal }),
	sessionSpecResume: (name: string) =>
		invokeCommand<{ slug: string; stage: string; prompt: string }>("session_spec_resume", {
			name,
		}),
	sessionSpecLeave: () => invokeCommand<void>("session_spec_leave"),
	sessionSpecApprove: () => invokeCommand<{ slug: string; nextStage: string; prompt: string }>("session_spec_approve"),
	mcpStatus: () => invokeCommand("mcp_status"),
	mcpReconnect: (name: string) => invokeCommand("mcp_reconnect", { name }),
	mcpHealth: () => invokeCommand("mcp_health"),
	mcpServerUpsert: (name: string, draft: McpServerDraftInput) =>
		invokeCommand<McpServerDetail>("mcp_server_upsert", { name, draft }),
	mcpServerRemove: (name: string) => invokeCommand<void>("mcp_server_remove", { name }),
	mcpServerDetail: (name: string) => invokeCommand<McpServerDetail | null>("mcp_server_detail", { name }),
	mcpReload: () => invokeCommand<void>("mcp_reload"),
	imagesPick: () => invokeCommand<PreparedImage | null>("images_pick"),
	imagesFromWorkspace: (path: string) => invokeCommand<PreparedImage>("images_from_workspace", { path }),
	imagesFromBytes: (bytes: Uint8Array, mediaType?: string) => {
		const bytesBase64 = bytesToBase64(bytes);
		return invokeCommand<PreparedImage>(
			"images_from_bytes",
			mediaType === undefined ? { bytesBase64 } : { bytesBase64, mediaType },
		);
	},
	filesPick: () => invokeCommand<PickedAttachment | null>("files_pick"),
	filesPickFolder: () => invokeCommand<PickedAttachment | null>("files_pick_folder"),
	fileReadPicked: (path: string) => invokeCommand<ReadTextFileResult>("file_read_picked", { path }),
	sessionsList: (query: SessionListQuery) => invokeCommand("sessions_list", { query }),
	sessionsCreate: (input: SessionCreateInput) => invokeCommand<SessionContext>("sessions_create", { input }),
	sessionsActivate: (id: string) => invokeCommand<SessionContext>("sessions_activate", { id }),
	sessionsRename: (id: string, title: string) => invokeCommand<void>("sessions_rename", { id, title }),
	sessionsArchive: (id: string, archived: boolean) => invokeCommand<void>("sessions_archive", { id, archived }),
	sessionsDelete: (ids: readonly string[]) =>
		invokeCommand<{ deleted: readonly string[]; failed: readonly { id: string; error: string }[] }>("sessions_delete", {
			ids,
		}),
	sessionsRenameInTarget: (id: string, title: string, target: WorkspaceTarget) =>
		invokeCommand<void>("sessions_rename_in_target", { id, title, target }),
	sessionsArchiveInTarget: (id: string, archived: boolean, target: WorkspaceTarget) =>
		invokeCommand<void>("sessions_archive_in_target", { id, archived, target }),
	sessionsDeleteInTarget: (ids: readonly string[], target: WorkspaceTarget) =>
		invokeCommand<{ deleted: readonly string[]; failed: readonly { id: string; error: string }[] }>(
			"sessions_delete_in_target",
			{ ids, target },
		),
	sessionsFork: (id: string, uptoSeq?: number) =>
		invokeCommand<SessionView>("sessions_fork", uptoSeq === undefined ? { id } : { id, uptoSeq }),
	sessionsExport: (id: string) => invokeCommand<SessionExportResult | null>("sessions_export", { id }),
	sessionsOpenWorkspace: (id: string) => invokeCommand<void>("sessions_open_workspace", { id }),
	sessionsCheckpoint: () => invokeCommand<CheckpointView | null>("sessions_checkpoint"),
	sessionsRollback: () => invokeCommand<void>("sessions_rollback"),
	sessionsRollbackTask: () => invokeCommand<void>("sessions_rollback_task"),
	sessionsRestore: (id: string) => invokeCommand<{ restored: number; removed: number }>("sessions_restore", { id }),
	sessionsCompact: () =>
		invokeCommand<{
			compacted: boolean;
			covered: number;
			tokensBefore: number;
			tokensAfter: number;
			degraded: boolean;
		}>("sessions_compact"),
	sessionsReview: (prompt: string) => invokeCommand<ReviewResult>("sessions_review", { prompt }),
	chatSend: (input: ChatSendInput) => invokeCommand<ChatSendResult>("chat_send", { input }),
	chatReplaceUserMessage: (input: ChatReplaceUserMessageInput) =>
		invokeCommand<void>("chat_replace_user_message", { input }),
	chatAbort: () => invokeCommand<void>("chat_abort"),
	chatRetry: () => invokeCommand<void>("chat_retry"),
	chatLive: (sessionId?: string) =>
		invokeCommand<ChatLiveResult>("chat_live", sessionId === undefined ? {} : { sessionId }),
	chatClearQueue: () => invokeCommand<void>("chat_clear_queue"),
	chatQueueItemGet: (sessionId: string, id: string) =>
		invokeCommand<QueueMessageEditContent>("chat_queue_item_get", { sessionId, id }),
	chatQueueItemEdit: (input: QueueMessageEditInput) => invokeCommand<void>("chat_queue_item_edit", { input }),
	chatQueueItemDelete: (sessionId: string, id: string) =>
		invokeCommand<void>("chat_queue_item_delete", { sessionId, id }),
	chatQueueReorder: (sessionId: string, ids: readonly string[]) =>
		invokeCommand<void>("chat_queue_reorder", { sessionId, ids }),
	chatQueueSendNow: (sessionId: string, id: string) =>
		invokeCommand<QueueSendNowResult>("chat_queue_send_now", { sessionId, id }),
	approvalRespond: (id: string, decision: "allow" | "deny" | "allow-session") =>
		invokeCommand<void>("approval_respond", { id, decision }),
	userQuestionRespond: (id: string, answers: readonly QuestionAnswer[]) =>
		invokeCommand<void>("user_question_respond", { id, answers }),
	userQuestionDecline: (id: string) => invokeCommand<void>("user_question_decline", { id }),
	archivedSessionsList: (query: ArchivedSessionsQuery) => invokeCommand("archived_sessions_list", { query }),
	archivedSessionRestore: (id: string) => invokeCommand<void>("archived_session_restore", { id }),
	archivedSessionDelete: (id: string) => invokeCommand<void>("archived_session_delete", { id }),
	sessionPin: (id: string, pinned: boolean) => invokeCommand<string[]>("session_pin", { id, pinned }),
	attachmentRead: (sessionId: string, attachmentId: string) =>
		invokeCommand<AttachmentReadResult>("attachment_read", { sessionId, attachmentId }),
	sessionsEvents: (id: string, beforeSeq?: number, limit?: number) =>
		invokeCommand<ConversationEventsPage>("sessions_events", {
			id,
			...(beforeSeq === undefined ? {} : { beforeSeq }),
			...(limit === undefined ? {} : { limit }),
		}),
	sessionsReplay: (id: string) => invokeCommand<readonly EventRecord[]>("sessions_replay", { id }),
	sessionsChanges: (id?: string) =>
		invokeCommand<readonly FileChangeSummary[]>("sessions_changes", id === undefined ? {} : { id }),
	sessionsChangeStats: (id: string) => invokeCommand<ChangeStats>("sessions_change_stats", { id }),
	messageFeedback: (sessionId: string, targetSeq: number, rating: "up" | "down" | "none") =>
		invokeCommand<void>("message_feedback", { sessionId, targetSeq, rating }),
	sidebarSetWidth: (width: number) => invokeCommand<number>("sidebar_set_width", { width }),
	panelSetWidth: (width: number) => invokeCommand<number>("panel_set_width", { width }),

	workspaceDefaults: (target: WorkspaceTarget) => invokeCommand<ProjectConfigView>("workspace_defaults", { target }),
	workspaceList: (path: string, includeHidden?: boolean) =>
		invokeCommand("workspace_list", includeHidden === undefined ? { path } : { path, includeHidden }),
	workspaceRead: (path: string) => invokeCommand("workspace_read", { path }),
	workspaceReadBinary: (path: string) => invokeCommand("workspace_read_binary", { path }),

	windowMinimize: () => invokeCommand<void>("window_minimize"),
	windowToggleMaximize: () => invokeCommand<void>("window_toggle_maximize"),
	windowClose: () => invokeCommand<void>("window_close"),
	windowState: () => invokeCommand("window_state"),
	windowSetTheme: (dark: boolean | null) => invokeCommand("window_set_theme", { dark }),

	onPush: subscribePush,
};

export function createTauriBridge(): DesktopBridge {
	return new Proxy(implemented as unknown as DesktopBridge, {
		get(target, property, receiver) {
			if (typeof property !== "string") return Reflect.get(target, property, receiver);
			if (Object.hasOwn(target, property)) return Reflect.get(target, property, receiver);
			if (property === "then") return undefined;
			return () => notImplemented(property);
		},
	});
}

let installed: DesktopBridge | undefined;

/** 在 Tauri WebView 中暴露 `window.moros`；Electron preload 已暴露时保持不动。 */
export function installTauriBridge(): void {
	if ("moros" in window) return;
	installed ??= createTauriBridge();
	Object.defineProperty(window, "moros", {
		value: installed,
		configurable: false,
		enumerable: true,
		writable: false,
	});
}
