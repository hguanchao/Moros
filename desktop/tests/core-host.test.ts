import { access, mkdir, mkdtemp, readFile, readdir, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import type { BrowserWindow, IpcMainInvokeEvent } from "electron";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { Core, SessionBusyError, type Session } from "@moros/core";
import { DesktopHost } from "../src/main/core-host.ts";
import { registerIpc } from "../src/main/ipc.ts";
import { DesktopStore } from "../src/main/store.ts";
import {
	DEFAULT_PANEL_WIDTH,
	DEFAULT_SIDEBAR_WIDTH,
	IPC,
	MIN_PANEL_WIDTH,
	MIN_SIDEBAR_WIDTH,
	type DesktopBridge,
	type PushMessage,
	type RpcResult,
	type SessionCreateInput,
	type WorkspaceTarget,
} from "../src/shared/contract.ts";

type IpcHandler = (event: IpcMainInvokeEvent, ...args: unknown[]) => Promise<RpcResult<unknown>>;

const electronMock = vi.hoisted(() => {
	const handlers = new Map<string, IpcHandler>();
	return {
		handlers,
		showOpenDialog: vi.fn(),
		showSaveDialog: vi.fn(),
		invoke: vi.fn(),
		expose: vi.fn(),
		openPath: vi.fn(),
		writeText: vi.fn(),
		handle: vi.fn((channel: string, handler: IpcHandler) => handlers.set(channel, handler)),
	};
});

vi.mock("electron", () => ({
	dialog: { showOpenDialog: electronMock.showOpenDialog, showSaveDialog: electronMock.showSaveDialog },
	Notification: { isSupported: () => false },
	shell: { beep: vi.fn(), openExternal: vi.fn(), openPath: electronMock.openPath },
	clipboard: { writeText: electronMock.writeText },
	ipcMain: { handle: electronMock.handle },
	contextBridge: { exposeInMainWorld: electronMock.expose },
	ipcRenderer: { invoke: electronMock.invoke, on: vi.fn(), removeListener: vi.fn() },
}));

interface HostFixture {
	readonly directory: string;
	readonly homeDir: string;
	readonly userDataDir: string;
	readonly documentsDir: string;
	readonly core: Core;
}

const directories: string[] = [];
const hosts: DesktopHost[] = [];
const cores: Core[] = [];
const IMAGE_BYTES = Buffer.from("R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==", "base64");
const RUN_RESULT: Awaited<ReturnType<Core["runSession"]>> = { messages: [], turns: 1, paused: false };

async function fixture(): Promise<HostFixture> {
	const directory = await mkdtemp(join(tmpdir(), "moros-desktop-host-"));
	directories.push(directory);
	const homeDir = join(directory, "home");
	const userDataDir = join(directory, "desktop");
	const documentsDir = join(directory, "documents");
	await mkdir(homeDir);
	await mkdir(userDataDir);
	await mkdir(documentsDir);
	let timestamp = Date.UTC(2020, 0, 1);
	const core = new Core({ homeDir, now: () => new Date((timestamp += 1_000)) });
	cores.push(core);
	return { directory, homeDir, userDataDir, documentsDir, core };
}

async function openHost(input: HostFixture): Promise<{ host: DesktopHost; messages: PushMessage[] }> {
	const messages: PushMessage[] = [];
	const host = await DesktopHost.create({
		userDataDir: input.userDataDir,
		documentsDir: input.documentsDir,
		homeDir: input.homeDir,
		getWindow: () => undefined,
		push: (message) => messages.push(message),
	});
	hosts.push(host);
	return { host, messages };
}

async function projectDirectory(input: HostFixture, name: string): Promise<string> {
	const directory = join(input.directory, name);
	await mkdir(directory);
	return realpath(directory);
}

async function savedSession(core: Core, root: string, title: string): Promise<Session> {
	const session = await core.createSession(root, { title });
	await session.append({ type: "user.input", payload: { text: title } });
	return session;
}

function ipcClient(host: DesktopHost): {
	request: (channel: string, ...args: unknown[]) => Promise<RpcResult<unknown>>;
	event: IpcMainInvokeEvent;
} {
	// 仅模拟发送方校验所需的 Electron 表面，不启动窗口或 Electron 进程。
	const mainFrame = {};
	const webContents = { id: 7, mainFrame };
	const window = { webContents, isDestroyed: () => false } as unknown as BrowserWindow;
	const event = { sender: webContents, senderFrame: mainFrame } as unknown as IpcMainInvokeEvent;
	registerIpc(host, () => window);
	return {
		event,
		request: (channel, ...args) => {
			const handler = electronMock.handlers.get(channel);
			if (handler === undefined) throw new Error(`Missing IPC handler: ${channel}`);
			return handler(event, ...args);
		},
	};
}

beforeEach(() => {
	electronMock.handlers.clear();
	electronMock.handle.mockClear();
	electronMock.showOpenDialog.mockReset().mockResolvedValue({ canceled: true, filePaths: [] });
	electronMock.showSaveDialog.mockReset().mockResolvedValue({ canceled: true });
	electronMock.invoke.mockReset().mockResolvedValue({ ok: true, value: null });
	electronMock.expose.mockClear();
	electronMock.openPath.mockReset().mockResolvedValue("");
	electronMock.writeText.mockReset();
});

afterEach(async () => {
	await Promise.all(hosts.splice(0).map((host) => host.dispose()));
	await Promise.all(cores.splice(0).map((core) => core.dispose()));
	vi.restoreAllMocks();
	await Promise.all(directories.splice(0).map((directory) => rm(directory, { recursive: true, force: true })));
});

describe("DesktopHost initialization", () => {
	it("首次无历史默认 tasks，无会话且不弹 picker，settings/models 可读取", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const create = vi.spyOn(Core.prototype, "createSession");
		const snapshot = await host.initialize();

		expect(snapshot.taskRoot).toBe(await realpath(join(input.documentsDir, "Moros")));
		expect(snapshot.project).toMatchObject({ root: snapshot.taskRoot, target: { kind: "tasks" }, recentProjects: [] });
		expect(snapshot.project?.session).toBeUndefined();
		expect(snapshot.recentProjects).toEqual([]);
		expect(electronMock.showOpenDialog).not.toHaveBeenCalled();
		expect(create).not.toHaveBeenCalled();
		expect((await host.settings()).config.approval).toBe("ask");
		expect(await host.models()).toEqual({ providers: [] });
		expect((await host.configSummary()).providers).toEqual([]);
		expect(await input.core.listSessions()).toEqual([]);
		await expect(access(join(snapshot.taskRoot, ".moros"))).rejects.toMatchObject({ code: "ENOENT" });
	});

	it("有最近项目与可恢复会话时，启动仍回落 tasks 新建任务页，不恢复旧会话", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		const older = await savedSession(input.core, root, "older");
		await savedSession(input.core, root, "newer");
		await older.append({ type: "user.input", payload: { text: "most recent activity" } });
		await (await DesktopStore.open(input.userDataDir)).rememberProject(root);
		const { host } = await openHost(input);
		const create = vi.spyOn(Core.prototype, "createSession");

		const snapshot = await host.initialize();

		expect(snapshot.project?.target).toEqual({ kind: "tasks" });
		expect(snapshot.project?.root).toBe(snapshot.taskRoot);
		expect(snapshot.project?.session).toBeUndefined();
		// 最近项目仍保留在侧栏列表，只是启动时不被打开。
		expect(snapshot.recentProjects.map((project) => project.root)).toEqual([root]);
		expect(create).not.toHaveBeenCalled();
		expect(electronMock.showOpenDialog).not.toHaveBeenCalled();
		// 旧会话未被激活，仍可被其他窗口正常加锁。
		await input.core.acquireSessionLease(older);
		await input.core.releaseSessionLease(older.meta.id);
	});

	it.each([false, true])("最近项目会话归档状态=%s 不影响启动回落 tasks", async (hasArchived) => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		if (hasArchived) {
			const session = await savedSession(input.core, root, "archived");
			await input.core.archiveSession(session, true);
		}
		await (await DesktopStore.open(input.userDataDir)).rememberProject(root);
		const { host } = await openHost(input);
		const create = vi.spyOn(Core.prototype, "createSession");

		const snapshot = await host.initialize();

		expect(snapshot.project?.target).toEqual({ kind: "tasks" });
		expect(snapshot.project?.root).toBe(snapshot.taskRoot);
		expect(snapshot.project?.session).toBeUndefined();
		expect(snapshot.recentProjects.map((project) => project.root)).toEqual([root]);
		expect(create).not.toHaveBeenCalled();
	});

	it("显式打开项目时恢复快照失败，视图退回 tasks；Core 复用不销毁、租约不占", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		const session = await savedSession(input.core, root, "saved");
		const { host } = await openHost(input);
		const initial = await host.initialize();
		vi.spyOn(Core.prototype, "getSessionMetrics").mockRejectedValueOnce(new Error("metrics unavailable"));
		const dispose = vi.spyOn(Core.prototype, "dispose");

		await expect(host.openProject(root)).rejects.toThrow("metrics unavailable");

		// Core 全程复用（并行模型下后台任务不因打开失败被销毁），视图退回 tasks。
		expect(dispose).not.toHaveBeenCalled();
		expect(host.workspaceRoot()).toBe(initial.taskRoot);
		// 失败的激活没有占住会话租约，仍可被其他窗口加锁。
		await input.core.acquireSessionLease(session);
		await input.core.releaseSessionLease(session.meta.id);
	});

	it("跨项目激活失败时恢复原工作区与原会话，并释放失败会话租约", async () => {
		const input = await fixture();
		const rootA = await projectDirectory(input, "project-a");
		const rootB = await projectDirectory(input, "project-b");
		const sessionA = await savedSession(input.core, rootA, "alpha");
		const sessionB = await savedSession(input.core, rootB, "beta");
		const { host, messages } = await openHost(input);
		await host.initialize();
		const opened = await host.openProject(rootA);
		expect(opened.session?.meta.id).toBe(sessionA.meta.id);

		vi.spyOn(Core.prototype, "getSessionMetrics").mockRejectedValueOnce(new Error("metrics unavailable"));
		await expect(host.openProject(rootB)).rejects.toThrow("metrics unavailable");

		expect(host.workspaceRoot()).toBe(rootA);
		expect(host.liveState().sessionId).toBe(sessionA.meta.id);
		const views = messages.filter((message) => message.type === "session-view");
		expect(views.at(-1)).toMatchObject({ view: { meta: { id: sessionA.meta.id } } });
		// 失败会话的租约已释放，其他窗口仍能加锁。
		const leased = await input.core.openSession(sessionB.meta.id);
		await input.core.acquireSessionLease(leased);
		await input.core.releaseSessionLease(sessionB.meta.id);
	});

	it("最近目录已不存在时安全回到 tasks，不弹 picker", async () => {
		const input = await fixture();
		await (await DesktopStore.open(input.userDataDir)).rememberProject(join(input.directory, "missing"));
		const { host } = await openHost(input);

		const snapshot = await host.initialize();

		expect(snapshot.project?.target).toEqual({ kind: "tasks" });
		expect(snapshot.project?.session).toBeUndefined();
		expect(electronMock.showOpenDialog).not.toHaveBeenCalled();
	});

	it("历史任务根从最近项目排除，启动仍保持空 tasks 草稿", async () => {
		const input = await fixture();
		const { host: first } = await openHost(input);
		const firstSnapshot = await first.initialize();
		await first.dispose();
		await savedSession(input.core, firstSnapshot.taskRoot, "task history");
		await (await DesktopStore.open(input.userDataDir)).rememberProject(firstSnapshot.taskRoot);
		const { host } = await openHost(input);

		const snapshot = await host.initialize();

		expect(snapshot.recentProjects).toEqual([]);
		expect(snapshot.project?.recentProjects).toEqual([]);
		expect(snapshot.project?.session).toBeUndefined();
		expect((await host.listSessions({ target: { kind: "tasks" } })).items).toHaveLength(1);
	});

	it("默认任务目录为文件时创建宿主失败，不回退其他根", async () => {
		const input = await fixture();
		const path = join(input.documentsDir, "Moros");
		await writeFile(path, "keep me");

		await expect(openHost(input)).rejects.toMatchObject({ code: "task-workspace-error" });
		expect(await readFile(path, "utf8")).toBe("keep me");
		expect(await input.core.listSessions()).toEqual([]);
	});
});

describe("DesktopHost project selection", () => {
	it("设置读取先于 appState 建立 Core 时，initialize 仍会创建默认任务工作区", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		expect(await host.userInstructions()).toMatchObject({ content: "", oversized: false });
		const snapshot = await host.initialize();

		expect(snapshot.project?.target).toEqual({ kind: "tasks" });
		expect(snapshot.project?.root).toBe(snapshot.taskRoot);
	});

	it("选择仅登记项目；刷新 appState 也不会打开选择目标或恢复其历史", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "selected");
		await savedSession(input.core, root, "existing history");
		const { host } = await openHost(input);
		const before = await host.initialize();
		const open = vi.spyOn(Core.prototype, "openSession");
		const lease = vi.spyOn(Core.prototype, "acquireSessionLease");
		electronMock.showOpenDialog.mockResolvedValueOnce({ canceled: false, filePaths: [root] });

		const selection = await host.selectProjectDialog();
		const after = await host.initialize();

		expect(selection?.project).toEqual({ root, name: "selected" });
		expect(selection?.recentProjects.map((project) => project.root)).toEqual([root]);
		expect(after.project?.root).toBe(before.taskRoot);
		expect(after.project?.session).toBeUndefined();
		expect(open).not.toHaveBeenCalled();
		expect(lease).not.toHaveBeenCalled();
	});

	it("所有项目 picker 取消都返回 null 且不改变工作区/最近项目/目录", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const before = await host.initialize();

		expect(await host.selectProjectDialog()).toBeNull();
		expect(await host.createProjectDialog("not-created")).toBeNull();
		expect(await host.openProjectDialog()).toBeNull();
		expect(await host.initialize()).toEqual(before);
		await expect(access(join(input.directory, "not-created"))).rejects.toMatchObject({ code: "ENOENT" });
	});

	it("创建项目真实新建空文件夹，不 init Git、不打开 Core", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const before = await host.initialize();
		const create = vi.spyOn(Core.prototype, "createSession");
		electronMock.showOpenDialog.mockResolvedValueOnce({ canceled: false, filePaths: [input.directory] });

		const selection = await host.createProjectDialog("new-project");

		const root = await realpath(join(input.directory, "new-project"));
		expect(selection?.project).toEqual({ root, name: "new-project" });
		expect(await readdir(root)).toEqual([]);
		expect((await host.initialize()).project?.root).toBe(before.taskRoot);
		expect(create).not.toHaveBeenCalled();
	});

	it("非法名称不弹对话框；创建冲突不覆盖、不登记或切工作区", async () => {
		const input = await fixture();
		const existing = await projectDirectory(input, "existing");
		await writeFile(join(existing, "marker.txt"), "keep me");
		const { host } = await openHost(input);
		const before = await host.initialize();

		await expect(host.createProjectDialog("../outside")).rejects.toMatchObject({ code: "invalid-project-name" });
		expect(electronMock.showOpenDialog).not.toHaveBeenCalled();
		electronMock.showOpenDialog.mockResolvedValueOnce({ canceled: false, filePaths: [input.directory] });
		await expect(host.createProjectDialog("existing")).rejects.toMatchObject({ code: "project-exists" });
		expect(await readFile(join(existing, "marker.txt"), "utf8")).toBe("keep me");
		expect(await host.initialize()).toEqual(before);
	});

	it("picker 和显式 project target 都不能把内部任务根当作普通项目", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const before = await host.initialize();
		electronMock.showOpenDialog.mockResolvedValueOnce({ canceled: false, filePaths: [before.taskRoot] });

		await expect(host.selectProjectDialog()).rejects.toMatchObject({ code: "invalid-project" });
		await expect(host.prepareWorkspace({ kind: "project", root: before.taskRoot })).rejects.toMatchObject({
			code: "invalid-project",
		});
		expect(await host.initialize()).toEqual(before);
	});
});

describe("DesktopHost explicit session ownership", () => {
	it("tasks 创建/查询不污染 recent；按 target 查询不切已有 Core/租约", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		const saved = await savedSession(input.core, root, "project history");
		const { host } = await openHost(input);
		const initial = await host.initialize();
		const task = await host.createSession({ target: { kind: "tasks" } });
		await host.renameSession(task.session.meta.id, "saved task");
		expect(task.project.root).toBe(initial.taskRoot);
		expect(task.project.target).toEqual({ kind: "tasks" });
		expect((await host.initialize()).recentProjects).toEqual([]);

		const prepared = await host.prepareWorkspace({ kind: "project", root });
		expect(prepared.session).toBeUndefined();
		const project = await host.activateSession(saved.meta.id);
		const lease = vi.spyOn(Core.prototype, "acquireSessionLease");
		const open = vi.spyOn(Core.prototype, "openSession");
		const tasks = await host.listSessions({ target: { kind: "tasks" } });
		const current = await host.listSessions({});

		expect(tasks.items.map((session) => session.id)).toEqual([task.session.meta.id]);
		expect(current.items.map((session) => session.id)).toEqual([saved.meta.id]);
		expect((await host.projectSnapshot()).session?.meta.id).toBe(project.session.meta.id);
		expect(host.workspaceRoot()).toBe(root);
		expect(lease).not.toHaveBeenCalled();
		expect(open).not.toHaveBeenCalled();
		expect((await host.initialize()).recentProjects.map((project) => project.root)).toEqual([root]);
		expect((await DesktopStore.open(input.userDataDir)).recentProjects().map((project) => project.root)).toEqual([
			root,
		]);
		await input.core.acquireSessionLease(await input.core.openSession(task.session.meta.id));
		await input.core.releaseSessionLease(task.session.meta.id);
		await expect(input.core.acquireSessionLease(saved)).rejects.toBeInstanceOf(SessionBusyError);
	});

	it("明确 target 创建在新项目而非旧项目，并释放旧根租约", async () => {
		const input = await fixture();
		const firstRoot = await projectDirectory(input, "first");
		const secondRoot = await projectDirectory(input, "second");
		const { host } = await openHost(input);
		await host.initialize();
		const first = await host.createSession({ target: { kind: "project", root: firstRoot } });
		await host.renameSession(first.session.meta.id, "keep first");

		const second = await host.createSession({ target: { kind: "project", root: secondRoot } });

		expect(second.project.target).toEqual({ kind: "project", root: secondRoot });
		expect(second.session.meta.projectRoot).toBe(secondRoot);
		expect(second.project.session).toEqual(second.session);
		expect((await input.core.listSessions(firstRoot)).map((session) => session.id)).toEqual([first.session.meta.id]);
		expect((await input.core.listSessions(secondRoot)).map((session) => session.id)).toEqual([second.session.meta.id]);
		await input.core.acquireSessionLease(await input.core.openSession(first.session.meta.id));
		await input.core.releaseSessionLease(first.session.meta.id);
	});

	it("通用分叉仍支持指定截止事件并保留原会话", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const initial = await host.initialize();
		const source = await input.core.createSession(initial.taskRoot, { title: "source" });
		const first = await source.append({ type: "user.input", payload: { text: "earlier" } });
		const edited = await source.append({ type: "user.input", payload: { text: "original" } });
		await source.append({ type: "error", payload: { kind: "llm", message: "later reply", recoverable: true } });
		await host.activateSession(source.meta.id);

		const forked = await host.forkSession(source.meta.id, edited.seq - 1);
		const { events: sourceEvents } = await host.eventsPage(source.meta.id);
		const { events: forkEvents } = await host.eventsPage(forked.meta.id);

		expect(forked.meta.forkedFrom).toBe(source.meta.id);
		expect(sourceEvents.filter((event) => event.type === "user.input").map((event) => event.payload.text)).toEqual([
			"earlier",
			"original",
		]);
		expect(forkEvents.filter((event) => event.type === "user.input").map((event) => event.payload.text)).toEqual([
			"earlier",
		]);
		expect(first.seq).toBe(2);
		expect((await host.projectSnapshot()).session?.meta.id).toBe(forked.meta.id);
	});

	it("分叉期间发起的会话切换不会被分叉激活覆盖", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const { taskRoot } = await host.initialize();
		const source = await savedSession(input.core, taskRoot, "source");
		const next = await savedSession(input.core, taskRoot, "next");
		await host.activateSession(source.meta.id);

		const [forked] = await Promise.all([host.forkSession(source.meta.id), host.activateSession(next.meta.id)]);

		expect(forked.meta.forkedFrom).toBe(source.meta.id);
		expect((await host.projectSnapshot()).session?.meta.id).toBe(next.meta.id);
	});

	it("跨 tasks/project 激活返回正确上下文，其他会话操作仍拒绝跨根及防串消息", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		const { host } = await openHost(input);
		const initial = await host.initialize();
		const task = await host.createSession({ target: { kind: "tasks" } });
		await host.renameSession(task.session.meta.id, "keep task");
		const project = await host.createSession({ target: { kind: "project", root } });
		await host.renameSession(project.session.meta.id, "keep project");

		await expect(host.replaySession(task.session.meta.id)).rejects.toThrow("belongs to another project");
		await expect(host.renameSession(task.session.meta.id, "wrong root")).rejects.toThrow("belongs to another project");
		const rejected = await host.deleteSessions([task.session.meta.id]);
		expect(rejected.deleted).toEqual([]);
		expect(rejected.failed).toHaveLength(1);
		const activated = await host.activateSession(task.session.meta.id);

		expect(activated.project.root).toBe(initial.taskRoot);
		expect(activated.project.target).toEqual({ kind: "tasks" });
		expect(activated.session.meta.id).toBe(task.session.meta.id);
		expect(activated.project.session).toEqual(activated.session);
		await expect(host.eventsPage(project.session.meta.id)).rejects.toThrow("belongs to another project");
		await expect(host.send({ sessionId: project.session.meta.id, text: "stale" })).rejects.toThrow(
			"active session changed",
		);
		const back = await host.activateSession(project.session.meta.id);
		expect(back.project.target).toEqual({ kind: "project", root });
		expect(back.session.meta.id).toBe(project.session.meta.id);
	});

	it("删除当前最后会话清空并推送 session-cleared，不补建", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		const create = vi.spyOn(Core.prototype, "createSession");

		const result = await host.deleteSessions([context.session.meta.id]);

		expect(result).toEqual({ deleted: [context.session.meta.id], failed: [] });
		expect((await host.projectSnapshot()).session).toBeUndefined();
		expect((await host.listSessions({})).items).toEqual([]);
		expect(messages).toContainEqual({ type: "session-cleared", sessionId: context.session.meta.id });
		expect(create).not.toHaveBeenCalled();
		expect((await host.settings()).config.approval).toBe("ask");
	});

	it("删除当前会话后仅剩归档历史，也保持无当前会话", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const initial = await host.initialize();
		const archived = await savedSession(input.core, initial.taskRoot, "archived");
		await input.core.archiveSession(archived, true);
		const current = await host.createSession({ target: { kind: "tasks" } });

		await host.deleteSessions([current.session.meta.id]);

		expect((await host.initialize()).project?.session).toBeUndefined();
		expect((await host.listSessions({ includeArchived: true })).items.map((session) => session.id)).toEqual([
			archived.meta.id,
		]);
		expect(messages).toContainEqual({ type: "session-cleared", sessionId: current.session.meta.id });
	});

	it("删除当前会话且仍有其它会话时推送 session-activated", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const initial = await host.initialize();
		const first = await savedSession(input.core, initial.taskRoot, "first");
		const second = await savedSession(input.core, initial.taskRoot, "second");
		await host.activateSession(second.meta.id);

		const result = await host.deleteSessions([second.meta.id]);

		expect(result.deleted).toEqual([second.meta.id]);
		const activated = messages.filter((message) => message.type === "session-activated");
		expect(activated).toHaveLength(1);
		expect(activated[0]).toMatchObject({ view: { meta: { id: first.meta.id } } });
		expect(host.liveState().sessionId).toBe(first.meta.id);
	});

	it("归档当前会话后清空视图回新建任务页，即使仍有其它未归档会话", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const initial = await host.initialize();
		const other = await savedSession(input.core, initial.taskRoot, "other");
		const current = await host.createSession({ target: { kind: "tasks" } });
		const currentId = current.session.meta.id;

		await host.archiveSession(currentId, true);

		expect((await host.projectSnapshot()).session).toBeUndefined();
		expect(() => host.liveState()).toThrow("No session is active");
		expect(messages).toContainEqual({ type: "session-cleared", sessionId: currentId });
		expect(messages.filter((message) => message.type === "session-activated")).toHaveLength(0);
		expect((await host.listSessions({})).items.map((session) => session.id)).toContain(other.meta.id);
	});

	it("归档非当前会话不影响当前视图", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const initial = await host.initialize();
		const other = await savedSession(input.core, initial.taskRoot, "other");
		const current = await host.createSession({ target: { kind: "tasks" } });
		const currentId = current.session.meta.id;

		await host.archiveSession(other.meta.id, true);

		expect((await host.projectSnapshot()).session?.meta.id).toBe(currentId);
		expect(messages.filter((message) => message.type === "session-cleared")).toHaveLength(0);
	});

	it("取消归档当前会话不清空视图", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		await host.initialize();
		const current = await host.createSession({ target: { kind: "tasks" } });
		const currentId = current.session.meta.id;
		await host.archiveSession(currentId, true);
		const clearedCount = messages.filter((message) => message.type === "session-cleared").length;

		await host.archiveSession(currentId, false);

		expect(messages.filter((message) => message.type === "session-cleared")).toHaveLength(clearedCount);
	});

	it("草稿选项在返回前生效且不修改 Core 全局默认配置", async () => {
		const input = await fixture();
		await input.core.upsertProvider("fixture", {
			api: "chat-completions",
			baseUrl: "https://example.invalid/v1",
			models: [{ id: "sample", maxTokens: 1024, contextWindow: 8192, reasoning: true, input: ["text", "image"] }],
		});
		const { host } = await openHost(input);
		await host.initialize();

		const context = await host.createSession({
			target: { kind: "tasks" },
			model: { provider: "fixture", model: "sample" },
			effort: "high",
			approval: "auto",
			plan: true,
		});

		expect(context.session).toMatchObject({
			model: { provider: "fixture", model: "sample" },
			effort: "high",
			approval: "auto",
			plan: true,
		});
		expect(context.project.session).toEqual(context.session);
		const settings = await host.settings();
		expect(settings.config.provider).toBeUndefined();
		expect(settings.config.reasoningEffort).toBe("off");
		expect(settings.config.approval).toBe("ask");
	});

	it("切换模型与推理强度写回全局默认，重开宿主后新任务沿用", async () => {
		const input = await fixture();
		await input.core.upsertProvider("fixture", {
			api: "chat-completions",
			baseUrl: "https://example.invalid/v1",
			models: [
				{ id: "first", maxTokens: 1024, contextWindow: 8192, reasoning: true, input: ["text"] },
				{ id: "second", maxTokens: 1024, contextWindow: 8192, reasoning: true, input: ["text"] },
			],
		});
		const { host, messages } = await openHost(input);
		await host.initialize();
		await host.createSession({ target: { kind: "tasks" } });

		await host.selectModel("fixture", "second");
		await host.selectEffort("high");

		const configText = await readFile(join(input.homeDir, ".moros", "config.toml"), "utf8");
		expect(configText).toContain('provider = "fixture"');
		expect(configText).toContain('model = "second"');
		expect(configText).toContain('reasoning_effort = "high"');
		// 写回后必须把新设置快照推给 renderer，否则草稿默认值仍是旧配置。
		expect(messages.filter((message) => message.type === "settings").at(-1)).toMatchObject({
			type: "settings",
			settings: { config: { provider: "fixture", model: "second", reasoningEffort: "high" } },
		});

		// 重开宿主后的首个新任务从这份默认开始。
		await host.dispose();
		const { host: reopened } = await openHost(input);
		await reopened.initialize();
		const context = await reopened.createSession({ target: { kind: "tasks" } });
		expect(context.session).toMatchObject({ model: { provider: "fixture", model: "second" }, effort: "high" });
	});

	it("设置补丁写默认模型时按注册表校验，拒绝幽灵引用", async () => {
		const input = await fixture();
		await input.core.upsertProvider("fixture", {
			api: "chat-completions",
			baseUrl: "https://example.invalid/v1",
			models: [{ id: "sample", maxTokens: 1024, reasoning: true, input: ["text"] }],
		});
		const { host } = await openHost(input);
		await host.initialize();

		await expect(host.updateSettings({ provider: "fixture", model: "missing" })).rejects.toThrow("Unknown model");
		await expect(host.updateSettings({ provider: "missing", model: "sample" })).rejects.toThrow("Unknown provider");
		await expect(host.updateSettings({ provider: "fixture" })).rejects.toThrow("provider and model");
		expect((await host.settings()).config.provider).toBeUndefined();

		const next = await host.updateSettings({ provider: "fixture", model: "sample" });
		expect(next.config).toMatchObject({ provider: "fixture", model: "sample" });
	});

	it("删除默认供应商后清空失效的默认模型与会话覆盖", async () => {
		const input = await fixture();
		await input.core.upsertProvider("fixture", {
			api: "chat-completions",
			baseUrl: "https://example.invalid/v1",
			models: [{ id: "sample", maxTokens: 1024, reasoning: true, input: ["text"] }],
		});
		const { host } = await openHost(input);
		await host.initialize();
		await host.createSession({ target: { kind: "tasks" } });
		await host.selectModel("fixture", "sample");
		expect((await host.settings()).config.provider).toBe("fixture");

		await host.deleteProvider("fixture");

		const settings = await host.settings();
		expect(settings.config.provider).toBeUndefined();
		expect(settings.config.model).toBeUndefined();
		// 会话级覆盖同样失效，视图回落为“未选择”，不再显示幽灵模型。
		expect((await host.projectSnapshot()).session?.model).toBeUndefined();
	});

	it("项目快照携带工作区生效的默认配置", async () => {
		const input = await fixture();
		await input.core.upsertProvider("fixture", {
			api: "chat-completions",
			baseUrl: "https://example.invalid/v1",
			models: [{ id: "sample", maxTokens: 1024, reasoning: true, input: ["text"] }],
		});
		const root = await projectDirectory(input, "project-config");
		await mkdir(join(root, ".moros"), { recursive: true });
		await writeFile(
			join(root, ".moros", "project.toml"),
			'provider = "fixture"\nmodel = "sample"\nreasoning_effort = "high"\n',
		);
		await input.core.acceptWorkspaceTrust(root, true);
		const { host } = await openHost(input);
		await host.initialize();
		await host.prepareWorkspace({ kind: "project", root });

		expect((await host.projectSnapshot()).config).toEqual({
			provider: "fixture",
			model: "sample",
			reasoningEffort: "high",
			approval: "ask",
		});
		expect(await host.workspaceDefaults({ kind: "project", root })).toEqual({
			provider: "fixture",
			model: "sample",
			reasoningEffort: "high",
			approval: "ask",
		});
	});

	it("草稿模型选项失败删除新会话/释放租约，原会话不被顶掉", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const previous = await host.createSession({ target: { kind: "tasks" } });
		await host.renameSession(previous.session.meta.id, "keep previous");
		const remove = vi.spyOn(Core.prototype, "deleteSession");
		const release = vi.spyOn(Core.prototype, "releaseSessionLease");

		await expect(
			host.createSession({ target: { kind: "tasks" }, model: { provider: "missing", model: "missing" } }),
		).rejects.toThrow();

		expect(remove).toHaveBeenCalledTimes(1);
		const failedId = remove.mock.calls[0]?.[0];
		expect(failedId).toBeTypeOf("string");
		expect(release).toHaveBeenCalledWith(failedId);
		expect((await host.projectSnapshot()).session?.meta.id).toBe(previous.session.meta.id);
		expect((await host.listSessions({})).items.map((session) => session.id)).toEqual([previous.session.meta.id]);
	});

	it("无当前会话时草稿选项失败不留下空会话", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		vi.spyOn(Core.prototype, "setSessionApproval").mockImplementationOnce(() => {
			throw new Error("option unavailable");
		});

		await expect(
			host.createSession({ target: { kind: "tasks" }, effort: "high", approval: "auto", plan: true }),
		).rejects.toThrow("option unavailable");

		expect((await host.projectSnapshot()).session).toBeUndefined();
		expect(await input.core.listSessions()).toEqual([]);
	});

	it("并发创建/准备请求仍按明确 target 执行，不串根", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		const { host } = await openHost(input);
		await host.initialize();

		const [created, prepared] = await Promise.all([
			host.createSession({ target: { kind: "project", root } }),
			host.prepareWorkspace({ kind: "tasks" }),
		]);

		expect(created.session.meta.projectRoot).toBe(root);
		expect(created.project.target).toEqual({ kind: "project", root });
		expect(prepared.target).toEqual({ kind: "tasks" });
		expect(prepared.session).toBeUndefined();
		expect(host.workspaceRoot()).toBe(prepared.root);
	});

	it("明确 target 的重命名/归档/删除跨项目生效，且不切换当前工作区与会话", async () => {
		const input = await fixture();
		const projectRoot = await projectDirectory(input, "cross-target");
		const saved = await savedSession(input.core, projectRoot, "cross project task");
		const { host, messages } = await openHost(input);
		const initial = await host.initialize();
		const current = await host.createSession({ target: { kind: "tasks" } });
		await host.renameSession(current.session.meta.id, "current task");
		const before = host.workspaceRoot();
		const target: WorkspaceTarget = { kind: "project", root: projectRoot };

		await host.renameSessionInTarget(saved.meta.id, "renamed cross", target);
		expect((await input.core.openSession(saved.meta.id)).meta.title).toBe("renamed cross");
		await host.archiveSessionInTarget(saved.meta.id, true, target);
		expect((await input.core.openSession(saved.meta.id)).meta.archived).toBe(true);
		const result = await host.deleteSessionsInTarget([saved.meta.id], target);

		expect(result.deleted).toEqual([saved.meta.id]);
		await expect(input.core.openSession(saved.meta.id)).rejects.toThrow();
		expect(host.workspaceRoot()).toBe(before);
		expect((await host.projectSnapshot()).session?.meta.id).toBe(current.session.meta.id);
		expect(messages).toContainEqual({ type: "sessions-changed" });
		expect(initial.taskRoot.length).toBeGreaterThan(0);
	});

	it("按明确 target 归档当前会话也清空视图回新建任务页", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const initial = await host.initialize();
		const current = await host.createSession({ target: { kind: "tasks" } });
		const currentId = current.session.meta.id;
		const target: WorkspaceTarget = { kind: "tasks" };

		await host.archiveSessionInTarget(currentId, true, target);

		expect((await host.projectSnapshot()).session).toBeUndefined();
		expect(messages).toContainEqual({ type: "session-cleared", sessionId: currentId });
		expect(initial.taskRoot.length).toBeGreaterThan(0);
	});

	it("明确 target 与会话归属不符时拒绝操作", async () => {
		const input = await fixture();
		const projectRoot = await projectDirectory(input, "owner");
		const otherRoot = await projectDirectory(input, "other");
		const saved = await savedSession(input.core, projectRoot, "owned task");
		const { host } = await openHost(input);
		await host.initialize();
		await host.prepareWorkspace({ kind: "project", root: projectRoot });

		await expect(
			host.renameSessionInTarget(saved.meta.id, "wrong", { kind: "project", root: otherRoot }),
		).rejects.toThrow("does not belong");
		await expect(
			host.archiveSessionInTarget(saved.meta.id, true, { kind: "project", root: otherRoot }),
		).rejects.toThrow("does not belong");
		const result = await host.deleteSessionsInTarget([saved.meta.id], { kind: "project", root: otherRoot });
		expect(result.deleted).toEqual([]);
		expect((await input.core.openSession(saved.meta.id)).meta.id).toBe(saved.meta.id);
	});

	it("置顶只接受完整会话 ID，并写入本地状态", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		const id = context.session.meta.id;

		await expect(host.pinSession(id.slice(0, 8), true)).rejects.toThrow("full session ID");
		expect(await host.pinSession(id, true)).toEqual([id]);
		expect((await DesktopStore.open(input.userDataDir)).pinnedSessionIds()).toEqual([id]);
		expect(messages).toContainEqual({ type: "session-pins", ids: [id] });
		expect(await host.pinSession(id, false)).toEqual([]);
	});

	it("侧栏宽度在快照中返回默认值，设置后持久化并推送更新", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const initial = await host.initialize();
		expect(initial.sidebarWidth).toBe(DEFAULT_SIDEBAR_WIDTH);

		expect(await host.setSidebarWidth(320)).toBe(320);
		expect((await host.initialize()).sidebarWidth).toBe(320);
		expect((await DesktopStore.open(input.userDataDir)).sidebarWidth()).toBe(320);
		expect(messages).toContainEqual({ type: "sidebar-width", width: 320 });
		expect(await host.setSidebarWidth(100)).toBe(MIN_SIDEBAR_WIDTH);
	});

	it("面板宽度在快照中返回默认值，设置后持久化并推送更新", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const initial = await host.initialize();
		expect(initial.panelWidth).toBe(DEFAULT_PANEL_WIDTH);

		expect(await host.setPanelWidth(400)).toBe(400);
		expect((await host.initialize()).panelWidth).toBe(400);
		expect((await DesktopStore.open(input.userDataDir)).panelWidth()).toBe(400);
		expect(messages).toContainEqual({ type: "panel-width", width: 400 });
		expect(await host.setPanelWidth(100)).toBe(MIN_PANEL_WIDTH);
	});

	it("项目文件夹/路径/移除操作只接受已登记目录，且不切换工作区", async () => {
		const input = await fixture();
		const projectRoot = await projectDirectory(input, "registered");
		const { host } = await openHost(input);
		await host.initialize();
		await host.prepareWorkspace({ kind: "project", root: projectRoot });

		await host.openProjectFolder(projectRoot);
		expect(electronMock.openPath).toHaveBeenCalledWith(projectRoot);
		await host.copyProjectPath(projectRoot);
		expect(electronMock.writeText).toHaveBeenCalledWith(projectRoot);

		const unregistered = await projectDirectory(input, "unregistered");
		await expect(host.openProjectFolder(unregistered)).rejects.toThrow("尚未登记");
		await expect(host.copyProjectPath(unregistered)).rejects.toThrow("尚未登记");

		electronMock.openPath.mockResolvedValueOnce("open failed");
		await expect(host.openProjectFolder(projectRoot)).rejects.toThrow("无法打开项目文件夹");

		// 当前工作区也可以从侧栏移除；磁盘目录和当前工作区本身不受影响。
		const removedWhileActive = await host.forgetProject(projectRoot);
		expect(removedWhileActive.map((project) => project.root)).toEqual([]);
		expect(host.workspaceRoot()).toBe(projectRoot);

		await host.prepareWorkspace({ kind: "project", root: projectRoot });
		await host.prepareWorkspace({ kind: "tasks" });
		const tasksRoot = host.workspaceRoot();
		const recent = await host.forgetProject(projectRoot);
		expect(recent.map((project) => project.root)).toEqual([]);
		expect((await DesktopStore.open(input.userDataDir)).recentProjects()).toEqual([]);
		expect(host.workspaceRoot()).toBe(tasksRoot);
		await expect(host.forgetProject(projectRoot)).rejects.toThrow("尚未登记");
	});

	it("失效的最近项目记录可从侧栏移除，不触碰磁盘目录", async () => {
		const input = await fixture();
		const projectRoot = await projectDirectory(input, "stale");
		const { host } = await openHost(input);
		await host.initialize();
		await host.prepareWorkspace({ kind: "project", root: projectRoot });
		await host.prepareWorkspace({ kind: "tasks" });
		await rm(projectRoot, { recursive: true, force: true });

		const recent = await host.forgetProject(projectRoot);
		expect(recent.map((project) => project.root)).toEqual([]);
		expect((await DesktopStore.open(input.userDataDir)).recentProjects()).toEqual([]);
	});
});

describe("DesktopHost historical message replacement", () => {
	it("替换落盘即确认，不等待模型，当前会话和审计记录保留", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const { taskRoot } = await host.initialize();
		const session = await savedSession(input.core, taskRoot, "earlier");
		const target = await session.append({ type: "user.input", payload: { text: "original" } });
		const later = await session.append({ type: "user.input", payload: { text: "later" } });
		const sessionId = session.meta.id;
		await host.activateSession(sessionId);
		const image = await host.prepareImageFromBytes(IMAGE_BYTES);
		const client = ipcClient(host);
		let commit = (): void => undefined;
		const beforeCommit = new Promise<void>((resolve) => {
			commit = resolve;
		});
		let finish = (): void => undefined;
		const beforeReply = new Promise<void>((resolve) => {
			finish = resolve;
		});
		const run = vi.spyOn(Core.prototype, "runSession").mockImplementation(async (current, text, options) => {
			await beforeCommit;
			await current.append({
				type: "user.input",
				payload: { text: text!, replacesInputSeq: options!.replacesInputSeq! },
			});
			options?.onInputCommitted?.();
			await beforeReply;
			return RUN_RESULT;
		});
		const request = { sessionId, inputSeq: target.seq, text: "revised", imageIds: [image.id] };
		let accepted = false;
		const pending = client.request(IPC.chatReplaceUserMessage, request).then((result) => {
			accepted = result.ok;
			return result;
		});
		try {
			await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(1));
			expect(accepted).toBe(false);
			expect((await host.eventsPage(sessionId)).lastSeq).toBe(later.seq);
			expect(run.mock.calls[0]?.[2]).toMatchObject({
				replacesInputSeq: target.seq,
				images: [{ mediaType: "image/gif" }],
			});
			expect(await client.request(IPC.chatReplaceUserMessage, request)).toMatchObject({
				ok: false,
				error: { code: "session-busy" },
			});
			commit();
			await expect(pending).resolves.toMatchObject({ ok: true });
			expect(host.liveState(sessionId).live.running).toBe(true);
			expect((await host.projectSnapshot()).session?.meta.id).toBe(sessionId);
			expect((await input.core.listSessions(taskRoot)).map((entry) => entry.id)).toEqual([sessionId]);
			const page = await host.eventsPage(sessionId);
			expect(page.events.filter((event) => event.type === "user.input").map((event) => event.payload.text)).toEqual([
				"earlier",
				"revised",
			]);
			expect(page.revisionSeq).toBe(later.seq + 1);
			expect((await host.replaySession(sessionId)).some((event) => event.seq === target.seq)).toBe(true);
			expect(messages).toContainEqual({ type: "event", sessionId, event: page.events.at(-1) });
		} finally {
			commit();
			finish();
			await pending;
			await vi.waitFor(() =>
				expect(messages).toContainEqual(expect.objectContaining({ type: "run", sessionId, state: "idle" })),
			);
		}
	});

	it("校验不通过和提交前失败都保留原记录和待发送图片", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		const { taskRoot } = await host.initialize();
		const source = await savedSession(input.core, taskRoot, "original");
		const sessionId = source.meta.id;
		await host.activateSession(sessionId);
		const original = await host.replaySession(sessionId);
		const client = ipcClient(host);
		const message = { sessionId, inputSeq: original.at(-1)!.seq, text: "revised" };
		const run = vi
			.spyOn(Core.prototype, "runSession")
			.mockRejectedValue(new Error("Model does not accept image input"));
		expect(await client.request(IPC.chatReplaceUserMessage, { ...message, inputSeq: 0 })).toMatchObject({
			ok: false,
			error: { code: "invalid-request" },
		});
		await expect(host.replaceUserMessage({ ...message, sessionId: "not-active" })).rejects.toThrow(
			"active session changed",
		);
		await expect(host.replaceUserMessage({ ...message, text: " ", imageIds: [] })).rejects.toThrow("Message is empty");
		await expect(host.replaceUserMessage({ ...message, imageIds: ["expired"] })).rejects.toThrow("expired");
		expect(run).not.toHaveBeenCalled();
		const image = await host.prepareImageFromBytes(IMAGE_BYTES);
		await expect(host.replaceUserMessage({ ...message, imageIds: [image.id] })).rejects.toThrow(
			"Model does not accept image input",
		);
		await vi.waitFor(() =>
			expect(messages).toContainEqual(expect.objectContaining({ type: "run", sessionId, state: "idle" })),
		);
		expect(await host.replaySession(sessionId)).toEqual(original);
		expect(host.liveState(sessionId).queued).toEqual([]);
		expect(messages).not.toContainEqual(expect.objectContaining({ type: "run", sessionId, state: "error" }));
		run.mockResolvedValue(RUN_RESULT);
		await expect(host.send({ sessionId, text: "normal send", imageIds: [image.id] })).resolves.toEqual({
			queued: false,
		});
		expect(run.mock.calls[1]?.[2]?.images).toHaveLength(1);
		await vi.waitFor(() =>
			expect(messages.filter((message) => message.type === "run" && message.state === "idle")).toHaveLength(2),
		);
	});
});

describe("DesktopHost run error bar and retry", () => {
	it("模型请求失败推送带动作分类的错误条，运行状态回到 error", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		const sessionId = context.session.meta.id;
		const run = vi.spyOn(Core.prototype, "runSession").mockResolvedValue({
			messages: [],
			turns: 0,
			paused: false,
			error: "HTTP 429 rate limit exceeded",
		});
		await host.send({ sessionId, text: "hello" });
		await vi.waitFor(() =>
			expect(messages).toContainEqual(
				expect.objectContaining({
					type: "run",
					sessionId,
					state: "error",
					error: "HTTP 429 rate limit exceeded",
					errorActions: { retry: true, switchModel: true },
				}),
			),
		);
		await vi.waitFor(() => expect(host.liveState(sessionId).live.running).toBe(false));
		expect(run).toHaveBeenCalledTimes(1);
	});

	it("输入落盘前的抛错不给重试入口：重试无法补回原消息", async () => {
		const input = await fixture();
		const { host, messages } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		const sessionId = context.session.meta.id;
		vi.spyOn(Core.prototype, "runSession").mockRejectedValue(new Error("model missing/model is not available"));
		await host.send({ sessionId, text: "hello" });
		await vi.waitFor(() =>
			expect(messages).toContainEqual(
				expect.objectContaining({
					type: "run",
					sessionId,
					state: "error",
					errorActions: { retry: false, switchModel: false },
				}),
			),
		);
	});

	it("重试不追加 user.input：以空文本恢复上下文重发", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const { taskRoot } = await host.initialize();
		const session = await savedSession(input.core, taskRoot, "hello");
		const sessionId = session.meta.id;
		await host.activateSession(sessionId);
		const run = vi.spyOn(Core.prototype, "runSession").mockResolvedValue(RUN_RESULT);
		await host.retry();
		await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(1));
		expect(run.mock.calls[0]?.[0].meta.id).toBe(sessionId);
		expect(run.mock.calls[0]?.[1]).toBe("");
		await vi.waitFor(() => expect(host.liveState(sessionId).live.running).toBe(false));
		const page = await host.eventsPage(sessionId);
		expect(page.events.filter((event) => event.type === "user.input")).toHaveLength(1);
	});
});

describe("DesktopHost task workspaces", () => {
	it("任务会话各自分配独立目录，projectRoot 仍是任务根", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const initial = await host.initialize();
		const first = await host.createSession({ target: { kind: "tasks" } });
		const firstWorkspace = first.session.meta.workspaceRoot;
		if (firstWorkspace === undefined) throw new Error("missing workspace root");
		expect(dirname(firstWorkspace)).toBe(initial.taskRoot);
		await expect(access(firstWorkspace)).resolves.toBeUndefined();

		const second = await host.createSession({ target: { kind: "tasks" } });
		const secondWorkspace = second.session.meta.workspaceRoot;
		expect(secondWorkspace).toBeDefined();
		expect(secondWorkspace).not.toBe(firstWorkspace);
		expect(first.session.meta.projectRoot).toBe(initial.taskRoot);
		expect(second.session.meta.projectRoot).toBe(initial.taskRoot);
		// 文件面板根跟随当前会话的任务目录。
		expect(host.workspaceRoot()).toBe(secondWorkspace);
	});

	it("空草稿会话被替换时清理其空任务目录", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const first = await host.createSession({ target: { kind: "tasks" } });
		const firstWorkspace = first.session.meta.workspaceRoot;
		if (firstWorkspace === undefined) throw new Error("missing workspace root");
		await expect(access(firstWorkspace)).resolves.toBeUndefined();

		await host.createSession({ target: { kind: "tasks" } });

		await expect(access(firstWorkspace)).rejects.toMatchObject({ code: "ENOENT" });
	});

	it("打开任务文件夹调用系统文件管理器并校验目录归属", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const created = await host.createSession({ target: { kind: "tasks" } });
		const workspace = created.session.meta.workspaceRoot;
		if (workspace === undefined) throw new Error("missing workspace root");
		const client = ipcClient(host);

		await expect(client.request(IPC.sessionsOpenWorkspace, created.session.meta.id)).resolves.toMatchObject({
			ok: true,
		});
		expect(electronMock.openPath).toHaveBeenCalledWith(workspace);

		// 项目会话没有独立任务目录，不能走后门打开任意路径。
		const projectRoot = await projectDirectory(input, "project");
		const projectSession = await savedSession(input.core, projectRoot, "project task");
		await host.activateSession(projectSession.meta.id);
		await expect(client.request(IPC.sessionsOpenWorkspace, projectSession.meta.id)).resolves.toMatchObject({
			ok: false,
		});
	});
});

describe("DesktopHost running drafts and prepared images", () => {
	it("跨根准备不再阻塞运行；picker 不打断运行，同根新会话不会被误清理", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "selected");
		const { host } = await openHost(input);
		await host.initialize();
		const first = await host.createSession({ target: { kind: "tasks" } });
		let finishFirst = (): void => undefined;
		let finishSecond = (): void => undefined;
		const pendingFirst = new Promise<typeof RUN_RESULT>((resolve) => {
			finishFirst = () => resolve(RUN_RESULT);
		});
		const pendingSecond = new Promise<typeof RUN_RESULT>((resolve) => {
			finishSecond = () => resolve(RUN_RESULT);
		});
		let runs = 0;
		const run = vi.spyOn(Core.prototype, "runSession").mockImplementation(async (session, text) => {
			await session.append({ type: "user.input", payload: { text: text ?? "" } });
			runs += 1;
			return runs === 1 ? pendingFirst : runs === 2 ? pendingSecond : RUN_RESULT;
		});
		try {
			await host.send({ sessionId: first.session.meta.id, text: "running" });
			const signal = run.mock.calls[0]?.[2]?.signal;
			// 刷新入口不跳根：仍在 tasks 草稿视图
			expect((await host.initialize()).project?.target).toEqual({ kind: "tasks" });
			// 跨根准备只切换视图：不再要求先停任务，原任务在后台继续
			const prepared = await host.prepareWorkspace({ kind: "project", root });
			expect(prepared.target).toEqual({ kind: "project", root });
			expect(signal?.aborted).toBe(false);
			await host.createSession({ target: { kind: "project", root } });
			electronMock.showOpenDialog.mockResolvedValueOnce({ canceled: false, filePaths: [root] });
			await host.selectProjectDialog();
			expect(signal?.aborted).toBe(false);

			const second = await host.createSession({ target: { kind: "tasks" } });
			// 并行调度：不同会话立即并行启动，不再进全局队列
			expect(await host.send({ sessionId: second.session.meta.id, text: "parallel" })).toEqual({ queued: false });
			await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(2));
			expect(run.mock.calls[1]?.[0].meta.id).toBe(second.session.meta.id);
			await host.createSession({ target: { kind: "tasks" } });
			expect((await host.listSessions({})).items.map((session) => session.id)).toContain(second.session.meta.id);
			expect(host.liveState(first.session.meta.id).live.running).toBe(true);
			expect(host.liveState(second.session.meta.id).live.running).toBe(true);
			// 各会话独立收尾：先结束第一个，第二个继续跑
			finishFirst();
			await vi.waitFor(() => expect(host.liveState(first.session.meta.id).live.running).toBe(false));
			expect(host.liveState(second.session.meta.id).live.running).toBe(true);
			finishSecond();
			await vi.waitFor(() => expect(host.liveState(second.session.meta.id).live.running).toBe(false));
			await host.dispose();
		} finally {
			finishFirst();
			finishSecond();
		}
	});

	it("排队消息支持附件编辑、拖拽顺序、删除和当前运行内立即发送", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		const sessionId = context.session.meta.id;
		let finishFirst = (): void => undefined;
		const firstRun = new Promise<typeof RUN_RESULT>((resolve) => {
			finishFirst = () => resolve(RUN_RESULT);
		});
		const run = vi.spyOn(Core.prototype, "runSession").mockImplementation(async (_session, _text, _options) => {
			if (run.mock.calls.length === 1) {
				await firstRun;
				return RUN_RESULT;
			}
			return RUN_RESULT;
		});
		const image = await host.prepareImageFromBytes(IMAGE_BYTES);
		const addedImage = await host.prepareImageFromBytes(IMAGE_BYTES);
		try {
			await host.send({ sessionId, text: "running" });
			await host.send({ sessionId, text: "second", imageIds: [image.id] });
			await host.send({ sessionId, text: "third" });
			let queued = host.liveState(sessionId).queued;
			const second = queued.find((item) => item.text === "second");
			const third = queued.find((item) => item.text === "third");
			expect(second?.images).toHaveLength(1);
			expect(third).toBeDefined();
			if (second === undefined || third === undefined) throw new Error("queue fixture is missing messages");

			const content = host.queueItem(sessionId, second.id);
			expect(content.images[0]?.dataUrl).toContain("data:image/gif;base64,");
			host.editQueueItem({
				sessionId,
				id: second.id,
				text: "edited second",
				images: [{ type: "existing", id: content.images[0]!.id }],
			});
			host.editQueueItem({
				sessionId,
				id: third.id,
				text: "edited third",
				images: [{ type: "prepared", id: addedImage.id }],
			});
			host.reorderQueue(sessionId, [third.id, second.id]);
			host.deleteQueueItem(sessionId, second.id);
			queued = host.liveState(sessionId).queued;
			expect(queued.map((item) => item.text)).toEqual(["edited third"]);
			expect(queued[0]?.images).toHaveLength(1);

			const injected: unknown[] = [];
			vi.spyOn(Core.prototype, "enqueueSessionInput").mockImplementation((_id, item) => {
				injected.push(item);
				return true;
			});
			expect(await host.sendQueueItemNow(sessionId, third.id)).toEqual({ state: "inserted" });
			expect(injected[0]).toMatchObject({ text: "edited third", images: [{ mediaType: "image/gif" }] });
			expect(host.liveState(sessionId).queued).toMatchObject([{ id: third.id, state: "sending" }]);
			run.mock.calls[0]?.[2]?.onInputConsumed?.(third.id);
			expect(host.liveState(sessionId).queued).toEqual([]);
		} finally {
			finishFirst();
			await vi.waitFor(() => expect(host.liveState(sessionId).live.running).toBe(false));
		}
	});

	it("队列编辑、重排和删除 IPC 操作接到当前会话", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		const sessionId = context.session.meta.id;
		let finishRun = (): void => undefined;
		const pendingRun = new Promise<typeof RUN_RESULT>((resolve) => {
			finishRun = () => resolve(RUN_RESULT);
		});
		vi.spyOn(Core.prototype, "runSession").mockImplementation(async () => {
			await pendingRun;
			return RUN_RESULT;
		});
		try {
			await host.send({ sessionId, text: "running" });
			await host.send({ sessionId, text: "queued" });
			const queued = host.liveState(sessionId).queued[0];
			if (queued === undefined) throw new Error("queue fixture is missing a message");
			const client = ipcClient(host);

			const content = await client.request(IPC.chatQueueItemGet, sessionId, queued.id);
			expect(content).toMatchObject({ ok: true, value: { id: queued.id, text: "queued", images: [] } });
			expect(
				await client.request(IPC.chatQueueItemEdit, {
					sessionId,
					id: queued.id,
					text: "edited over IPC",
					images: [],
				}),
			).toMatchObject({ ok: true });
			expect(await client.request(IPC.chatQueueReorder, sessionId, [queued.id])).toMatchObject({ ok: true });
			expect(host.liveState(sessionId).queued[0]?.text).toBe("edited over IPC");
			expect(await client.request(IPC.chatQueueItemDelete, sessionId, queued.id)).toMatchObject({ ok: true });
			expect(host.liveState(sessionId).queued).toEqual([]);
		} finally {
			finishRun();
			await vi.waitFor(() => expect(host.liveState(sessionId).live.running).toBe(false));
		}
	});

	it("草稿图片跨工作区保留，发送仍交给明确新根的 Core", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		const { host } = await openHost(input);
		await host.initialize();
		const image = await host.prepareImageFromBytes(IMAGE_BYTES);
		const context = await host.createSession({ target: { kind: "project", root } });
		const run = vi.spyOn(Core.prototype, "runSession").mockResolvedValue(RUN_RESULT);

		expect(await host.send({ sessionId: context.session.meta.id, text: "image", imageIds: [image.id] })).toEqual({
			queued: false,
		});

		expect(run.mock.calls[0]?.[0].meta.projectRoot).toBe(root);
		expect(run.mock.calls[0]?.[2]?.images).toEqual([
			{ mediaType: "image/gif", width: 1, height: 1, data: IMAGE_BYTES.toString("base64") },
		]);
		await host.dispose();
	});

	it("图片 TTL 在发送时也校验，过期图片不会发送", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		const image = await host.prepareImageFromBytes(IMAGE_BYTES);
		const run = vi.spyOn(Core.prototype, "runSession");
		vi.spyOn(Date, "now").mockReturnValue(Date.now() + 31 * 60 * 1_000);

		await expect(
			host.send({ sessionId: context.session.meta.id, text: "expired", imageIds: [image.id] }),
		).rejects.toThrow("image has expired");

		expect(run).not.toHaveBeenCalled();
	});

	it("准备图片池有数量上限，最旧附件被淘汰", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		const first = await host.prepareImageFromBytes(IMAGE_BYTES);
		for (let i = 0; i < 32; i += 1) await host.prepareImageFromBytes(IMAGE_BYTES);

		await expect(
			host.send({ sessionId: context.session.meta.id, text: "oldest", imageIds: [first.id] }),
		).rejects.toThrow("image has expired");
	});

	it("dispose 后异步完成的图片不会重新进入已释放的准备池", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const root = await projectDirectory(input, "img");
		await writeFile(join(root, "shot.gif"), IMAGE_BYTES);
		await host.prepareWorkspace({ kind: "project", root });
		await host.createSession({ target: { kind: "project", root } });
		type ImageInput = Awaited<ReturnType<Core["prepareImage"]>>;
		let finish = (_image: ImageInput): void => undefined;
		const pending = new Promise<ImageInput>((resolve) => {
			finish = resolve;
		});
		vi.spyOn(Core.prototype, "prepareImage").mockReturnValue(pending);
		const prepared = host.prepareWorkspaceImage("shot.gif");

		await host.dispose();
		finish({ mediaType: "image/gif", width: 1, height: 1, data: IMAGE_BYTES.toString("base64") });

		await expect(prepared).rejects.toThrow("Application is shutting down");
	});

	it("readPickedFile 拒绝未经系统对话框挑选的路径", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();

		await expect(host.readPickedFile("C:/tmp/never-picked.txt")).rejects.toThrow(/not picked/);
	});

	it("目标项目有 AGENTS 时选项/计划模式不能绕过首次发送信任门控", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "untrusted");
		await writeFile(join(root, "AGENTS.md"), "Project instructions");
		const { host } = await openHost(input);
		await host.initialize();
		const prepared = await host.prepareWorkspace({ kind: "project", root });
		expect(prepared.trust).toMatchObject({ required: true, decision: null });
		const context = await host.createSession({ target: { kind: "project", root }, approval: "yolo", plan: true });
		const run = vi.spyOn(Core.prototype, "runSession");

		await expect(host.send({ sessionId: context.session.meta.id, text: "untrusted" })).rejects.toThrow(
			"Workspace trust is required",
		);

		expect(run).not.toHaveBeenCalled();
	});
});

describe("desktop workspace IPC and preload", () => {
	it("IPC 删除最后一个供应商模型后保留空列表，刷新目录与重开宿主不会恢复模型", async () => {
		const input = await fixture();
		await input.core.upsertProvider("fixture", {
			api: "chat-completions",
			baseUrl: "https://example.invalid/v1",
			models: [{ id: "sample", maxTokens: 1024, reasoning: false, input: ["text"] }],
		});
		const { host } = await openHost(input);
		const initial = await host.initialize();
		const client = ipcClient(host);
		expect(initial.project?.models.providers).toMatchObject([{ name: "fixture", models: [{ id: "sample" }] }]);

		const emptyCatalog = { providers: [{ name: "fixture", models: [] }] };
		const emptySettings = {
			ok: true,
			value: {
				providers: [{ name: "fixture", api: "chat-completions", baseUrl: "https://example.invalid/v1", models: [] }],
				skipped: [],
			},
		};
		expect(await client.request(IPC.settingsUpsertProvider, "fixture", { models: [] })).toMatchObject(emptySettings);
		expect(await client.request(IPC.settingsGet)).toMatchObject(emptySettings);
		expect(await client.request(IPC.modelsList)).toEqual({ ok: true, value: emptyCatalog });
		expect((await host.initialize()).project?.models).toEqual(emptyCatalog);

		await host.dispose();
		const { host: reopened } = await openHost(input);
		expect((await reopened.initialize()).project?.models).toEqual(emptyCatalog);
		const reopenedClient = ipcClient(reopened);
		expect(await reopenedClient.request(IPC.settingsGet)).toMatchObject(emptySettings);
		expect(await reopenedClient.request(IPC.modelsList)).toEqual({ ok: true, value: emptyCatalog });
	});

	it("新增 IPC/显式 target schema 与 SessionContext 返回值对齐", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		const { host } = await openHost(input);
		await host.initialize();
		const client = ipcClient(host);

		for (const args of [
			[],
			[{}],
			[{ target: { kind: "tasks", root } }],
			[{ target: { kind: "tasks" }, effort: "invalid" }],
		]) {
			expect(await client.request(IPC.sessionsCreate, ...args)).toMatchObject({
				ok: false,
				error: { code: "invalid-request" },
			});
		}
		expect(await client.request(IPC.workspacePrepare, { kind: "project" })).toMatchObject({
			ok: false,
			error: { code: "invalid-request" },
		});
		expect(await client.request(IPC.appSelectProjectDialog)).toEqual({ ok: true, value: null });
		expect(await client.request(IPC.appCreateProjectDialog, "cancelled")).toEqual({ ok: true, value: null });
		expect(await client.request(IPC.workspacePrepare, { kind: "project", root })).toMatchObject({
			ok: true,
			value: { target: { kind: "project", root } },
		});
		expect(
			await client.request(IPC.sessionsCreate, {
				target: { kind: "tasks" },
				effort: "high",
				approval: "auto",
				plan: true,
			}),
		).toMatchObject({
			ok: true,
			value: { project: { target: { kind: "tasks" } }, session: { effort: "high", approval: "auto", plan: true } },
		});
		const currentRoot = host.workspaceRoot();
		expect(await client.request(IPC.sessionsList, { target: { kind: "project", root } })).toEqual({
			ok: true,
			value: { items: [] },
		});
		expect(host.workspaceRoot()).toBe(currentRoot);
	});

	it("全局归档页可筛选分页，恢复与删除不依赖当前项目根", async () => {
		const input = await fixture();
		const firstRoot = await projectDirectory(input, "archive-one");
		const secondRoot = await projectDirectory(input, "archive-two");
		const first = await savedSession(input.core, firstRoot, "archived alpha");
		const second = await savedSession(input.core, secondRoot, "archived beta");
		const { host, messages } = await openHost(input);
		await host.initialize();
		await input.core.archiveSession(first, true);
		await input.core.archiveSession(second, true);
		const client = ipcClient(host);

		const firstPage = await client.request(IPC.archivedSessionsList, { query: "alpha", limit: 1 });
		expect(firstPage).toMatchObject({
			ok: true,
			value: { items: [{ id: first.meta.id, archived: true }], projects: [firstRoot, secondRoot] },
		});
		const badPage = await client.request(IPC.archivedSessionsList, { limit: 0 });
		expect(badPage).toMatchObject({ ok: false, error: { code: "invalid-request" } });

		// 两个都命中关键词时 limit:1 必须给出 nextCursor，下一页取回剩余一项且不重复
		const pageOne = await client.request(IPC.archivedSessionsList, { query: "archived", limit: 1 });
		expect(pageOne).toMatchObject({ ok: true, value: { items: [{ id: expect.any(String) }], nextCursor: 1 } });
		const pageOnePage = (pageOne as { value: { items: { id: string }[]; nextCursor?: number } }).value;
		expect(pageOnePage.nextCursor).toBe(1);
		const pageTwo = await client.request(IPC.archivedSessionsList, {
			query: "archived",
			limit: 1,
			cursor: pageOnePage.nextCursor,
		});
		const pageTwoPage = (pageTwo as { value: { items: { id: string }[]; nextCursor?: number } }).value;
		expect(pageTwoPage.items).toHaveLength(1);
		expect(pageTwoPage.nextCursor).toBeUndefined();
		expect(new Set([...pageOnePage.items, ...pageTwoPage.items].map((meta) => meta.id)).size).toBe(2);

		expect(await client.request(IPC.archivedSessionRestore, first.meta.id)).toEqual({ ok: true, value: undefined });
		expect((await input.core.openSession(first.meta.id)).meta.archived).toBe(false);
		expect(await client.request(IPC.archivedSessionDelete, second.meta.id)).toEqual({ ok: true, value: undefined });
		await expect(input.core.openSession(second.meta.id)).rejects.toThrow();
		expect(messages).toContainEqual({ type: "sessions-changed" });
	});

	it("归档 IPC 拒绝非法或前缀式会话 ID", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "archive-id-guard");
		const archived = await savedSession(input.core, root, "guarded archive");
		await input.core.archiveSession(archived, true);
		const { host } = await openHost(input);
		await host.initialize();
		const client = ipcClient(host);

		for (const invalid of ["../escape", "has space", "x".repeat(65)]) {
			expect(await client.request(IPC.archivedSessionRestore, invalid)).toMatchObject({
				ok: false,
				error: { code: "invalid-request" },
			});
			expect(await client.request(IPC.archivedSessionDelete, invalid)).toMatchObject({
				ok: false,
				error: { code: "invalid-request" },
			});
		}
		// 前缀由宿主统一解析（与其他会话入口一致），非法字符则在 IPC 形状校验被拒。
		expect((await input.core.openSession(archived.meta.id)).meta.archived).toBe(true);
	});

	it("归档恢复与删除在独立 Core 持有租约时拒绝写入", async () => {
		const input = await fixture();
		const archived = await savedSession(input.core, await projectDirectory(input, "leased"), "leased archive");
		await input.core.archiveSession(archived, true);
		const other = new Core({ homeDir: input.homeDir });
		cores.push(other);
		await other.acquireSessionLease(await other.openSession(archived.meta.id));
		const { host } = await openHost(input);
		await host.initialize();

		await expect(host.restoreArchivedSession(archived.meta.id)).rejects.toThrow("in use");
		await expect(host.deleteArchivedSession(archived.meta.id)).rejects.toThrow("in use");
		expect((await input.core.openSession(archived.meta.id)).meta.archived).toBe(true);
	});

	it("归档管理只允许删除仍归档的会话，且拒绝宿主运行中的会话", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const initial = await host.initialize();
		const archived = await savedSession(input.core, initial.taskRoot, "archived");
		const active = await savedSession(input.core, initial.taskRoot, "active");
		await input.core.archiveSession(archived, true);
		const client = ipcClient(host);
		expect(await client.request(IPC.archivedSessionsList, { limit: 0 })).toMatchObject({
			ok: false,
			error: { code: "invalid-request" },
		});
		await input.core.archiveSession(archived, false);
		await expect(host.deleteArchivedSession(archived.meta.id)).rejects.toThrow("已不在归档状态");
		await input.core.archiveSession(archived, true);

		let finish = (): void => undefined;
		const pending = new Promise<typeof RUN_RESULT>((resolve) => {
			finish = () => resolve(RUN_RESULT);
		});
		const run = vi.spyOn(Core.prototype, "runSession").mockReturnValue(pending);
		try {
			await host.prepareWorkspace({ kind: "tasks" });
			await host.activateSession(active.meta.id);
			await host.send({ sessionId: active.meta.id, text: "running" });
			const result = await client.request(IPC.archivedSessionDelete, active.meta.id);
			expect(result).toMatchObject({ ok: false });
			expect(run).toHaveBeenCalled();
		} finally {
			finish();
		}
	});

	it("跨工作区准备不再阻塞运行，原轮次继续", async () => {
		const input = await fixture();
		const root = await projectDirectory(input, "project");
		const { host } = await openHost(input);
		await host.initialize();
		const context = await host.createSession({ target: { kind: "tasks" } });
		let finish = (): void => undefined;
		const pending = new Promise<typeof RUN_RESULT>((resolve) => {
			finish = () => resolve(RUN_RESULT);
		});
		const run = vi.spyOn(Core.prototype, "runSession").mockReturnValue(pending);
		const client = ipcClient(host);
		try {
			await host.send({ sessionId: context.session.meta.id, text: "running" });
			expect(await client.request(IPC.workspacePrepare, { kind: "project", root })).toMatchObject({
				ok: true,
			});
			expect(run.mock.calls[0]?.[2]?.signal?.aborted).toBe(false);
			expect(host.workspaceRoot()).toBe(root);
		} finally {
			finish();
			await host.dispose();
		}
	});

	it("新项目业务错误经 IPC 保留稳定码，未授权发送方仍被拒绝", async () => {
		const input = await fixture();
		await projectDirectory(input, "existing");
		const { host } = await openHost(input);
		await host.initialize();
		const client = ipcClient(host);

		expect(await client.request(IPC.appCreateProjectDialog, "CON")).toMatchObject({
			ok: false,
			error: { code: "invalid-project-name" },
		});
		electronMock.showOpenDialog.mockResolvedValueOnce({ canceled: false, filePaths: [input.directory] });
		expect(await client.request(IPC.appCreateProjectDialog, "existing")).toMatchObject({
			ok: false,
			error: { code: "project-exists" },
		});
		const handler = electronMock.handlers.get(IPC.workspacePrepare);
		if (handler === undefined) throw new Error("Missing workspace prepare handler");
		const untrusted = { ...client.event, senderFrame: {} } as IpcMainInvokeEvent;
		expect(await handler(untrusted, { kind: "tasks" })).toMatchObject({ ok: false, error: { code: "unauthorized" } });
	});

	it("IPC 新增/删除 MCP server 写回 config.toml 并反映到状态", async () => {
		const input = await fixture();
		await mkdir(join(input.homeDir, ".moros"));
		await writeFile(join(input.homeDir, ".moros", "config.toml"), '# 顶层注释\nprovider = "local"\n', "utf8");
		const { host } = await openHost(input);
		const root = await projectDirectory(input, "mcp-project");
		await host.openProject(root);
		const client = ipcClient(host);

		const added = await client.request(IPC.mcpServerUpsert, "docs", {
			type: "stdio",
			command: process.execPath,
			args: ["-v"],
		});
		if (!added.ok) throw new Error(`upsert failed: ${added.error.message}`);
		expect(added.value).toMatchObject({ name: "docs", type: "stdio", command: process.execPath });

		const text = await readFile(join(input.homeDir, ".moros", "config.toml"), "utf8");
		expect(text).toContain("# 顶层注释");
		expect(text).toContain("[mcp_servers.docs]");

		const status = await client.request(IPC.mcpStatus);
		if (!status.ok) throw new Error(`status failed: ${status.error.message}`);
		expect((status.value as readonly { name: string }[]).map((server) => server.name)).toContain("docs");

		const detail = await client.request(IPC.mcpServerDetail, "docs");
		expect(detail).toEqual({
			ok: true,
			value: { name: "docs", type: "stdio", command: process.execPath, args: ["-v"], env: {} },
		});

		const removed = await client.request(IPC.mcpServerRemove, "docs");
		expect(removed.ok).toBe(true);
		expect(await readFile(join(input.homeDir, ".moros", "config.toml"), "utf8")).not.toContain("[mcp_servers.docs]");
	});

	it("IPC 新增/编辑/删除技能写回 ~/.moros/skills 并反映到列表", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const root = await projectDirectory(input, "skill-project");
		await host.openProject(root);
		const client = ipcClient(host);

		const created = await client.request(IPC.skillUpsert, {
			name: "ipc-skill",
			description: "IPC 技能",
			body: "\n正文\n",
		});
		if (!created.ok) throw new Error(`skill upsert failed: ${created.error.message}`);
		expect(created.value).toMatchObject({ name: "ipc-skill", scope: "user" });
		const skillPath = (created.value as { path: string }).path;
		expect(await readFile(skillPath, "utf8")).toContain("IPC 技能");

		const detail = await client.request(IPC.skillDetail, skillPath);
		if (!detail.ok) throw new Error(`skill detail failed: ${detail.error.message}`);
		expect(detail.value).toMatchObject({ name: "ipc-skill", body: "\n正文\n" });

		const updated = await client.request(
			IPC.skillUpsert,
			{ name: "ipc-skill", description: "新描述", body: "\n新正文\n" },
			skillPath,
		);
		expect(updated.ok).toBe(true);
		expect(await readFile(skillPath, "utf8")).toContain("新描述");

		const removed = await client.request(IPC.skillRemove, skillPath);
		expect(removed.ok).toBe(true);
		const listed = await client.request(IPC.skillsList);
		if (!listed.ok) throw new Error(`skills list failed: ${listed.error.message}`);
		expect((listed.value as readonly { name: string }[]).map((skill) => skill.name)).not.toContain("ipc-skill");
	});

	it("IPC 技能导入走原生目录选择器，非法名称被拒", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		const root = await projectDirectory(input, "skill-import-project");
		await host.openProject(root);
		const source = join(input.directory, "import-source");
		await mkdir(source);
		await writeFile(join(source, "SKILL.md"), "---\nname: imported-skill\ndescription: 导入\n---\n\n正文\n", "utf8");
		electronMock.showOpenDialog.mockResolvedValueOnce({ canceled: false, filePaths: [source] });

		const client = ipcClient(host);
		const imported = await client.request(IPC.skillImport);
		if (!imported.ok) throw new Error(`skill import failed: ${imported.error.message}`);
		expect(imported.value).toMatchObject({ name: "imported-skill", scope: "user" });

		const bad = await client.request(IPC.skillUpsert, { name: "Bad_Name", description: "", body: "x" });
		expect(bad.ok).toBe(false);
	});

	it("IPC 校验拒绝非法 MCP 草稿，不写回配置", async () => {
		const input = await fixture();
		await mkdir(join(input.homeDir, ".moros"));
		await writeFile(join(input.homeDir, ".moros", "config.toml"), 'provider = "local"\n', "utf8");
		const { host } = await openHost(input);
		const root = await projectDirectory(input, "mcp-invalid");
		await host.openProject(root);
		const client = ipcClient(host);

		const result = await client.request(IPC.mcpServerUpsert, "bad.name", { type: "stdio", command: "npx" });
		expect(result.ok).toBe(false);
		expect(await readFile(join(input.homeDir, ".moros", "config.toml"), "utf8")).toBe('provider = "local"\n');
	});

	it("个性化 IPC 读写固定 home 中的指令文件并阻止版本冲突", async () => {
		const input = await fixture();
		const { host } = await openHost(input);
		await host.initialize();
		const client = ipcClient(host);
		const initial = await client.request(IPC.userInstructionsGet);
		expect(initial).toEqual({
			ok: true,
			value: { content: "", revision: null, oversized: false, maxBytes: 32_768 },
		});
		const saved = await client.request(IPC.userInstructionsSave, "中文规则", null);
		expect(saved).toMatchObject({ ok: true, value: { content: "中文规则", oversized: false } });
		expect(await readFile(join(input.homeDir, ".moros", "AGENTS.md"), "utf8")).toBe("中文规则");
		expect(await client.request(IPC.userInstructionsSave, "stale", null)).toMatchObject({
			ok: false,
			error: { message: "个性化指令文件已在其他位置修改，请重新加载后再保存" },
		});
		expect(
			await client.request(
				IPC.userInstructionsSave,
				"x".repeat(32_769),
				(saved as { value: { revision: string } }).value.revision,
			),
		).toMatchObject({
			ok: false,
		});
	});

	it("preload 原样转发新 bridge 的 target/input 与新 IPC 键", async () => {
		await import("../src/preload/index.ts");
		const bridge = electronMock.expose.mock.calls[0]?.[1] as DesktopBridge | undefined;
		if (bridge === undefined) throw new Error("Preload bridge was not exposed");
		const target = { kind: "tasks" } as const;
		const input: SessionCreateInput = { target, effort: "high", plan: true };

		await bridge.selectProjectDialog();
		await bridge.createProjectDialog("project");
		await bridge.openProjectFolder("/projects/app");
		await bridge.copyProjectPath("/projects/app");
		await bridge.forgetProject("/projects/app");
		await bridge.prepareWorkspace(target);
		await bridge.sessionsCreate(input);
		await bridge.sessionsActivate("session-id");
		await bridge.sessionsList({ target });
		await bridge.userInstructionsGet();
		await bridge.userInstructionsSave("rules", "a".repeat(64));
		await bridge.archivedSessionsList({ query: "archived" });
		await bridge.archivedSessionRestore("session-id");
		await bridge.archivedSessionDelete("session-id");
		await bridge.sessionsRenameInTarget("session-id", "renamed", target);
		await bridge.sessionsArchiveInTarget("session-id", true, target);
		await bridge.sessionsDeleteInTarget(["session-id"], target);
		await bridge.sessionPin("session-id", true);
		await bridge.sidebarSetWidth(320);
		await bridge.panelSetWidth(400);
		await bridge.chatSend({ sessionId: "session-id", text: "message" });
		await bridge.chatReplaceUserMessage({ sessionId: "session-id", inputSeq: 7, text: "edited" });
		await bridge.mcpServerUpsert("docs", { type: "stdio", command: "npx" });
		await bridge.mcpServerRemove("docs");
		await bridge.mcpServerDetail("docs");
		await bridge.mcpReload();
		await bridge.skillUpsert({ name: "demo", description: "", body: "" });
		await bridge.skillRemove("/path/SKILL.md");
		await bridge.skillDetail("/path/SKILL.md");
		await bridge.skillImport();

		expect(electronMock.invoke.mock.calls).toEqual([
			[IPC.appSelectProjectDialog],
			[IPC.appCreateProjectDialog, "project"],
			[IPC.appOpenProjectFolder, "/projects/app"],
			[IPC.appCopyProjectPath, "/projects/app"],
			[IPC.appForgetProject, "/projects/app"],
			[IPC.workspacePrepare, target],
			[IPC.sessionsCreate, input],
			[IPC.sessionsActivate, "session-id"],
			[IPC.sessionsList, { target }],
			[IPC.userInstructionsGet],
			[IPC.userInstructionsSave, "rules", "a".repeat(64)],
			[IPC.archivedSessionsList, { query: "archived" }],
			[IPC.archivedSessionRestore, "session-id"],
			[IPC.archivedSessionDelete, "session-id"],
			[IPC.sessionsRenameInTarget, "session-id", "renamed", target],
			[IPC.sessionsArchiveInTarget, "session-id", true, target],
			[IPC.sessionsDeleteInTarget, ["session-id"], target],
			[IPC.sessionPin, "session-id", true],
			[IPC.sidebarSetWidth, 320],
			[IPC.panelSetWidth, 400],
			[IPC.chatSend, { sessionId: "session-id", text: "message" }],
			[IPC.chatReplaceUserMessage, { sessionId: "session-id", inputSeq: 7, text: "edited" }],
			[IPC.mcpServerUpsert, "docs", { type: "stdio", command: "npx" }],
			[IPC.mcpServerRemove, "docs"],
			[IPC.mcpServerDetail, "docs"],
			[IPC.mcpReload],
			[IPC.skillUpsert, { name: "demo", description: "", body: "" }, undefined],
			[IPC.skillRemove, "/path/SKILL.md"],
			[IPC.skillDetail, "/path/SKILL.md"],
			[IPC.skillImport],
		]);
	});
});

describe("DesktopHost multi-root workspace", () => {
	it("registers all folders and carries roots through targets, snapshots and sessions", async () => {
		const input = await fixture();
		const primary = await projectDirectory(input, "primary");
		const secondary = await projectDirectory(input, "secondary");
		await writeFile(join(secondary, "from-secondary.txt"), "hello");
		const { host } = await openHost(input);

		const selection = await host.registerProject(primary, "multi", [primary, secondary]);
		expect(selection.project).toEqual({ root: primary, name: "multi", roots: [primary, secondary] });
		expect(selection.recentProjects[0]?.roots).toEqual([primary, secondary]);

		const snapshot = await host.prepareWorkspace({ kind: "project", root: primary, roots: [primary, secondary] });
		expect(snapshot.root).toBe(primary);
		expect(snapshot.roots).toEqual([primary, secondary]);
		expect(snapshot.target).toEqual({ kind: "project", root: primary, roots: [primary, secondary] });

		const session = await host.createSession({
			target: { kind: "project", root: primary, roots: [primary, secondary] },
		});
		expect(session.session.meta.roots).toEqual([primary, secondary]);
		expect(await host.workspaceList("root:2/")).toEqual(
			expect.arrayContaining([expect.objectContaining({ path: "root:2/from-secondary.txt" })]),
		);
		expect((await DesktopStore.open(input.userDataDir)).recentProjects()[0]?.roots).toEqual([primary, secondary]);
	});
});
