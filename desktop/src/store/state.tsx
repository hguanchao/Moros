import { createContext, useContext, useReducer, type Dispatch, type JSX, type ReactNode } from "react";

import type { ConversationEventsPage } from "@moros/core";
import type { SettingsSnapshot } from "@moros/core";
import type { EventRecord } from "@moros/core";
import type { ModelCatalog } from "@moros/core";
import type { SessionMeta } from "@moros/core";
import type {
	AppSnapshot,
	ApprovalCard,
	QuestionCard,
	GitChangeGroup,
	LiveState,
	PreparedImage,
	ProjectConfigView,
	ProjectRef,
	ProjectSelection,
	ProjectSnapshot,
	PushMessage,
	QueuedMessage,
	RecentProject,
	SessionContext,
	SessionView,
	WorkspaceTarget,
	WorkspaceTrustView,
} from "../shared/contract.ts";
import { DEFAULT_PANEL_WIDTH, DEFAULT_SIDEBAR_WIDTH } from "../shared/contract.ts";
import {
	createTaskDraft,
	MAX_DRAFT_IMAGES,
	type DraftCommand,
	type DraftMention,
	type DraftQuote,
	type TaskDraft,
} from "./draft.ts";
import { workspaceRootsSetMatch, workspaceTarget, workspaceTargetsMatch } from "../utils/workspace.ts";

export type Page = "chat" | "files" | "changes" | "trace" | "settings";

/** 右侧面板触发的跨页定位请求；由 FilesPage / ChangesPage / ChatPage 消费后清空。 */
export type PanelFocus =
	| { readonly kind: "file"; readonly path: string }
	| { readonly kind: "snapshot"; readonly path: string }
	| { readonly kind: "git"; readonly group: GitChangeGroup; readonly path: string }
	| { readonly kind: "turn"; readonly sessionId: string; readonly turnKey: string }
	| {
			readonly kind: "trace";
			readonly filter: string;
			readonly query: string;
			readonly viewMode: "graph" | "list";
			readonly turnId?: string;
			readonly stepId?: string;
	  };

/** 顶栏前进/后退记录：只保存可恢复的会话或新建任务视图。 */
export type HistoryEntry = { readonly type: "new-task" } | { readonly type: "session"; readonly sessionId: string };
export type ThemeChoice = "auto" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";

/** 会话级内联提示：警告直接显示在对应会话的输入框上方。 */
export interface InlineNotice {
	readonly tone: "warn" | "error";
	readonly text: string;
}

/** 输入框上方的运行错误条：实时态，下一次运行开始、用户关闭或重试后消失。 */
export interface RunError {
	readonly text: string;
	/** 来源：llm 已有 error 事件在对话流留摘要；run 需在流内补一行摘要。 */
	readonly source: "llm" | "run";
	/** 上游 HTTP 状态码；错误条据此选择文案，详情弹窗展示。 */
	readonly status?: number;
	/** 上游 error.type / error.code；详情弹窗展示。 */
	readonly type?: string;
	/** 展示重试按钮（瞬时错误）。 */
	readonly retry: boolean;
	/** 展示切换模型按钮（与模型绑定的错误）。 */
	readonly switchModel: boolean;
}

/** 单条会话最多保留的内联提示条数，避免长期积累拖慢渲染。 */
const MAX_INLINE_NOTICES = 20;
/** 非当前会话只缓存最近一页事件，切回时重新从宿主 hydrate。 */
const MAX_INACTIVE_SESSION_EVENTS = 200;
/** 最多保留多少个非当前会话的事件快照，避免常驻进程按访问过的会话数持续增长。 */
const MAX_INACTIVE_SESSION_CACHES = 4;

export interface ReviewState {
	readonly runId: string;
	readonly state: "running" | "done" | "error";
	readonly report?: string;
	readonly error?: string;
}

export interface SubagentProgressView {
	readonly steps: number;
	readonly totalTokens: number;
	readonly elapsedMs: number;
}

interface MessageEditSource {
	readonly sessionId: string;
	readonly inputSeq: number;
}

interface MessageEdit {
	readonly source: MessageEditSource;
	readonly previousDraft: TaskDraft;
	readonly loading: boolean;
}

export function canEditUserMessages(state: AppState): boolean {
	const current = state.current;
	if (current === undefined || current.readOnly === true || state.isNavigating || state.isSending) return false;
	const live = state.live[current.meta.id] ?? current.live;
	return !current.running && !live.running && !live.paused && current.queued === 0;
}

export interface AppState {
	readonly ready: boolean;
	readonly loadError: string | undefined;
	readonly isNavigating: boolean;
	readonly isSending: boolean;
	readonly history: readonly HistoryEntry[];
	readonly historyIndex: number;
	readonly draft: TaskDraft;
	/** 草稿目标工作区生效的默认配置；未加载完成时回退全局设置。 */
	readonly draftConfig: ProjectConfigView | undefined;
	readonly messageEdit: MessageEdit | undefined;
	/** 导航代次与编辑版本分开记录，迟到的发送不能清掉新任务或新输入。 */
	readonly draftGeneration: number;
	readonly draftRevision: number;
	readonly draftWorkspace: WorkspaceTarget | undefined;
	readonly app: AppSnapshot | undefined;
	readonly project: ProjectSnapshot | undefined;
	readonly page: Page;
	readonly sidebarOpen: boolean;
	/** 侧栏宽度（px），从宿主持久化状态读取，拖拽时更新。 */
	readonly sidebarWidth: number;
	/** 右侧面板宽度（px），从宿主持久化状态读取，拖拽时更新。 */
	readonly panelWidth: number;
	readonly sessions: readonly SessionMeta[];
	/** 侧栏本地置顶的会话 ID；按最近置顶时间排序。 */
	readonly pinnedSessionIds: readonly string[];
	readonly sessionsVersion: number;
	readonly current: SessionView | undefined;
	readonly events: Readonly<Record<string, readonly EventRecord[]>>;
	/** hasOlder：当前快照之前还有未加载的事件（按最近 200 条一批探测）。 */
	readonly eventCursors: Readonly<
		Record<string, Pick<ConversationEventsPage, "revisionSeq" | "lastSeq"> & { readonly hasOlder: boolean }>
	>;
	readonly live: Readonly<Record<string, LiveState>>;
	readonly queue: Readonly<Record<string, readonly QueuedMessage[]>>;
	readonly subagents: Readonly<Record<string, Readonly<Record<string, SubagentProgressView>>>>;
	readonly approvals: readonly ApprovalCard[];
	readonly questions: readonly QuestionCard[];
	readonly inlineNotices: Readonly<Record<string, readonly InlineNotice[]>>;
	/** 每个会话最近一次运行失败的错误条；运行开始或关闭后清除。 */
	readonly runErrors: Readonly<Record<string, RunError | undefined>>;
	readonly runStates: Readonly<Record<string, "running" | "paused" | "idle" | "error">>;
	readonly settings: SettingsSnapshot | undefined;
	/** 进入设置页时待定位的分组 key；由 SettingsApp 消费后清空。 */
	readonly pendingSettingsSection: string | undefined;
	/** 右侧面板触发的跨页定位；由目标页面消费后清空。 */
	readonly pendingFocus: PanelFocus | undefined;
	readonly models: ModelCatalog;
	readonly theme: ThemeChoice;
	readonly uiFontSize: number;
	readonly resolvedTheme: ResolvedTheme;
	readonly workspaceVersion: number;
	readonly review: ReviewState | undefined;
	readonly windowMaximized: boolean;
}

export type Action =
	| {
			readonly type: "init";
			readonly app: AppSnapshot;
			readonly settings?: SettingsSnapshot;
			readonly shouldRestoreSession?: boolean;
	  }
	| { readonly type: "new-task" }
	| { readonly type: "view-new-task" }
	| { readonly type: "history-entry"; readonly entry: HistoryEntry }
	| { readonly type: "history-index"; readonly index: number }
	| { readonly type: "navigation-loading"; readonly isLoading: boolean }
	| { readonly type: "sending"; readonly isSending: boolean }
	| { readonly type: "draft-text"; readonly text: string }
	/** 富文本编辑器整体验回写（正文 + chip 列表一次同步）。 */
	| {
			readonly type: "draft-sync";
			readonly generation: number;
			readonly text: string;
			readonly quotes: readonly DraftQuote[];
			readonly mentions: readonly DraftMention[];
			readonly commands: readonly DraftCommand[];
	  }
	| { readonly type: "message-edit-start"; readonly source: MessageEditSource; readonly generation: number }
	| {
			readonly type: "message-edit-ready";
			readonly generation: number;
			readonly text: string;
			readonly images: readonly PreparedImage[];
			/** 历史消息里的引用，回显成 chip；没有时为空。 */
			readonly quotes?: readonly DraftQuote[];
	  }
	| { readonly type: "message-edit-cancel"; readonly generation: number; readonly error?: string }
	| { readonly type: "message-edit-sent"; readonly generation: number }
	/** 追加文本到草稿末尾（划词引用显示文字）。 */
	| { readonly type: "draft-text-append"; readonly text: string }
	/** 划词引用 chip：加入 / 移除；引用原文发送时才格式化为 `> ` 块。 */
	| { readonly type: "draft-quote-added"; readonly quote: DraftQuote }
	| { readonly type: "draft-quote-removed"; readonly id: string }
	| { readonly type: "draft-mention-added"; readonly mention: DraftMention }
	| { readonly type: "draft-mention-removed"; readonly id: string }
	/** 清空全部引用/文件/技能 chip（配合正文显示文字一起清除）。 */
	| { readonly type: "draft-chips-clear" }
	| { readonly type: "draft-image-added"; readonly image: PreparedImage; readonly generation: number }
	| { readonly type: "draft-image-removed"; readonly id: string }
	| { readonly type: "draft-project"; readonly project: ProjectRef | null }
	| { readonly type: "draft-config"; readonly config: ProjectConfigView | undefined }
	| { readonly type: "draft-branch"; readonly branch: string | undefined }
	| { readonly type: "project-selected"; readonly selection: ProjectSelection; readonly generation: number }
	| {
			readonly type: "draft-options";
			readonly options: Partial<Pick<TaskDraft, "model" | "effort" | "approval" | "plan">>;
	  }
	| {
			readonly type: "draft-sent";
			readonly generation: number;
			readonly revision: number;
			readonly imageIds: readonly string[];
	  }
	| { readonly type: "prepare-workspace"; readonly project: ProjectSnapshot; readonly generation: number }
	| { readonly type: "session-created"; readonly context: SessionContext; readonly generation: number }
	| {
			readonly type: "open-project";
			readonly project: ProjectSnapshot;
			/** 会话激活与前进/后退保留历史；真正打开工作区时重置。 */
			readonly keepHistory?: boolean;
	  }
	| { readonly type: "project"; readonly project: ProjectSnapshot }
	| { readonly type: "sessions"; readonly items: readonly SessionMeta[] }
	| { readonly type: "pinned-sessions"; readonly ids: readonly string[] }
	| { readonly type: "recent-projects"; readonly projects: readonly RecentProject[] }
	| { readonly type: "session"; readonly view: SessionView }
	| { readonly type: "events"; readonly sessionId: string; readonly page: ConversationEventsPage }
	| { readonly type: "events-older"; readonly sessionId: string; readonly page: ConversationEventsPage }
	| {
			readonly type: "live-snapshot";
			readonly sessionId: string;
			readonly live: LiveState;
			readonly queued: readonly QueuedMessage[];
	  }
	| { readonly type: "push"; readonly message: PushMessage }
	| { readonly type: "page"; readonly page: Page; readonly settingsSection?: string; readonly focus?: PanelFocus }
	| { readonly type: "settings-section-consumed" }
	| { readonly type: "focus-consumed" }
	| { readonly type: "sidebar"; readonly open: boolean }
	| { readonly type: "sidebar-width"; readonly width: number }
	| { readonly type: "panel-width"; readonly width: number }
	| { readonly type: "settings"; readonly settings: SettingsSnapshot }
	| { readonly type: "models"; readonly models: ModelCatalog }
	| { readonly type: "resolved-theme"; readonly theme: ResolvedTheme }
	| { readonly type: "theme"; readonly theme: ThemeChoice }
	| { readonly type: "trust"; readonly trust: WorkspaceTrustView }
	| { readonly type: "sessions-changed" }
	| {
			readonly type: "inline-notice";
			readonly sessionId: string;
			readonly tone: InlineNotice["tone"];
			readonly text: string;
	  }
	| { readonly type: "inline-notice-dismiss"; readonly sessionId: string; readonly text: string }
	| { readonly type: "run-error-dismiss"; readonly sessionId: string }
	| { readonly type: "clear-review" }
	| { readonly type: "error"; readonly message: string };

const EMPTY_LIVE: LiveState = {
	running: false,
	paused: false,
	text: "",
	reasoning: "",
	toolOutputs: {},
};

export const initialState: AppState = {
	ready: false,
	loadError: undefined,
	isNavigating: false,
	isSending: false,
	history: [{ type: "new-task" }],
	historyIndex: 0,
	draft: createTaskDraft(),
	draftConfig: undefined,
	messageEdit: undefined,
	draftGeneration: 0,
	draftRevision: 0,
	draftWorkspace: undefined,
	app: undefined,
	project: undefined,
	current: undefined,
	settings: undefined,
	pendingSettingsSection: undefined,
	pendingFocus: undefined,
	review: undefined,
	page: "chat",
	sidebarOpen: true,
	sidebarWidth: DEFAULT_SIDEBAR_WIDTH,
	panelWidth: DEFAULT_PANEL_WIDTH,
	sessions: [],
	pinnedSessionIds: [],
	sessionsVersion: 0,
	events: {},
	eventCursors: {},
	live: {},
	queue: {},
	subagents: {},
	approvals: [],
	questions: [],
	inlineNotices: {},
	runErrors: {},
	runStates: {},
	models: { providers: [] },
	theme: "auto",
	uiFontSize: 14,
	resolvedTheme: "dark",
	workspaceVersion: 0,
	windowMaximized: false,
};

export function reducer(state: AppState, action: Action): AppState {
	switch (action.type) {
		case "init": {
			const shouldRestore = action.shouldRestoreSession !== false && state.draftGeneration === 0;
			const project = state.ready && !shouldRestore ? state.project : action.app.project;
			const settings = action.settings ?? state.settings;
			const draft = state.draft;
			const current = shouldRestore ? project?.session : state.current;
			// 启动时打开的是普通工作区且没有可恢复会话：新建任务直接关联该工作区，
			// 与「打开工作区」路径保持一致，避免输入框又退回「选择工作区」。
			const draftProject =
				shouldRestore &&
				current === undefined &&
				project !== undefined &&
				project.target.kind === "project" &&
				draft.project === null
					? { root: project.root, name: project.name }
					: draft.project;
			const nextDraft = draftProject === draft.project ? draft : { ...draft, project: draftProject };
			const restoredEntry: HistoryEntry =
				current === undefined ? { type: "new-task" } : { type: "session", sessionId: current.meta.id };
			const history = shouldRestore ? [restoredEntry] : state.history;
			return {
				...state,
				ready: true,
				loadError: undefined,
				history,
				historyIndex: shouldRestore ? 0 : Math.min(state.historyIndex, history.length - 1),
				app: action.app,
				pinnedSessionIds: action.app.pinnedSessionIds,
				sidebarWidth: action.app.sidebarWidth,
				panelWidth: action.app.panelWidth,
				project,
				settings,
				draft: nextDraft,
				theme: themeFromSettings(settings) ?? state.theme,
				uiFontSize: settings?.config.ui.fontSize ?? state.uiFontSize,
				models: project?.models ?? state.models,
				current,
				draftWorkspace:
					current === undefined &&
					project !== undefined &&
					workspaceTargetsMatch(project.target, workspaceTarget(nextDraft.project), action.app.platform)
						? project.target
						: undefined,
				...(current === undefined ? {} : { live: { ...state.live, [current.meta.id]: current.live } }),
			};
		}
		case "new-task":
			// 已在新建草稿页时重复点击只回到聊天页，不清空已选工作区、分支与输入。
			if (state.current === undefined) {
				return state.page === "chat" ? state : { ...state, page: "chat" };
			}
			return { ...newTaskState(state, true), ...pushHistory(state, { type: "new-task" }) };
		case "view-new-task":
			return {
				...restoreMessageDraft(state),
				...pruneEventCaches(state.events, state.eventCursors, undefined),
				current: undefined,
				page: "chat",
				loadError: undefined,
				isNavigating: false,
				review: undefined,
				draftWorkspace: undefined,
			};
		case "history-entry":
			return { ...state, ...pushHistory(state, action.entry) };
		case "history-index":
			return action.index < 0 || action.index >= state.history.length || action.index === state.historyIndex
				? state
				: { ...state, historyIndex: action.index };
		case "navigation-loading":
			return { ...state, isNavigating: action.isLoading };
		case "sending":
			return { ...state, isSending: action.isSending };
		case "message-edit-start":
			if (
				state.messageEdit !== undefined ||
				state.current?.meta.id !== action.source.sessionId ||
				state.draftGeneration !== action.generation ||
				!canEditUserMessages(state)
			)
				return state;
			return {
				...state,
				messageEdit: { source: action.source, previousDraft: state.draft, loading: true },
				draft: createTaskDraft(),
				draftGeneration: state.draftGeneration + 1,
				draftRevision: 0,
			};
		case "message-edit-ready":
			if (state.messageEdit?.loading !== true || state.draftGeneration !== action.generation) return state;
			return {
				...state,
				messageEdit: { ...state.messageEdit, loading: false },
				draft: {
					...state.draft,
					text: action.text,
					images: action.images,
					quotes: action.quotes ?? [],
					chipsFirst: true,
				},
			};
		case "message-edit-cancel": {
			if (state.messageEdit === undefined || state.draftGeneration !== action.generation) return state;
			const restored = restoreMessageDraft(state);
			return action.error === undefined
				? restored
				: {
						...restored,
						inlineNotices: appendInlineNotice(
							state.inlineNotices,
							state.messageEdit.source.sessionId,
							"error",
							action.error,
						),
					};
		}
		case "message-edit-sent":
			if (state.messageEdit === undefined || state.draftGeneration !== action.generation) return state;
			return restoreMessageDraft(state);
		case "draft-sync":
			if (state.draftGeneration !== action.generation) return state;
			return {
				...state,
				draft: {
					...state.draft,
					text: action.text,
					quotes: action.quotes,
					mentions: action.mentions,
					commands: action.commands,
					// 用户开始编辑后回到默认顺序（正文在前、chip 在后）
					chipsFirst: false,
				},
				draftRevision: state.draftRevision + 1,
			};
		case "draft-text":
			return action.text === state.draft.text
				? state
				: { ...state, draft: { ...state.draft, text: action.text }, draftRevision: state.draftRevision + 1 };
		case "draft-text-append":
			if (action.text.length === 0) return state;
			return {
				...state,
				draft: { ...state.draft, text: state.draft.text + action.text },
				draftRevision: state.draftRevision + 1,
			};
		case "draft-quote-added":
			if (action.quote.text.trim().length === 0) return state;
			return {
				...state,
				draft: { ...state.draft, quotes: [...state.draft.quotes, action.quote] },
				draftRevision: state.draftRevision + 1,
			};
		case "draft-quote-removed":
			return {
				...state,
				draft: { ...state.draft, quotes: state.draft.quotes.filter((quote) => quote.id !== action.id) },
				draftRevision: state.draftRevision + 1,
			};
		case "draft-mention-added":
			if (action.mention.value.trim().length === 0) return state;
			return {
				...state,
				draft: { ...state.draft, mentions: [...state.draft.mentions, action.mention] },
				draftRevision: state.draftRevision + 1,
			};
		case "draft-mention-removed":
			return {
				...state,
				draft: { ...state.draft, mentions: state.draft.mentions.filter((mention) => mention.id !== action.id) },
				draftRevision: state.draftRevision + 1,
			};
		case "draft-chips-clear":
			return {
				...state,
				draft: { ...state.draft, quotes: [], mentions: [], commands: [] },
				draftRevision: state.draftRevision + 1,
			};
		case "draft-image-added": {
			if (
				action.generation !== state.draftGeneration ||
				state.draft.images.some((image) => image.id === action.image.id)
			) {
				return state;
			}
			if (state.draft.images.length >= MAX_DRAFT_IMAGES) {
				// 超出图片上限时静默忽略，不再弹提示。
				return state;
			}
			return {
				...state,
				draft: { ...state.draft, images: [...state.draft.images, action.image] },
				draftRevision: state.draftRevision + 1,
			};
		}
		case "draft-image-removed":
			return {
				...state,
				draft: { ...state.draft, images: state.draft.images.filter((image) => image.id !== action.id) },
				draftRevision: state.draftRevision + 1,
			};
		case "draft-project":
			return state.current === undefined
				? {
						...state,
						draft: { ...state.draft, project: action.project, branch: undefined },
						draftConfig: undefined,
						draftWorkspace: undefined,
					}
				: state;
		case "draft-config":
			return { ...state, draftConfig: action.config };
		case "draft-branch":
			return state.current === undefined ? { ...state, draft: { ...state.draft, branch: action.branch } } : state;
		case "project-selected": {
			const canAssociate = action.generation === state.draftGeneration && state.current === undefined;
			return {
				...state,
				app: appWithRecentProjects(state.app, action.selection.recentProjects),
				sessionsVersion: state.sessionsVersion + 1,
				...(canAssociate
					? {
							draft: { ...state.draft, project: action.selection.project, branch: undefined },
							draftConfig: undefined,
							draftWorkspace: undefined,
						}
					: {}),
			};
		}
		case "draft-options":
			return { ...state, draft: { ...state.draft, ...action.options } };
		case "draft-sent": {
			if (action.generation !== state.draftGeneration) return state;
			const images = state.draft.images.filter((image) => !action.imageIds.includes(image.id));
			return {
				...state,
				draft: {
					...state.draft,
					text: action.revision === state.draftRevision ? "" : state.draft.text,
					images,
					// 引用随本次发送一起清空；发送期间新加的引用（revision 已变）保留。
					quotes: action.revision === state.draftRevision ? [] : state.draft.quotes,
					mentions: action.revision === state.draftRevision ? [] : state.draft.mentions,
					commands: action.revision === state.draftRevision ? [] : state.draft.commands,
				},
				draftRevision: state.draftRevision + 1,
			};
		}
		case "prepare-workspace": {
			if (
				action.generation !== state.draftGeneration ||
				state.current !== undefined ||
				!workspaceTargetsMatch(
					action.project.target,
					workspaceTarget(state.draft.project),
					state.app?.platform ?? "win32",
				)
			) {
				return state;
			}
			return { ...updateWorkspace(state, action.project), draftWorkspace: action.project.target, loadError: undefined };
		}
		case "session-created": {
			if (action.generation !== state.draftGeneration) return state;
			return {
				...selectSession(updateWorkspace(state, action.context.project), action.context.session),
				...enterCreatedSession(state, action.context.session.meta.id),
				draftWorkspace: undefined,
			};
		}
		case "open-project": {
			const entry: HistoryEntry =
				action.project.session === undefined
					? { type: "new-task" }
					: { type: "session", sessionId: action.project.session.meta.id };
			return {
				...updateWorkspace(state, action.project),
				...pruneEventCaches(state.events, state.eventCursors, action.project.session?.meta.id),
				current: action.project.session,
				// 打开没有可恢复会话的工作区时，新建任务直接关联该工作区，
				// 否则输入框会退回「选择工作区」，用户得再选一次刚添加的工作区。
				draft: state.messageEdit?.previousDraft ?? {
					...createTaskDraft(),
					project:
						action.project.session === undefined && action.project.target.kind === "project"
							? { root: action.project.root, name: action.project.name }
							: null,
				},
				draftConfig: undefined,
				messageEdit: undefined,
				draftGeneration: state.draftGeneration + 1,
				draftRevision: 0,
				draftWorkspace: undefined,
				sessionsVersion: state.sessionsVersion + 1,
				loadError: undefined,
				page: "chat",
				ready: true,
				...(action.keepHistory === true ? {} : resetHistory(entry)),
			};
		}
		case "project":
			return state.project?.root === action.project.root ? updateWorkspace(state, action.project) : state;
		case "sessions":
			return { ...state, sessions: action.items };
		case "pinned-sessions":
			return { ...state, pinnedSessionIds: action.ids };
		case "recent-projects":
			return {
				...state,
				app: state.app === undefined ? undefined : { ...state.app, recentProjects: action.projects },
				sessionsVersion: state.sessionsVersion + 1,
			};
		case "session":
			return {
				...selectSession(state, action.view),
				draftGeneration: state.draftGeneration + 1,
				draftWorkspace: undefined,
			};
		case "events": {
			const { sessionId, page } = action;
			const cursor = state.eventCursors[sessionId];
			const revisionSeq = cursor?.revisionSeq ?? 0;
			if (page.revisionSeq < revisionSeq) return state;
			const existing = state.events[sessionId] ?? [];
			// 页面携带未见过的替换时，旧缓存不能与它混合；只保留快照之后实时收到的事件。
			const retained = page.revisionSeq > revisionSeq ? existing.filter((event) => event.seq > page.lastSeq) : existing;
			return {
				...state,
				events: { ...state.events, [sessionId]: mergeEvents(retained, page.events) },
				eventCursors: {
					...state.eventCursors,
					[sessionId]: {
						revisionSeq: page.revisionSeq,
						lastSeq: Math.max(cursor?.lastSeq ?? 0, page.lastSeq),
						hasOlder: page.events.length >= 200,
					},
				},
			};
		}
		case "events-older": {
			const { sessionId, page } = action;
			const cursor = state.eventCursors[sessionId];
			// 替换版本变化说明快照已被重写，旧缓存不能继续叠加旧页。
			if (cursor !== undefined && page.revisionSeq !== cursor.revisionSeq) return state;
			const existing = state.events[sessionId] ?? [];
			const incoming = page.events.filter((event) => (existing[0]?.seq ?? Infinity) > event.seq);
			if (incoming.length === 0) return state;
			return {
				...state,
				events: { ...state.events, [sessionId]: mergeEvents(incoming, existing) },
				eventCursors: {
					...state.eventCursors,
					[sessionId]: {
						revisionSeq: page.revisionSeq,
						lastSeq: Math.max(cursor?.lastSeq ?? 0, page.lastSeq),
						hasOlder: page.events.length >= 200,
					},
				},
			};
		}
		case "live-snapshot":
			return {
				...state,
				live: { ...state.live, [action.sessionId]: action.live },
				queue: { ...state.queue, [action.sessionId]: action.queued },
				...(state.current?.meta.id === action.sessionId
					? { current: { ...state.current, live: action.live, queued: action.queued.length } }
					: {}),
			};
		case "push":
			return applyPush(state, action.message);
		case "page":
			return {
				...state,
				page: action.page,
				...(action.settingsSection === undefined ? {} : { pendingSettingsSection: action.settingsSection }),
				pendingFocus: action.focus,
			};
		case "settings-section-consumed":
			return { ...state, pendingSettingsSection: undefined };
		case "focus-consumed":
			return state.pendingFocus === undefined ? state : { ...state, pendingFocus: undefined };
		case "sidebar":
			return { ...state, sidebarOpen: action.open };
		case "sidebar-width":
			return { ...state, sidebarWidth: action.width };
		case "panel-width":
			return { ...state, panelWidth: action.width };
		case "settings":
			return applySettingsSnapshot(state, action.settings);
		case "models":
			return {
				...state,
				models: action.models,
				...(state.project === undefined ? {} : { project: { ...state.project, models: action.models } }),
			};
		case "resolved-theme":
			return { ...state, resolvedTheme: action.theme };
		case "theme":
			return { ...state, theme: action.theme };
		case "trust":
			return {
				...state,
				...(state.project === undefined ? {} : { project: { ...state.project, trust: action.trust } }),
			};
		case "sessions-changed":
			return { ...state, sessionsVersion: state.sessionsVersion + 1 };
		case "inline-notice":
			return {
				...state,
				inlineNotices: appendInlineNotice(state.inlineNotices, action.sessionId, action.tone, action.text),
			};
		case "inline-notice-dismiss": {
			const notices = state.inlineNotices[action.sessionId] ?? [];
			const index = notices.findIndex((notice) => notice.text === action.text);
			if (index < 0) return state;
			return {
				...state,
				inlineNotices: {
					...state.inlineNotices,
					[action.sessionId]: [...notices.slice(0, index), ...notices.slice(index + 1)],
				},
			};
		}
		case "run-error-dismiss":
			return { ...state, runErrors: withoutKey(state.runErrors, action.sessionId) };
		case "clear-review":
			return { ...state, review: undefined };
		case "error":
			return { ...state, ready: true, loadError: action.message };
	}
}

/** 全局设置快照统一入口：action 与 push 都走这里，避免两处漏更新主题/字号。 */
function applySettingsSnapshot(state: AppState, settings: SettingsSnapshot): AppState {
	return {
		...state,
		settings,
		theme: settings.config.ui.theme,
		uiFontSize: settings.config.ui.fontSize,
	};
}

function applyPush(state: AppState, message: PushMessage): AppState {
	switch (message.type) {
		case "event": {
			const { sessionId, event } = message;
			const cursor = state.eventCursors[sessionId];
			if (event.seq <= (cursor?.revisionSeq ?? 0)) return state;
			const replacesInputSeq = event.type === "user.input" ? event.payload.replacesInputSeq : undefined;
			const existing = state.events[sessionId] ?? [];
			const retained =
				replacesInputSeq === undefined
					? existing
					: existing.filter((entry) => entry.seq < replacesInputSeq || entry.seq > event.seq);
			const merged = mergeEvents(retained, [event]);
			const nextEvents = state.current?.meta.id === sessionId ? merged : merged.slice(-MAX_INACTIVE_SESSION_EVENTS);
			const live = state.live[sessionId];
			let nextLive = live;
			if (live !== undefined) {
				if (message.event.type === "llm.request" || message.event.type === "llm.response") {
					nextLive = { ...live, text: "", reasoning: "" };
				} else if (message.event.type === "tool.result") {
					const outputs = { ...live.toolOutputs };
					delete outputs[message.event.payload.toolCallId];
					nextLive = { ...live, toolOutputs: outputs };
				}
			}
			return {
				...state,
				events: { ...state.events, [sessionId]: nextEvents },
				eventCursors: {
					...state.eventCursors,
					[sessionId]: {
						revisionSeq: replacesInputSeq === undefined ? (cursor?.revisionSeq ?? 0) : event.seq,
						lastSeq: Math.max(cursor?.lastSeq ?? 0, event.seq),
						hasOlder: replacesInputSeq === undefined ? (cursor?.hasOlder ?? false) : false,
					},
				},
				...(replacesInputSeq === undefined
					? {}
					: {
							inlineNotices: { ...state.inlineNotices, [sessionId]: [] },
							runErrors: withoutKey(state.runErrors, sessionId),
							subagents: { ...state.subagents, [sessionId]: {} },
						}),
				...(nextLive === undefined ? {} : { live: { ...state.live, [sessionId]: nextLive } }),
				...(nextLive !== undefined && state.current?.meta.id === sessionId
					? { current: { ...state.current, live: nextLive } }
					: {}),
			};
		}
		case "retry": {
			const live = state.live[message.sessionId] ?? EMPTY_LIVE;
			return { ...state, live: { ...state.live, [message.sessionId]: { ...live, text: "", reasoning: "" } } };
		}
		case "subagent": {
			const existing = state.subagents[message.sessionId] ?? {};
			return {
				...state,
				subagents: {
					...state.subagents,
					[message.sessionId]: {
						...existing,
						[message.progress.toolCallId]: {
							steps: message.progress.steps,
							totalTokens: message.progress.totalTokens,
							elapsedMs: message.progress.elapsedMs,
						},
					},
				},
			};
		}
		case "run": {
			const live = state.live[message.sessionId] ?? EMPTY_LIVE;
			const ended = message.state === "idle" || message.state === "error";
			const nextLive: LiveState = ended
				? { ...live, running: false, paused: false, text: "", reasoning: "", toolOutputs: {} }
				: { ...live, running: message.state === "running", paused: message.state === "paused" };
			return {
				...state,
				runStates: { ...state.runStates, [message.sessionId]: message.state },
				live: { ...state.live, [message.sessionId]: nextLive },
				// 新一轮开始即清除旧错误条；运行失败时写入带动作分类的新条目。
				runErrors:
					message.state === "running"
						? withoutKey(state.runErrors, message.sessionId)
						: message.state === "error" && message.error !== undefined
							? {
									...state.runErrors,
									[message.sessionId]: {
										text: message.error,
										source: message.errorSource ?? "run",
										...(message.errorStatus === undefined ? {} : { status: message.errorStatus }),
										...(message.errorType === undefined ? {} : { type: message.errorType }),
										retry: message.errorActions?.retry ?? false,
										switchModel: message.errorActions?.switchModel ?? false,
									},
								}
							: state.runErrors,
				...(state.current?.meta.id === message.sessionId
					? {
							current: {
								...state.current,
								running: message.state === "running",
								live: nextLive,
							},
						}
					: {}),
			};
		}
		case "approval": {
			if (state.approvals.some((card) => card.id === message.card.id)) return state;
			return { ...state, approvals: [...state.approvals, message.card] };
		}
		case "approval-cleared":
			return { ...state, approvals: state.approvals.filter((card) => card.id !== message.id) };
		case "question": {
			if (state.questions.some((card) => card.id === message.card.id)) return state;
			return { ...state, questions: [...state.questions, message.card] };
		}
		case "question-cleared":
			return { ...state, questions: state.questions.filter((card) => card.id !== message.id) };
		case "session-updated": {
			const sessions = upsertMeta(state.sessions, message.meta);
			return {
				...state,
				sessions,
				...(state.current?.meta.id === message.meta.id ? { current: { ...state.current, meta: message.meta } } : {}),
			};
		}
		case "session-pins":
			return { ...state, pinnedSessionIds: message.ids };
		case "sidebar-width":
			return { ...state, sidebarWidth: message.width };
		case "panel-width":
			return { ...state, panelWidth: message.width };
		case "session-cleared": {
			const sessionId = message.sessionId;
			const history = pruneHistorySession(state.history, state.historyIndex, sessionId);
			const next = {
				...state,
				...history,
				sessions: state.sessions.filter((meta) => meta.id !== sessionId),
				sessionsVersion: state.sessionsVersion + 1,
				// 会话删除后清掉全部按会话索引的缓存，避免长跑进程累积历史事件与队列。
				events: withoutKey(state.events, sessionId),
				eventCursors: withoutKey(state.eventCursors, sessionId),
				live: withoutKey(state.live, sessionId),
				queue: withoutKey(state.queue, sessionId),
				subagents: withoutKey(state.subagents, sessionId),
				inlineNotices: withoutKey(state.inlineNotices, sessionId),
				runErrors: withoutKey(state.runErrors, sessionId),
				runStates: withoutKey(state.runStates, sessionId),
				approvals: state.approvals.filter((card) => card.sessionId !== sessionId),
				questions: state.questions.filter((card) => card.sessionId !== sessionId),
			};
			return state.current?.meta.id === sessionId
				? { ...newTaskState(next, next.messageEdit !== undefined), ...resetHistory({ type: "new-task" }) }
				: next;
		}
		case "session-view": {
			if (state.current?.meta.id !== message.view.meta.id) return state;
			return {
				...state,
				current: message.view,
				live: { ...state.live, [message.view.meta.id]: message.view.live },
				sessions: upsertMeta(state.sessions, message.view.meta),
				runStates: {
					...state.runStates,
					[message.view.meta.id]: message.view.live.paused ? "paused" : message.view.running ? "running" : "idle",
				},
			};
		}
		case "session-activated": {
			// 删除当前会话后宿主会主动激活下一条；渲染层 current 还是已删除 id，
			// 不能走 session-view 的“只刷新当前会话”分支。
			return {
				...selectSession(state, message.view),
				draftGeneration: state.draftGeneration + 1,
				draftWorkspace: undefined,
				runStates: {
					...state.runStates,
					[message.view.meta.id]: message.view.live.paused ? "paused" : message.view.running ? "running" : "idle",
				},
				...pushHistory(state, { type: "session", sessionId: message.view.meta.id }),
			};
		}
		case "sessions-changed":
			return { ...state, sessionsVersion: state.sessionsVersion + 1 };
		case "workspace":
			return { ...state, workspaceVersion: state.workspaceVersion + 1 };
		case "inline-notice":
			return {
				...state,
				inlineNotices: appendInlineNotice(state.inlineNotices, message.sessionId, message.tone, message.text),
			};
		case "project":
			return state.project !== undefined &&
				workspaceRootsSetMatch(state.project.roots, message.project.roots, state.app?.platform ?? "win32")
				? updateWorkspace(state, message.project)
				: state;
		case "trust":
			return {
				...state,
				...(state.project === undefined ? {} : { project: { ...state.project, trust: message.trust } }),
			};
		case "queue": {
			const queued = message.items.length;
			return {
				...state,
				queue: { ...state.queue, [message.sessionId]: message.items },
				...(state.current?.meta.id === message.sessionId ? { current: { ...state.current, queued } } : {}),
			};
		}
		case "review": {
			const review: ReviewState = {
				runId: message.runId,
				state: message.state,
				...(message.report === undefined ? {} : { report: message.report }),
				...(message.error === undefined ? {} : { error: message.error }),
			};
			return { ...state, review };
		}
		case "window-state":
			return { ...state, windowMaximized: message.state.maximized };
		case "settings":
			return applySettingsSnapshot(state, message.settings);
		// stream / tool-output 由 store/live.ts 消费，不经过 reducer（见 App 的推送入口）
		default:
			return state;
	}
}

/** 追加导航记录；重复当前项不新增，已后退时丢弃前进分支。 */
function pushHistory(state: AppState, entry: HistoryEntry): Pick<AppState, "history" | "historyIndex"> {
	const current = state.history[state.historyIndex];
	if (current !== undefined && sameHistoryEntry(current, entry)) {
		return { history: state.history, historyIndex: state.historyIndex };
	}
	const history = [...state.history.slice(0, state.historyIndex + 1), entry];
	return { history, historyIndex: history.length - 1 };
}

/** 切换工作区或删除当前会话后，导航历史收敛为单条入口。 */
function resetHistory(entry: HistoryEntry): Pick<AppState, "history" | "historyIndex"> {
	return { history: [entry], historyIndex: 0 };
}

/** 会话被删除后从前进/后退历史移除该会话；当前索引按删除项位置收敛。 */
function pruneHistorySession(
	history: readonly HistoryEntry[],
	historyIndex: number,
	sessionId: string,
): Pick<AppState, "history" | "historyIndex"> {
	const removed = (entry: HistoryEntry): boolean => entry.type === "session" && entry.sessionId === sessionId;
	const removedBefore = history.slice(0, historyIndex).filter(removed).length;
	const next = history.filter((entry) => !removed(entry));
	if (next.length === history.length) return { history, historyIndex };
	if (next.length === 0) return { history: [{ type: "new-task" }], historyIndex: 0 };
	return { history: next, historyIndex: Math.min(Math.max(historyIndex - removedBefore, 0), next.length - 1) };
}

/** 首次发送创建会话后，把草稿入口替换为新会话，避免后退回到已清空的草稿。 */
function enterCreatedSession(state: AppState, sessionId: string): Pick<AppState, "history" | "historyIndex"> {
	const current = state.history[state.historyIndex];
	if (current?.type === "new-task") {
		const history = [...state.history.slice(0, state.historyIndex), { type: "session" as const, sessionId }];
		return { history, historyIndex: history.length - 1 };
	}
	return pushHistory(state, { type: "session", sessionId });
}

function sameHistoryEntry(left: HistoryEntry, right: HistoryEntry): boolean {
	if (left.type !== right.type) return false;
	return left.type === "new-task" || (right.type === "session" && left.sessionId === right.sessionId);
}

/**
 * 回到「新建任务」时重置视图状态。
 * @param preserveDraft true（用户主动点新建任务）保留已输入的草稿，切会话再回来不丢内容；
 *   false（当前会话被删除）用空草稿并从被删会话继承模型/强度。
 */
function newTaskState(state: AppState, preserveDraft: boolean): AppState {
	const eventCache = pruneEventCaches(state.events, state.eventCursors, undefined);
	if (!preserveDraft) {
		const seed = state.current === undefined ? {} : { model: state.current.model, effort: state.current.effort };
		return {
			...state,
			...eventCache,
			current: undefined,
			page: "chat",
			loadError: undefined,
			isNavigating: false,
			review: undefined,
			draft: createTaskDraft(seed),
			draftConfig: undefined,
			draftGeneration: state.draftGeneration + 1,
			draftRevision: 0,
			draftWorkspace: undefined,
		};
	}
	// 保留原普通草稿；从未显式选过的模型/强度才从当前会话补默认值。
	const draft = state.messageEdit?.previousDraft ?? state.draft;
	const inherited =
		state.current === undefined
			? {}
			: {
					...(draft.model === undefined ? { model: state.current.model } : {}),
					...(draft.effort === undefined ? { effort: state.current.effort } : {}),
				};
	return {
		...state,
		...eventCache,
		current: undefined,
		page: "chat",
		loadError: undefined,
		isNavigating: false,
		review: undefined,
		draft: { ...draft, ...inherited },
		messageEdit: undefined,
		draftGeneration: state.draftGeneration + 1,
		draftWorkspace: undefined,
	};
}

function restoreMessageDraft(state: AppState): AppState {
	if (state.messageEdit === undefined) return state;
	return {
		...state,
		draft: state.messageEdit.previousDraft,
		messageEdit: undefined,
		draftGeneration: state.draftGeneration + 1,
		draftRevision: 0,
	};
}

// 工作区信息与会话选择分离；配置推送不得覆盖用户正在编辑的新任务。
function updateWorkspace(state: AppState, project: ProjectSnapshot): AppState {
	const rootChanged =
		state.project === undefined ||
		!workspaceRootsSetMatch(state.project.roots, project.roots, state.app?.platform ?? "win32");
	// 并行模型下 per-session 状态（events/live/queue/runStates/approvals）跨工作区共存，
	// 根切换不再清空：审批卡与后台任务的实时流必须跨视图保留（events 按 seq 合并）。
	return {
		...state,
		project,
		models: project.models,
		app: appWithRecentProjects(state.app, project.recentProjects),
		...(rootChanged ? { workspaceVersion: state.workspaceVersion + 1 } : {}),
	};
}

function selectSession(state: AppState, view: SessionView): AppState {
	return {
		...restoreMessageDraft(state),
		...pruneEventCaches(state.events, state.eventCursors, view.meta.id),
		current: view,
		loadError: undefined,
		live: { ...state.live, [view.meta.id]: view.live },
		sessions: upsertMeta(state.sessions, view.meta),
	};
}

function appWithRecentProjects(
	app: AppSnapshot | undefined,
	projects: readonly RecentProject[],
): AppSnapshot | undefined {
	if (app === undefined) return undefined;
	const unchanged =
		app.recentProjects.length === projects.length &&
		projects.every((project, index) => {
			const previous = app.recentProjects[index];
			return (
				previous?.root === project.root &&
				previous.name === project.name &&
				previous.lastOpenedAt === project.lastOpenedAt
			);
		});
	return unchanged ? app : { ...app, recentProjects: projects };
}

function themeFromSettings(settings: SettingsSnapshot | undefined): ThemeChoice | undefined {
	return settings?.config.ui.theme;
}

/** 删除按会话索引的缓存项；键不存在时原样返回，避免无意义的新对象。 */
function withoutKey<T>(record: Readonly<Record<string, T>>, key: string): Record<string, T> {
	if (!(key in record)) return record as Record<string, T>;
	const { [key]: _removed, ...rest } = record;
	return rest;
}

/**
 * 切换视图时裁剪事件缓存：当前会话保留完整已加载历史，其余会话只保留最近一页且限制数量；
 * 切回旧会话时 hydrate 会重新读取快照并合并。
 */
function pruneEventCaches(
	events: Readonly<Record<string, readonly EventRecord[]>>,
	cursors: AppState["eventCursors"],
	activeSessionId: string | undefined,
): Pick<AppState, "events" | "eventCursors"> {
	const ids = Object.keys(events);
	if (ids.length === 0) return { events, eventCursors: cursors };
	const inactive = ids
		.filter((id) => id !== activeSessionId)
		.sort((left, right) => (cursors[right]?.lastSeq ?? 0) - (cursors[left]?.lastSeq ?? 0));
	const keep = new Set(inactive.slice(0, MAX_INACTIVE_SESSION_CACHES));
	if (activeSessionId !== undefined && activeSessionId in events) keep.add(activeSessionId);
	const nextEvents: Record<string, readonly EventRecord[]> = {};
	const nextCursors: Record<string, AppState["eventCursors"][string]> = {};
	for (const id of ids) {
		if (!keep.has(id)) continue;
		const list = events[id] ?? [];
		nextEvents[id] = id === activeSessionId ? list : list.slice(-MAX_INACTIVE_SESSION_EVENTS);
		const cursor = cursors[id];
		if (cursor !== undefined) nextCursors[id] = cursor;
	}
	if (activeSessionId !== undefined) {
		const activeCursor = cursors[activeSessionId];
		if (activeCursor !== undefined && nextCursors[activeSessionId] === undefined) {
			nextCursors[activeSessionId] = activeCursor;
		}
	}
	return { events: nextEvents, eventCursors: nextCursors };
}

function appendInlineNotice(
	notices: Readonly<Record<string, readonly InlineNotice[]>>,
	sessionId: string,
	tone: InlineNotice["tone"],
	text: string,
): Readonly<Record<string, readonly InlineNotice[]>> {
	const current = notices[sessionId] ?? [];
	return { ...notices, [sessionId]: [...current, { tone, text }].slice(-MAX_INLINE_NOTICES) };
}

/**
 * 提示的显示分区：错误（需要处理的操作失败）贴输入框的消息条，过程性警告留在对话流末尾；
 * 同一条提示只会出现在其中一处。
 */
export function partitionNotices(notices: readonly InlineNotice[]): {
	readonly errors: readonly InlineNotice[];
	readonly flow: readonly InlineNotice[];
} {
	return {
		errors: notices.filter((notice) => notice.tone === "error"),
		flow: notices.filter((notice) => notice.tone === "warn"),
	};
}

function upsertMeta(sessions: readonly SessionMeta[], meta: SessionMeta): readonly SessionMeta[] {
	const index = sessions.findIndex((entry) => entry.id === meta.id);
	if (index === -1) return [...sessions, meta];
	const next = [...sessions];
	next[index] = meta;
	return next;
}

function mergeEvents(existing: readonly EventRecord[], incoming: readonly EventRecord[]): readonly EventRecord[] {
	if (incoming.length === 0) return existing;
	// 实时推送是严格递增的尾部追加：直接拼接，避免每条事件都重建 Map 并全量排序。
	const lastSeq = existing.at(-1)?.seq ?? 0;
	let ordered = true;
	for (let index = 1; index < incoming.length; index += 1) {
		if (incoming[index]!.seq <= incoming[index - 1]!.seq) {
			ordered = false;
			break;
		}
	}
	if (ordered && incoming[0]!.seq > lastSeq) return [...existing, ...incoming];
	const bySeq = new Map<number, EventRecord>();
	for (const event of existing) bySeq.set(event.seq, event);
	for (const event of incoming) bySeq.set(event.seq, event);
	return [...bySeq.values()].sort((left, right) => left.seq - right.seq);
}

interface AppContextValue {
	readonly state: AppState;
	readonly dispatch: Dispatch<Action>;
}

const AppContext = createContext<AppContextValue | undefined>(undefined);

export function AppProvider({ children }: { readonly children: ReactNode }): JSX.Element {
	const [state, dispatch] = useReducer(reducer, initialState);
	return <AppContext.Provider value={{ state, dispatch }}>{children}</AppContext.Provider>;
}

export function useApp(): AppContextValue {
	const value = useContext(AppContext);
	if (value === undefined) throw new Error("useApp must be used inside AppProvider");
	return value;
}
