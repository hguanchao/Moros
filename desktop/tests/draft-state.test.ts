import { describe, expect, it } from "vitest";

import type { EventRecord } from "@moros/core";
import type { SessionMeta } from "@moros/core";

import type {
	AppSnapshot,
	PreparedImage,
	ProjectRef,
	ProjectSelection,
	ProjectSnapshot,
	SessionContext,
	SessionView,
} from "../src/shared/contract.ts";
import { initialState, reducer, type Action, type AppState } from "../src/store/state.tsx";

const PROJECT_REF: ProjectRef = { root: "C:/work/project", name: "Project" };
const TASK_ROOT = "C:/moros/tasks";
const TIMESTAMP = "2026-11-19T00:00:00.000Z";

const SESSION: SessionView = {
	meta: {
		id: "project-session",
		title: "Project session",
		projectRoot: PROJECT_REF.root,
		createdAt: TIMESTAMP,
		updatedAt: TIMESTAMP,
		mode: "standard",
		archived: false,
	},
	readOnly: false,
	running: false,
	model: { provider: "fixture", model: "configured-model" },
	effort: "off",
	approval: "ask",
	plan: false,
	spec: null,
	metrics: {
		contextUsed: 0,
		cacheHitRate: 0,
		inputTokens: 0,
		outputTokens: 0,
		cacheReadTokens: 0,
		cacheWriteTokens: 0,
	},
	live: { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} },
	queued: 0,
};
const TASK_META: SessionMeta = {
	...SESSION.meta,
	id: "task-session",
	title: "Task session",
	projectRoot: TASK_ROOT,
};
const PROJECT: ProjectSnapshot = {
	...PROJECT_REF,
	roots: [PROJECT_REF.root],
	target: { kind: "project", root: PROJECT_REF.root },
	recentProjects: [{ ...PROJECT_REF, lastOpenedAt: TIMESTAMP }],
	trust: { required: false, decision: null, files: [], skillDirectories: [] },
	models: { providers: [] },
	skills: [],
	mcp: [],
	warnings: [],
};
const TASK_WORKSPACE: ProjectSnapshot = {
	...PROJECT,
	root: TASK_ROOT,
	roots: [TASK_ROOT],
	name: "Tasks",
	target: { kind: "tasks" },
};
const CREATED_SESSION: SessionView = {
	...SESSION,
	meta: { ...TASK_META, id: "created-task" },
};
const CREATED_CONTEXT: SessionContext = {
	project: { ...TASK_WORKSPACE, session: CREATED_SESSION },
	session: CREATED_SESSION,
};
const APP: AppSnapshot = {
	version: "test",
	platform: "win32",
	taskRoot: TASK_ROOT,
	recentProjects: PROJECT.recentProjects,
	sidebarWidth: 280,
	panelWidth: 320,
	pinnedSessionIds: [],
	project: { ...PROJECT, session: SESSION },
};

function makeImage(id: string): PreparedImage {
	return { id, mediaType: "image/png", width: 1, height: 1, bytes: 1, dataUrl: "data:image/png;base64,AA==" };
}

function activeState(): AppState {
	const initialized = reducer(initialState, { type: "init", app: APP });
	return reducer(initialized, { type: "sessions", items: [SESSION.meta, TASK_META] });
}

function populatedDraft(state: AppState = activeState()): AppState {
	const task = reducer(state, { type: "new-task" });
	const withText = reducer(task, { type: "draft-text", text: "Unsent task" });
	return reducer(withText, {
		type: "draft-image-added",
		image: makeImage("sent-image"),
		generation: task.draftGeneration,
	});
}

describe("renderer startup readiness", () => {
	it("keeps the startup gate closed until init or error settles", () => {
		expect(initialState.ready).toBe(false);

		const initialized = reducer(initialState, { type: "init", app: APP });
		expect(initialized.ready).toBe(true);
		expect(initialized.settings).toBeUndefined();

		const failed = reducer(initialState, { type: "error", message: "startup failed" });
		expect(failed.ready).toBe(true);
		expect(failed.loadError).toBe("startup failed");
	});
});

describe("renderer task draft state", () => {
	it("init 没有会话时不保留旧 current", () => {
		const before = activeState();
		const next = reducer(before, { type: "init", app: { ...APP, project: PROJECT } });

		expect(before.current).toBe(SESSION);
		expect(next.current).toBeUndefined();
		expect(next.project).toBe(PROJECT);
		expect(next.ready).toBe(true);
	});

	it("init 打开没有会话的项目时，新建任务草稿自动关联该项目", () => {
		const next = reducer(initialState, { type: "init", app: { ...APP, project: PROJECT } });

		expect(next.current).toBeUndefined();
		expect(next.draft.project).toEqual(PROJECT_REF);
	});

	it("init 打开任务工作区时不把草稿关联成普通项目", () => {
		const next = reducer(initialState, { type: "init", app: { ...APP, project: TASK_WORKSPACE } });

		expect(next.current).toBeUndefined();
		expect(next.draft.project).toBeNull();
	});

	it("new-task 保留已输入的草稿内容与选项，不被会话值覆盖", () => {
		const before: AppState = {
			...activeState(),
			page: "settings",
			isNavigating: true,
			draft: {
				text: "Old input",
				images: [makeImage("old-image")],
				quotes: [],
				mentions: [],
				commands: [],
				project: PROJECT_REF,
				branch: "feature/old",
				model: { provider: "fixture", model: "chosen-model" },
				effort: "high",
				approval: "auto",
				plan: true,
			},
			draftRevision: 3,
			draftWorkspace: PROJECT.target,
		};
		const next = reducer(before, { type: "new-task" });

		// 草稿是用户显式编辑的状态，切回新建任务时原样保留（含审批/计划/模型）。
		expect(next.draft).toEqual(before.draft);
		expect(next).toMatchObject({
			current: undefined,
			page: "chat",
			isNavigating: false,
			draftGeneration: before.draftGeneration + 1,
			draftWorkspace: undefined,
		});
		expect(next.sessions).toBe(before.sessions);
		expect(next.project).toBe(before.project);
	});

	it("new-task 在草稿未显式选模型/强度时从当前会话补默认值", () => {
		const before: AppState = {
			...activeState(),
			draft: {
				text: "draft text",
				images: [],
				quotes: [],
				mentions: [],
				commands: [],
				project: null,
				branch: undefined,
				model: undefined,
				effort: undefined,
				approval: undefined,
				plan: false,
			},
		};
		const next = reducer(before, { type: "new-task" });
		expect(next.draft.text).toBe("draft text");
		expect(next.draft.model).toEqual(SESSION.model);
		expect(next.draft.effort).toBe(SESSION.effort);
		// 审批档位不从会话继承：草稿没选就保持未选，沿用工作区配置。
		expect(next.draft.approval).toBeUndefined();
		expect(next.draft.plan).toBe(false);
	});

	it("new-task 无上一会话时不携带模型与思考强度", () => {
		const before = { ...activeState(), current: undefined };
		const next = reducer(before, { type: "new-task" });
		expect(next.draft.model).toBeUndefined();
		expect(next.draft.effort).toBeUndefined();
	});

	it("会话恢复、进入草稿与创建任务时维护顶栏导航历史", () => {
		const restored = reducer(initialState, { type: "init", app: APP });
		expect(restored.history).toEqual([{ type: "session", sessionId: SESSION.meta.id }]);
		expect(restored.historyIndex).toBe(0);

		const task = reducer(restored, { type: "new-task" });
		expect(task.history).toEqual([{ type: "session", sessionId: SESSION.meta.id }, { type: "new-task" }]);
		expect(task.historyIndex).toBe(1);
		expect(reducer(task, { type: "new-task" })).toBe(task);

		const created = reducer(populatedDraft(), {
			type: "session-created",
			context: CREATED_CONTEXT,
			generation: populatedDraft().draftGeneration,
		});
		expect(created.history).toEqual([
			{ type: "session", sessionId: SESSION.meta.id },
			{ type: "session", sessionId: CREATED_CONTEXT.session.meta.id },
		]);
		expect(created.historyIndex).toBe(1);
	});

	it("后退后新增记录会丢弃前进分支，view-new-task 保留草稿", () => {
		const first = reducer(activeState(), { type: "new-task" });
		const extended = reducer(first, {
			type: "history-entry",
			entry: { type: "session", sessionId: "other-session" },
		});
		const back = reducer(extended, { type: "history-index", index: 1 });
		const branched = reducer(back, {
			type: "history-entry",
			entry: { type: "session", sessionId: "branch-session" },
		});
		expect(branched.history).toEqual([
			{ type: "session", sessionId: SESSION.meta.id },
			{ type: "new-task" },
			{ type: "session", sessionId: "branch-session" },
		]);
		expect(branched.historyIndex).toBe(2);

		const draft = populatedDraft();
		const viewed = reducer(draft, { type: "view-new-task" });
		expect(viewed.current).toBeUndefined();
		expect(viewed.draft).toBe(draft.draft);
		expect(viewed.draftGeneration).toBe(draft.draftGeneration);
	});

	it("切换项目重置历史，keepHistory 激活会话时保留", () => {
		const task = reducer(activeState(), { type: "new-task" });
		const kept = reducer(task, {
			type: "open-project",
			project: { ...PROJECT, session: SESSION },
			keepHistory: true,
		});
		expect(kept.history).toEqual(task.history);

		const reset = reducer(kept, { type: "open-project", project: PROJECT });
		expect(reset.history).toEqual([{ type: "new-task" }]);
		expect(reset.historyIndex).toBe(0);

		const cleared = reducer(activeState(), {
			type: "push",
			message: { type: "session-cleared", sessionId: SESSION.meta.id },
		});
		expect(cleared.history).toEqual([{ type: "new-task" }]);
	});

	it("打开没有会话的项目时，新建任务草稿自动关联该项目", () => {
		const opened = reducer(activeState(), { type: "open-project", project: PROJECT });
		expect(opened.current).toBeUndefined();
		expect(opened.draft.project).toEqual(PROJECT_REF);

		// tasks 工作区不作为普通项目展示，草稿保持未关联。
		const tasks = reducer(opened, { type: "open-project", project: TASK_WORKSPACE });
		expect(tasks.draft.project).toBeNull();

		// 有可恢复会话时直接激活会话，不往草稿写关联。
		const withSession = reducer(tasks, { type: "open-project", project: { ...PROJECT, session: SESSION } });
		expect(withSession.current?.meta.id).toBe(SESSION.meta.id);
		expect(withSession.draft.project).toBeNull();
	});

	it("new-task 已在草稿页时保留已选项目、分支和输入", () => {
		const draft = reducer(populatedDraft(), { type: "draft-branch", branch: "feature/current" });
		const before: AppState = {
			...draft,
			draft: { ...draft.draft, project: PROJECT_REF, branch: "feature/current" },
			page: "files",
		};
		const same = reducer(before, { type: "new-task" });
		const again = reducer(same, { type: "new-task" });

		expect(same.page).toBe("chat");
		expect(again).toBe(same);
		expect(again.draft).toEqual(before.draft);
		expect(again.draftGeneration).toBe(before.draftGeneration);
		expect(again.draftRevision).toBe(before.draftRevision);
	});

	it("分组新建任务关联明确项目或清空归属，保留已输入内容", () => {
		const draft = populatedDraft();
		const otherProject: ProjectRef = { root: "C:/work/other", name: "Other" };

		const associated = reducer(reducer(draft, { type: "new-task" }), {
			type: "draft-project",
			project: otherProject,
		});
		expect(associated.draft.project).toEqual(otherProject);
		expect(associated.draft.branch).toBeUndefined();
		expect(associated.draft.text).toBe(draft.draft.text);
		expect(associated.draft.images).toBe(draft.draft.images);
		expect(associated.draftRevision).toBe(draft.draftRevision);

		const cleared = reducer(reducer(associated, { type: "new-task" }), { type: "draft-project", project: null });
		expect(cleared.draft.project).toBeNull();
		expect(cleared.draft.text).toBe(draft.draft.text);
		expect(cleared.draft.images).toBe(draft.draft.images);
	});

	it("init 带入持久化的置顶 ID 并支持推送更新", () => {
		const before = activeState();
		const initialized = reducer(before, {
			type: "init",
			app: { ...APP, pinnedSessionIds: ["task-session"] },
		});
		expect(initialized.pinnedSessionIds).toEqual(["task-session"]);

		const updated = reducer(initialized, {
			type: "push",
			message: { type: "session-pins", ids: ["project-session", "task-session"] },
		});
		expect(updated.pinnedSessionIds).toEqual(["project-session", "task-session"]);
	});

	it("init 带入持久化的侧栏宽度，拖拽动作与推送均更新宽度", () => {
		const initialized = reducer(initialState, {
			type: "init",
			app: { ...APP, sidebarWidth: 320 },
		});
		expect(initialized.sidebarWidth).toBe(320);

		const dragged = reducer(initialized, { type: "sidebar-width", width: 300 });
		expect(dragged.sidebarWidth).toBe(300);

		const pushed = reducer(dragged, { type: "push", message: { type: "sidebar-width", width: 288 } });
		expect(pushed.sidebarWidth).toBe(288);
	});

	it("init 带入持久化的面板宽度，拖拽动作与推送均更新宽度", () => {
		const initialized = reducer(initialState, {
			type: "init",
			app: { ...APP, panelWidth: 400 },
		});
		expect(initialized.panelWidth).toBe(400);

		const dragged = reducer(initialized, { type: "panel-width", width: 380 });
		expect(dragged.panelWidth).toBe(380);

		const pushed = reducer(dragged, { type: "push", message: { type: "panel-width", width: 360 } });
		expect(pushed.panelWidth).toBe(360);
	});

	it("迟到的 init 和项目更新不覆盖已经进入的新草稿", () => {
		const before = reducer(populatedDraft(), {
			type: "draft-options",
			options: {
				model: { provider: "fixture", model: "chosen-model" },
				effort: "high",
				approval: "auto",
				plan: true,
			},
		});
		const initialized = reducer(before, { type: "init", app: APP });
		const project: ProjectSnapshot = { ...PROJECT, session: SESSION, warnings: ["Updated configuration"] };
		const updates: readonly Action[] = [
			{ type: "project", project },
			{ type: "push", message: { type: "project", project } },
		];

		for (const next of [initialized, ...updates.map((action) => reducer(initialized, action))]) {
			expect(next.current).toBeUndefined();
			expect(next.draft).toEqual(before.draft);
			expect(next.draftGeneration).toBe(before.draftGeneration);
			expect(next.draftRevision).toBe(before.draftRevision);
		}
	});

	it("选择或清除项目保留文字和附件，迟到的项目选择不重新关联", () => {
		const draft = populatedDraft();
		const before = reducer(draft, {
			type: "prepare-workspace",
			project: TASK_WORKSPACE,
			generation: draft.draftGeneration,
		});
		const selection: ProjectSelection = {
			project: PROJECT_REF,
			recentProjects: [{ ...PROJECT_REF, lastOpenedAt: "2026-11-19T01:00:00.000Z" }],
		};
		const selected = reducer(before, { type: "project-selected", selection, generation: before.draftGeneration });

		expect(selected.draft).toEqual({ ...before.draft, project: PROJECT_REF });
		expect(selected.draft.images).toBe(before.draft.images);
		expect(selected.draftRevision).toBe(before.draftRevision);
		expect(selected.draftWorkspace).toBeUndefined();
		expect(selected.app?.recentProjects).toBe(selection.recentProjects);
		// 显式清除关联才 dispatch null；目录对话框取消不产生 reducer action。
		const cleared = reducer(selected, { type: "draft-project", project: null });
		expect(cleared.draft).toEqual(before.draft);
		expect(cleared.draft.images).toBe(before.draft.images);
		expect(cleared.draftRevision).toBe(before.draftRevision);

		const stale = reducer(before, { type: "project-selected", selection, generation: before.draftGeneration - 1 });
		expect(stale.draft).toBe(before.draft);
		expect(stale.draftWorkspace).toBe(before.draftWorkspace);
		expect(stale.current).toBeUndefined();
	});

	it("prepared workspace 必须同时匹配草稿 target 和 generation", () => {
		const task = populatedDraft();
		const associated = reducer(task, { type: "draft-project", project: PROJECT_REF });
		const otherProject: ProjectSnapshot = {
			...PROJECT,
			root: "C:/work/other",
			target: { kind: "project", root: "C:/work/other" },
		};
		const rejected: readonly Action[] = [
			{ type: "prepare-workspace", project: PROJECT, generation: associated.draftGeneration - 1 },
			{ type: "prepare-workspace", project: TASK_WORKSPACE, generation: associated.draftGeneration },
			{ type: "prepare-workspace", project: otherProject, generation: associated.draftGeneration },
		];
		for (const action of rejected) expect(reducer(associated, action)).toBe(associated);

		const prepared = reducer(associated, {
			type: "prepare-workspace",
			project: PROJECT,
			generation: associated.draftGeneration,
		});
		expect(prepared.project).toBe(PROJECT);
		expect(prepared.draftWorkspace).toBe(PROJECT.target);
		expect(prepared.draft).toBe(associated.draft);
		expect(prepared.current).toBeUndefined();

		const internal = reducer(task, {
			type: "prepare-workspace",
			project: TASK_WORKSPACE,
			generation: task.draftGeneration,
		});
		expect(internal.project).toBe(TASK_WORKSPACE);
		expect(internal.draftWorkspace).toEqual({ kind: "tasks" });
		expect(internal.draft.project).toBeNull();
	});

	it("session-created 保留 generation 和 revision，让同版本 draft-sent 清理输入", () => {
		const draft = populatedDraft();
		const prepared = reducer(draft, {
			type: "prepare-workspace",
			project: TASK_WORKSPACE,
			generation: draft.draftGeneration,
		});
		const created = reducer(prepared, {
			type: "session-created",
			context: CREATED_CONTEXT,
			generation: draft.draftGeneration,
		});

		expect(created.current).toBe(CREATED_CONTEXT.session);
		expect(created.project).toBe(CREATED_CONTEXT.project);
		expect(created.draft).toBe(draft.draft);
		expect(created.draftGeneration).toBe(draft.draftGeneration);
		expect(created.draftRevision).toBe(draft.draftRevision);
		expect(created.draftWorkspace).toBeUndefined();
		const sent = reducer(created, {
			type: "draft-sent",
			generation: draft.draftGeneration,
			revision: draft.draftRevision,
			imageIds: ["sent-image"],
		});
		expect(sent.draft).toEqual({ ...draft.draft, text: "", images: [] });
		expect(sent.current).toBe(CREATED_CONTEXT.session);
		expect(sent.draftRevision).toBe(draft.draftRevision + 1);
	});

	it("迟到的 session-created 不激活已离开的任务", () => {
		const pending = populatedDraft();
		const replacement: AppState = {
			...pending,
			draft: { ...pending.draft, text: "", images: [] },
			draftGeneration: pending.draftGeneration + 1,
			draftRevision: 0,
		};
		const next = reducer(replacement, {
			type: "session-created",
			context: CREATED_CONTEXT,
			generation: pending.draftGeneration,
		});

		expect(next).toBe(replacement);
		expect(next.current).toBeUndefined();
	});

	it("draft-sent generation 不同，即使 revision 相同也不清除新任务", () => {
		const pending = populatedDraft();
		const replacement: AppState = {
			...pending,
			draft: {
				...pending.draft,
				text: "Replacement task",
				images: [...pending.draft.images, makeImage("new-image")],
			},
			draftGeneration: pending.draftGeneration + 1,
			draftRevision: pending.draftRevision,
		};
		expect(replacement.draftRevision).toBe(pending.draftRevision);

		const next = reducer(replacement, {
			type: "draft-sent",
			generation: pending.draftGeneration,
			revision: pending.draftRevision,
			imageIds: ["sent-image"],
		});
		expect(next).toBe(replacement);
	});

	it("draft-sent 遇到编辑版本变化保留新文字，仅移除已发送附件", () => {
		const pending = populatedDraft();
		const withText = reducer(pending, { type: "draft-text", text: "Edited while sending" });
		const edited = reducer(withText, {
			type: "draft-image-added",
			image: makeImage("new-image"),
			generation: pending.draftGeneration,
		});
		const next = reducer(edited, {
			type: "draft-sent",
			generation: pending.draftGeneration,
			revision: pending.draftRevision,
			imageIds: ["sent-image"],
		});

		expect(next.draft.text).toBe("Edited while sending");
		expect(next.draft.images).toEqual([makeImage("new-image")]);
		expect(next.draftRevision).toBe(edited.draftRevision + 1);
	});

	it("归档 metadata 更新列表和当前元数据，但不把新草稿重新选为会话", () => {
		const before = activeState();
		const meta: SessionMeta = { ...SESSION.meta, title: "Archived session", archived: true };
		const action: Action = { type: "push", message: { type: "session-updated", meta } };
		const updated = reducer(before, action);

		expect(updated.sessions).toEqual([meta, TASK_META]);
		expect(updated.current?.meta).toBe(meta);
		expect(updated.current?.live).toBe(SESSION.live);
		const draft = populatedDraft(before);
		const pushed = reducer(draft, action);
		expect(pushed.sessions).toEqual([meta, TASK_META]);
		expect(pushed.current).toBeUndefined();
		expect(pushed.draft).toBe(draft.draft);
		expect(pushed.draftGeneration).toBe(draft.draftGeneration);
	});

	it("session-cleared 删除最后一个当前会话后回到新任务并沿用其模型选择", () => {
		const before: AppState = {
			...activeState(),
			sessions: [SESSION.meta],
			draft: { ...initialState.draft, text: "Old input", images: [makeImage("old-image")], project: PROJECT_REF },
			draftRevision: 2,
			draftWorkspace: PROJECT.target,
		};
		const next = reducer(before, {
			type: "push",
			message: { type: "session-cleared", sessionId: SESSION.meta.id },
		});

		expect(next.sessions).toEqual([]);
		expect(next.current).toBeUndefined();
		// 新草稿清空输入，但沿用被删会话的模型与思考强度
		expect(next.draft).toEqual({ ...initialState.draft, model: SESSION.model, effort: SESSION.effort });
		expect(next.draftGeneration).toBe(before.draftGeneration + 1);
		expect(next.draftRevision).toBe(0);
		expect(next.draftWorkspace).toBeUndefined();
		expect(next.sessionsVersion).toBe(before.sessionsVersion + 1);
		expect(next.page).toBe("chat");
	});

	it("session-cleared 清理按会话索引的缓存并修剪导航历史", () => {
		const before: AppState = {
			...activeState(),
			sessions: [SESSION.meta, TASK_META],
			events: { [TASK_META.id]: [] },
			eventCursors: { [TASK_META.id]: { revisionSeq: 0, lastSeq: 3, hasOlder: false } },
			live: { [TASK_META.id]: SESSION.live },
			queue: { [TASK_META.id]: [] },
			subagents: { [TASK_META.id]: {} },
			inlineNotices: { [TASK_META.id]: [{ tone: "warn", text: "notice" }] },
			runStates: { [TASK_META.id]: "running" },
			approvals: [
				{
					id: "approval-1",
					sessionId: TASK_META.id,
					tool: "write",
					risk: "high",
					reason: "test",
					summary: "test",
					preview: "",
					requestedAt: TIMESTAMP,
				},
			],
			history: [
				{ type: "new-task" },
				{ type: "session", sessionId: TASK_META.id },
				{ type: "session", sessionId: SESSION.meta.id },
			],
			historyIndex: 2,
		};

		const next = reducer(before, {
			type: "push",
			message: { type: "session-cleared", sessionId: TASK_META.id },
		});

		expect(next.sessions.map((meta) => meta.id)).toEqual([SESSION.meta.id]);
		expect(next.events[TASK_META.id]).toBeUndefined();
		expect(next.eventCursors[TASK_META.id]).toBeUndefined();
		expect(next.live[TASK_META.id]).toBeUndefined();
		expect(next.queue[TASK_META.id]).toBeUndefined();
		expect(next.subagents[TASK_META.id]).toBeUndefined();
		expect(next.inlineNotices[TASK_META.id]).toBeUndefined();
		expect(next.runStates[TASK_META.id]).toBeUndefined();
		expect(next.approvals).toEqual([]);
		expect(next.history).toEqual([{ type: "new-task" }, { type: "session", sessionId: SESSION.meta.id }]);
		expect(next.historyIndex).toBe(1);
	});

	it("异步附件拒绝旧 generation 和重复 id，并限制为 8 张", () => {
		const previous = populatedDraft();
		const task: AppState = {
			...previous,
			draft: { ...previous.draft, text: "", images: [] },
			draftGeneration: previous.draftGeneration + 1,
			draftRevision: 0,
		};
		expect(
			reducer(task, {
				type: "draft-image-added",
				image: makeImage("late-image"),
				generation: previous.draftGeneration,
			}),
		).toBe(task);

		let filled = task;
		for (let index = 0; index < 8; index++) {
			filled = reducer(filled, {
				type: "draft-image-added",
				image: makeImage(`image-${index}`),
				generation: task.draftGeneration,
			});
		}
		expect(filled.draft.images).toHaveLength(8);
		expect(filled.draftRevision).toBe(8);
		expect(
			reducer(filled, { type: "draft-image-added", image: makeImage("image-0"), generation: task.draftGeneration }),
		).toBe(filled);

		const overflow = reducer(filled, {
			type: "draft-image-added",
			image: makeImage("ninth-image"),
			generation: task.draftGeneration,
		});
		expect(overflow.draft.images).toBe(filled.draft.images);
		expect(overflow.draftRevision).toBe(filled.draftRevision);
		// 超出图片上限时静默忽略，不再产生任何提示消息。
		expect(overflow).toBe(filled);
	});
});

describe("Composer 历史消息编辑", () => {
	const ordinary: AppState = {
		...activeState(),
		draft: {
			...initialState.draft,
			text: "Unsent task",
			images: [makeImage("ordinary")],
			quotes: [{ id: "quote", text: "Quoted text", display: "Quote" }],
			mentions: [{ id: "file", kind: "file", value: "readme.md", display: "readme.md" }],
			commands: [{ id: "command", value: "compact", display: "/compact" }],
			project: PROJECT_REF,
			branch: "dev",
			model: SESSION.model,
			effort: "off",
			approval: "ask",
			plan: true,
		},
	};
	const source = { sessionId: SESSION.meta.id, inputSeq: 4 };
	const start: Action = { type: "message-edit-start", source, generation: ordinary.draftGeneration };
	const loading = reducer(ordinary, start);
	const ready: Action = {
		type: "message-edit-ready",
		generation: loading.draftGeneration,
		text: "Historical message",
		images: [makeImage("historical")],
	};
	const cancel: Action = { type: "message-edit-cancel", generation: loading.draftGeneration };
	const edited = reducer(loading, ready);
	const sent: Action = { type: "message-edit-sent", generation: edited.draftGeneration };
	const readyWithQuote: Action = {
		type: "message-edit-ready",
		generation: loading.draftGeneration,
		text: "Historical message",
		images: [],
		quotes: [{ id: "quote-1", text: "货车司机", display: "引用：货车司机" }],
	};

	it("只回填目标文字和图片，取消恢复未发送草稿的全部内容", () => {
		expect(edited.current).toBe(ordinary.current);
		expect(edited.draft).toEqual({
			...initialState.draft,
			text: ready.text,
			images: ready.images,
			quotes: [],
			chipsFirst: true,
		});
		const restored = reducer(reducer(edited, { type: "draft-text", text: "Edited" }), cancel);
		expect(restored.messageEdit).toBeUndefined();
		expect(restored.current).toBe(ordinary.current);
		expect(restored.draft).toBe(ordinary.draft);
	});

	it("历史消息里的引用回填为 chip，并排在正文前", () => {
		const withQuote = reducer(loading, readyWithQuote);
		expect(withQuote.draft.quotes).toEqual([{ id: "quote-1", text: "货车司机", display: "引用：货车司机" }]);
		expect(withQuote.draft.chipsFirst).toBe(true);
		expect(withQuote.draft.text).toBe("Historical message");
	});

	it("图片读取期间取消后，不接收迟到的回填、图片或编辑器更新", () => {
		const restored = reducer(loading, cancel);
		expect(reducer(restored, ready)).toBe(restored);
		expect(
			reducer(restored, { type: "draft-image-added", image: makeImage("late"), generation: ready.generation }),
		).toBe(restored);
		expect(
			reducer(restored, {
				type: "draft-sync",
				generation: ready.generation,
				text: "late",
				quotes: [],
				mentions: [],
				commands: [],
			}),
		).toBe(restored);
		expect(reducer(restored, sent)).toBe(restored);
	});

	it("读图失败时恢复普通草稿并在原会话报错", () => {
		const restored = reducer(loading, { ...cancel, error: "Cannot read image" });
		expect(restored.messageEdit).toBeUndefined();
		expect(restored.draft).toBe(ordinary.draft);
		expect(restored.inlineNotices[source.sessionId]).toEqual([{ tone: "error", text: "Cannot read image" }]);
	});

	it("当前会话重发接收后恢复普通草稿，不改变导航或运行状态", () => {
		const running = reducer(edited, {
			type: "push",
			message: { type: "run", sessionId: source.sessionId, runId: "replacement-run", state: "running" },
		});
		const next = reducer(running, sent);
		expect(next.messageEdit).toBeUndefined();
		expect(next.draft).toBe(ordinary.draft);
		expect(next.current).toBe(running.current);
		expect(next.current?.meta.id).toBe(source.sessionId);
		expect(next.current?.running).toBe(true);
		expect(next.history).toBe(ordinary.history);
		expect(next.historyIndex).toBe(ordinary.historyIndex);
	});

	it.each<Action>([
		{ type: "new-task" },
		{ type: "view-new-task" },
		{ type: "open-project", project: { ...TASK_WORKSPACE, session: CREATED_SESSION }, keepHistory: true },
		{ type: "push", message: { type: "session-activated", view: CREATED_SESSION } },
	])("$type 离开历史消息时恢复普通草稿并拒绝过时的重发结果", (action) => {
		const next = reducer(edited, action);
		expect(next.messageEdit).toBeUndefined();
		expect(next.draft).toEqual(ordinary.draft);
		expect(reducer(next, sent)).toBe(next);
	});
});

describe("有效对话分页与实时替换", () => {
	const sessionId = SESSION.meta.id;
	const userInput = (seq: number, text: string, replacesInputSeq?: number): EventRecord => ({
		type: "user.input",
		seq,
		ts: TIMESTAMP,
		payload: { text, ...(replacesInputSeq === undefined ? {} : { replacesInputSeq }) },
	});
	const before = userInput(2, "earlier");
	const target = userInput(4, "original");
	const oldReply: EventRecord = {
		type: "llm.response",
		seq: 5,
		ts: TIMESTAMP,
		payload: { text: "old reply", toolCalls: [], usage: { inputTokens: 1, outputTokens: 1 }, stopReason: "stop" },
	};
	const later = userInput(7, "later");
	const revised = userInput(9, "revised", target.seq);
	const newInput = userInput(11, "following input");
	const olderPage: Action = {
		type: "events",
		sessionId,
		page: { events: [target, oldReply, later], revisionSeq: 0, lastSeq: later.seq },
	};
	const newPage: Action = {
		type: "events",
		sessionId,
		page: { events: [before, revised], revisionSeq: revised.seq, lastSeq: revised.seq },
	};
	const push = (state: AppState, event: EventRecord): AppState =>
		reducer(state, { type: "push", message: { type: "event", sessionId, event } });

	it("替换推送移除旧后缀，旧快照和迟到事件不会恢复它，新分页补回更早的前文", () => {
		const cached = reducer(activeState(), olderPage);
		const replaced = push(cached, revised);
		expect(replaced.events[sessionId]).toEqual([revised]);
		expect(reducer(replaced, olderPage)).toBe(replaced);
		expect(push(replaced, oldReply)).toBe(replaced);
		const next = reducer(push(replaced, newInput), newPage);
		expect(next.events[sessionId]).toEqual([before, revised, newInput]);
		expect(next.eventCursors[sessionId]).toEqual({ revisionSeq: revised.seq, lastSeq: newInput.seq, hasOlder: false });
	});

	it("events-older 把更早一页插到头部，并更新 hasOlder 标记", () => {
		const cached = reducer(activeState(), olderPage);
		const oldest = userInput(1, "oldest");
		const next = reducer(cached, {
			type: "events-older",
			sessionId,
			page: { events: [oldest, before], revisionSeq: 0, lastSeq: later.seq },
		});
		expect(next.events[sessionId]).toEqual([oldest, before, target, oldReply, later]);
		expect(next.eventCursors[sessionId]).toEqual({ revisionSeq: 0, lastSeq: later.seq, hasOlder: false });
	});

	it("重新载入未订阅时发生的替换，丢弃旧缓存并保留快照之后的实时消息", () => {
		const cached = push(reducer(activeState(), olderPage), newInput);
		const next = reducer(cached, newPage);
		expect(next.events[sessionId]).toEqual([before, revised, newInput]);
		expect(reducer(next, olderPage)).toBe(next);
	});

	it("切换会话裁剪非当前会话事件缓存，后台推送也只保留最近一页", () => {
		const events = Array.from({ length: 260 }, (_, index) => userInput(index + 1, `input-${index + 1}`));
		const loaded = reducer(activeState(), {
			type: "events",
			sessionId,
			page: { events, revisionSeq: 0, lastSeq: 260 },
		});
		expect(loaded.events[sessionId]).toHaveLength(260);
		const other: SessionView = {
			...SESSION,
			meta: { ...SESSION.meta, id: "other-session", title: "Other session" },
		};
		const switched = reducer(loaded, { type: "session", view: other });
		expect(switched.events["other-session"]).toBeUndefined();
		expect(switched.events[sessionId]).toHaveLength(200);
		expect(switched.events[sessionId]?.[0]?.seq).toBe(61);
		const background = push(switched, userInput(261, "background"));
		expect(background.events[sessionId]).toHaveLength(200);
		expect(background.events[sessionId]?.[0]?.seq).toBe(62);
		expect(background.events[sessionId]?.at(-1)?.seq).toBe(261);
	});
});

describe("draft-quote 引用消息 chip", () => {
	it("加入引用 chip 并递增 revision，不动正文", () => {
		const base = reducer(reducer(activeState(), { type: "new-task" }), { type: "draft-text", text: "问题：" });
		const added = reducer(base, {
			type: "draft-quote-added",
			quote: { id: "q1", text: "引用原文", display: "引用：引用原文" },
		});

		expect(added.draft.quotes).toEqual([{ id: "q1", text: "引用原文", display: "引用：引用原文" }]);
		expect(added.draft.text).toBe("问题：");
		expect(added.draftRevision).toBe(base.draftRevision + 1);
	});

	it("移除引用 chip", () => {
		const added = reducer(reducer(activeState(), { type: "new-task" }), {
			type: "draft-quote-added",
			quote: { id: "q1", text: "引用原文", display: "引用：引用原文" },
		});
		const removed = reducer(added, { type: "draft-quote-removed", id: "q1" });
		expect(removed.draft.quotes).toEqual([]);
		expect(removed.draftRevision).toBe(added.draftRevision + 1);
	});

	it("空文本不产生变化", () => {
		const base = reducer(activeState(), { type: "new-task" });
		expect(reducer(base, { type: "draft-quote-added", quote: { id: "q1", text: "   ", display: "引用：   " } })).toBe(
			base,
		);
	});

	it("发送后清空引用 chip", () => {
		const added = reducer(reducer(activeState(), { type: "new-task" }), {
			type: "draft-quote-added",
			quote: { id: "q1", text: "引用原文", display: "引用：引用原文" },
		});
		const sent = reducer(added, {
			type: "draft-sent",
			generation: added.draftGeneration,
			revision: added.draftRevision,
			imageIds: [],
		});
		expect(sent.draft.quotes).toEqual([]);
	});
});
describe("draft-mention 文件/技能引用 chip", () => {
	it("加入 mention chip 并递增 revision，不动正文", () => {
		const base = reducer(activeState(), { type: "new-task" });
		const added = reducer(base, {
			type: "draft-mention-added",
			mention: { id: "m1", kind: "file", value: "src/a.ts", display: "@src/a.ts" },
		});
		expect(added.draft.mentions).toEqual([{ id: "m1", kind: "file", value: "src/a.ts", display: "@src/a.ts" }]);
		expect(added.draft.text).toBe("");
		expect(added.draftRevision).toBe(base.draftRevision + 1);
	});

	it("移除 mention chip", () => {
		const added = reducer(reducer(activeState(), { type: "new-task" }), {
			type: "draft-mention-added",
			mention: { id: "m1", kind: "skill", value: "deploy", display: "$deploy" },
		});
		const removed = reducer(added, { type: "draft-mention-removed", id: "m1" });
		expect(removed.draft.mentions).toEqual([]);
	});

	it("发送后清空 mention chip", () => {
		const added = reducer(reducer(activeState(), { type: "new-task" }), {
			type: "draft-mention-added",
			mention: { id: "m1", kind: "file", value: "a.ts", display: "@a.ts" },
		});
		const sent = reducer(added, {
			type: "draft-sent",
			generation: added.draftGeneration,
			revision: added.draftRevision,
			imageIds: [],
		});
		expect(sent.draft.mentions).toEqual([]);
	});

	it("draft-chips-clear 清空全部 chip", () => {
		let state = reducer(activeState(), { type: "new-task" });
		state = reducer(state, { type: "draft-quote-added", quote: { id: "q", text: "原文", display: "引用：原文" } });
		state = reducer(state, {
			type: "draft-mention-added",
			mention: { id: "m", kind: "file", value: "a.ts", display: "@a.ts" },
		});
		const cleared = reducer(state, { type: "draft-chips-clear" });
		expect(cleared.draft.quotes).toEqual([]);
		expect(cleared.draft.mentions).toEqual([]);
	});
});

describe("session-view 运行状态", () => {
	it("暂停中的会话在视图刷新后仍保持 paused", () => {
		const paused: SessionView = {
			...SESSION,
			running: true,
			live: { ...SESSION.live, running: true, paused: true },
		};
		const state = reducer(activeState(), {
			type: "push",
			message: { type: "session-view", view: paused },
		});
		expect(state.runStates[SESSION.meta.id]).toBe("paused");
	});

	it("session-activated 无视旧 current 直接切换并保留暂停态", () => {
		const activated: SessionView = {
			...SESSION,
			meta: { ...SESSION.meta, id: "activated-session" },
			running: true,
			live: { ...SESSION.live, running: true, paused: true },
		};
		const state = reducer(activeState(), {
			type: "push",
			message: { type: "session-activated", view: activated },
		});
		expect(state.current?.meta.id).toBe("activated-session");
		expect(state.runStates["activated-session"]).toBe("paused");
		expect(state.history.at(-1)).toEqual({ type: "session", sessionId: "activated-session" });
	});
});

describe("右侧面板定位请求", () => {
	it("page action 写入 focus，focus-consumed 清空", () => {
		const focus = { kind: "file" as const, path: "src/report.md" };
		const withFocus = reducer(initialState, { type: "page", page: "files", focus });
		expect(withFocus.page).toBe("files");
		expect(withFocus.pendingFocus).toEqual(focus);

		const consumed = reducer(withFocus, { type: "focus-consumed" });
		expect(consumed.pendingFocus).toBeUndefined();
	});

	it("不带 focus 的 page action 会清掉旧请求", () => {
		const withFocus = reducer(initialState, {
			type: "page",
			page: "changes",
			focus: { kind: "git", group: "staged", path: "src/app.ts" },
		});
		const moved = reducer(withFocus, { type: "page", page: "chat" });
		expect(moved.pendingFocus).toBeUndefined();
	});
});
