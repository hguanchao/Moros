// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useEffect, type JSX, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { SessionMeta } from "@moros/core";
import type { AppSnapshot, DesktopBridge, ProjectSnapshot, SessionView } from "../src/shared/contract.ts";
import { AppProvider, useApp, type Action } from "../src/store/state.tsx";
import { ConfirmProvider } from "../src/components/ConfirmDialog.tsx";
import { ChatPage } from "../src/views/ChatPage.tsx";
import { FilesPage } from "../src/views/FilesPage.tsx";
import { ChangesPage } from "../src/views/ChangesPage.tsx";
import { WorkbenchShell } from "../src/components/WorkbenchShell.tsx";
import { workbenchStorageKey } from "../src/utils/workbench.ts";

const DEFAULT_WIDTH = 560;
let mockContainerWidth = DEFAULT_WIDTH;
let activeObservers: Array<{ cb: ResizeObserverCallback; targets: Set<Element> }> = [];

class MockResizeObserver {
	private readonly entry: { cb: ResizeObserverCallback; targets: Set<Element> };
	constructor(cb: ResizeObserverCallback) {
		this.entry = { cb, targets: new Set<Element>() };
		activeObservers.push(this.entry);
	}
	observe(target: Element): void {
		// 与真实浏览器一致：observe 不同步触发回调，初值由 clientWidth 或后续 resize 通知给出。
		this.entry.targets.add(target);
	}
	unobserve(target: Element): void {
		this.entry.targets.delete(target);
	}
	disconnect(): void {
		this.entry.targets.clear();
		activeObservers = activeObservers.filter((item) => item !== this.entry);
	}
}

function setContainerWidth(width: number): void {
	mockContainerWidth = width;
	act(() => {
		for (const item of activeObservers) {
			for (const target of item.targets) {
				item.cb([{ target, contentRect: { width } as DOMRectReadOnly } as ResizeObserverEntry], {} as ResizeObserver);
			}
		}
	});
}

function setViewport(width: number, height = 820): void {
	window.innerWidth = width;
	window.innerHeight = height;
	act(() => {
		window.dispatchEvent(new Event("resize"));
	});
}

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	activeObservers = [];
	window.localStorage.clear();
});

beforeEach(() => {
	window.localStorage.clear();
	mockContainerWidth = 560;
	setViewport(1440, 900);
	vi.stubGlobal("ResizeObserver", MockResizeObserver);
	vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
		if (this.classList.contains("files-page") || this.classList.contains("changes-page")) return mockContainerWidth;
		return 0;
	});
});

function Seed({ actions }: { readonly actions: readonly Action[] }): null {
	const { dispatch } = useApp();
	useEffect(() => {
		for (const action of actions) dispatch(action);
	}, [dispatch, actions]);
	return null;
}

function Providers({
	children,
	actions = [],
}: {
	readonly children: ReactNode;
	readonly actions?: readonly Action[];
}): JSX.Element {
	return (
		<AppProvider>
			<Seed actions={actions} />
			<ConfirmProvider>{children}</ConfirmProvider>
		</AppProvider>
	);
}

function StoreControl({ dispatchRef }: { dispatchRef: { current: ((a: Action) => void) | undefined } }): null {
	const { dispatch } = useApp();
	dispatchRef.current = dispatch;
	return null;
}

const app = {
	version: "test",
	platform: "win32",
	taskRoot: "C:/tasks",
	recentProjects: [{ root: "C:/project", name: "project" }],
	sidebarWidth: 240,
	panelWidth: 420,
	pinnedSessionIds: [],
} as unknown as AppSnapshot;

const project = {
	root: "C:/project",
	name: "project",
	target: { kind: "project", root: "C:/project" },
	recentProjects: [],
	trust: { required: false, decision: true, files: [], skillDirectories: [] },
	models: { providers: [] },
	skills: [],
	mcp: [],
	warnings: [],
} as unknown as ProjectSnapshot;

function makeSession(id: string): SessionView {
	const meta = {
		id,
		title: `会话 ${id}`,
		updatedAt: new Date().toISOString(),
		createdAt: new Date().toISOString(),
		projectRoot: "C:/project",
		approval: "ask",
		model: { provider: "test", model: "test" },
		effort: "off",
	} as unknown as SessionMeta;
	return {
		meta,
		readOnly: false,
		running: false,
		effort: "off",
		approval: "ask",
		plan: false,
		metrics: { contextUsed: 1200, inputTokens: 2000, outputTokens: 400, cacheHitRate: 0.5 },
		live: { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} },
		queued: 0,
	} as unknown as SessionView;
}

const sessionA = makeSession("session-a");
const sessionB = makeSession("session-b");

function eventsSeed(id: string): Action {
	return { type: "events", sessionId: id, page: { events: [], revisionSeq: 1, lastSeq: 0 } } as unknown as Action;
}

interface MockBridge {
	sessionsChanges: ReturnType<typeof vi.fn>;
	sessionsChangeStats: ReturnType<typeof vi.fn>;
	workspaceList: ReturnType<typeof vi.fn>;
	workspaceRead: ReturnType<typeof vi.fn>;
	copyText: ReturnType<typeof vi.fn>;
	revealWorkspaceFile: ReturnType<typeof vi.fn>;
	[key: string]: unknown;
}

function installBridge(): MockBridge {
	const base: MockBridge = {
		sessionsChanges: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		sessionsChangeStats: vi.fn().mockResolvedValue({ ok: true, value: { files: 0, added: 0, removed: 0 } }),
		gitWorkspaceStatus: vi.fn().mockResolvedValue({ ok: true, value: { staged: [], unstaged: [], untracked: [] } }),
		gitBranches: vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }),
		traceGet: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		workspaceList: vi.fn().mockImplementation((path: string) =>
			Promise.resolve({
				ok: true,
				value:
					path === ""
						? [{ name: "docs", path: "docs", kind: "directory" }]
						: [{ name: "a.md", path: "docs/a.md", kind: "file", bytes: 12 }],
			}),
		),
		workspaceRead: vi.fn().mockResolvedValue({
			ok: true,
			value: { path: "docs/a.md", bytes: 12, mtimeMs: 0, text: "hello workbench", binary: false, truncated: false },
		}),
		workspaceSearch: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		panelSetWidth: vi.fn().mockResolvedValue({ ok: true, value: 420 }),
		modelsList: vi.fn().mockResolvedValue({ ok: true, value: { providers: [] } }),
		copyText: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		revealWorkspaceFile: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
	};
	const proxy = new Proxy(base, {
		get(target, prop: string | symbol) {
			if (typeof prop !== "string" || prop === "then" || prop === "catch" || prop === "finally") return undefined;
			if (prop in target) return target[prop];
			const fallback = vi.fn().mockResolvedValue({ ok: true, value: undefined });
			target[prop] = fallback;
			return fallback;
		},
	});
	vi.stubGlobal("moros", proxy as unknown as DesktopBridge);
	return base;
}

function renderChat(initialSession: SessionView = sessionA): {
	readonly container: HTMLElement;
	readonly dispatchRef: { current: ((a: Action) => void) | undefined };
	readonly unmount: () => void;
} {
	const dispatchRef: { current: ((a: Action) => void) | undefined } = { current: undefined };
	const view = render(
		<Providers
			actions={[
				{ type: "init", app: { ...app, project: { ...project, session: initialSession } } },
				eventsSeed(initialSession.meta.id),
				{ type: "sidebar", open: true },
			]}
		>
			<StoreControl dispatchRef={dispatchRef} />
			<WorkbenchShell>
				<ChatPage />
			</WorkbenchShell>
			<input data-testid="outside-input" />
		</Providers>,
	);
	return { container: view.container, dispatchRef, unmount: view.unmount };
}

describe("ChatPage 右侧资源工作台集成（4.2 / 4.4 / 4.6 / 4.7）", () => {
	it("默认收起，面板与左侧页面列在 main-body 内并列，main-bar 只属于对话列", () => {
		installBridge();
		const { container } = render(
			<Providers
				actions={[
					{ type: "init", app: { ...app, project: { ...project, session: sessionA } } },
					eventsSeed(sessionA.meta.id),
					{ type: "sidebar", open: true },
				]}
			>
				<WorkbenchShell>
					<ChatPage />
				</WorkbenchShell>
			</Providers>,
		);
		const mainBody = container.querySelector(".main-body") as HTMLElement;
		const mainContent = container.querySelector(".main-content") as HTMLElement;
		const mainBar = container.querySelector(".main-bar") as HTMLElement;
		const chatPage = container.querySelector(".chat-page") as HTMLElement;
		expect(mainBar.parentElement).toBe(chatPage);
		expect(mainContent.contains(chatPage)).toBe(true);
		const aside = container.querySelector("aside.conv-workbench") as HTMLElement;
		expect(aside.parentElement).toBe(mainBody);
		expect(aside.classList.contains("is-collapsed")).toBe(true);
		expect(aside.hasAttribute("inert")).toBe(true);
		expect(mainContent.querySelector(".chat-column .composer")).not.toBeNull();
	});

	it("顶栏按钮展开/收起不丢标签，手动全屏 Esc 先回拆分再 Esc 收起，收起态不持久化全屏", () => {
		installBridge();
		const { container } = renderChat();
		const toggleButton = screen.getByRole("button", { name: "工作台" });
		expect(toggleButton.getAttribute("aria-pressed")).toBe("false");

		fireEvent.click(toggleButton);
		expect(toggleButton.getAttribute("aria-pressed")).toBe("true");
		const aside = container.querySelector("aside.conv-workbench") as HTMLElement;
		expect(aside.classList.contains("is-collapsed")).toBe(false);

		// 从启动器打开工作区文件；再点 + 新建空白标签，验证标签切换和全屏/Esc 行为
		fireEvent.click(screen.getByRole("button", { name: /打开代码与文档/ }));
		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		expect(screen.getByRole("tab", { name: "新标签页" }).getAttribute("aria-selected")).toBe("true");
		fireEvent.click(screen.getByRole("tab", { name: "文件" }));
		expect(screen.getByRole("tab", { name: "文件" }).getAttribute("aria-selected")).toBe("true");

		fireEvent.click(screen.getByRole("button", { name: "全屏" }));
		expect(aside.classList.contains("is-fullscreen")).toBe(true);
		expect(container.querySelector(".panel-resize-handle")).toBeNull();
		const savedWhileFullscreen = window.localStorage.getItem(workbenchStorageKey("session-a")) ?? "";
		expect(savedWhileFullscreen).not.toContain("fullscreen");

		// 第一次 Esc 只退出手动全屏回到拆分
		fireEvent.keyDown(document.body, { key: "Escape" });
		expect(aside.classList.contains("is-fullscreen")).toBe(false);
		expect(aside.classList.contains("is-collapsed")).toBe(false);
		expect(container.querySelector(".panel-resize-handle")).not.toBeNull();
		expect(toggleButton.getAttribute("aria-pressed")).toBe("true");

		// 第二次 Esc 收起工作台但保留 tabs/active 到 localStorage
		fireEvent.keyDown(document.body, { key: "Escape" });
		expect(aside.classList.contains("is-collapsed")).toBe(true);
		expect(toggleButton.getAttribute("aria-pressed")).toBe("false");
		expect(JSON.parse(window.localStorage.getItem(workbenchStorageKey("session-a")) ?? "{}")).toEqual({
			version: 1,
			open: false,
			tabs: ["files", "newtab:1"],
			active: "files",
		});

		// 顶栏再展开恢复到上次激活标签
		fireEvent.click(toggleButton);
		expect(aside.classList.contains("is-collapsed")).toBe(false);
		expect(screen.getByRole("tab", { name: "文件" }).getAttribute("aria-selected")).toBe("true");
	});

	it("按会话持久化并在卸载重挂（模拟刷新）后恢复，切会话互相隔离", () => {
		installBridge();
		window.localStorage.setItem(
			workbenchStorageKey("session-a"),
			JSON.stringify({ version: 1, open: true, tabs: ["changes", "trace"], active: "trace" }),
		);
		const first = renderChat(sessionA);
		expect(screen.getByRole("tab", { name: "变更" }).getAttribute("aria-selected")).toBe("false");
		expect(screen.getByRole("tab", { name: "轨迹" }).getAttribute("aria-selected")).toBe("true");
		first.unmount();

		// 重新挂载模拟刷新恢复
		const second = renderChat(sessionA);
		const traceTab = screen.getByRole("tab", { name: "轨迹" });
		expect(second.container.querySelector("aside.conv-workbench")).not.toBeNull();
		expect(traceTab.getAttribute("aria-selected")).toBe("true");
		expect(screen.getAllByRole("tab")).toHaveLength(2);

		// 切到会话 B 默认收起；在 B 打开文件标签不影响 A
		act(() => {
			second.dispatchRef.current?.({ type: "session", view: sessionB });
			second.dispatchRef.current?.(eventsSeed(sessionB.meta.id));
		});
		expect(container_isCollapsed(second)).toBe(true);
		expect(screen.queryAllByRole("tab")).toHaveLength(0);
		fireEvent.click(screen.getByRole("button", { name: "工作台" }));
		fireEvent.click(screen.getByRole("button", { name: /打开代码与文档/ }));
		expect(JSON.parse(window.localStorage.getItem(workbenchStorageKey("session-b")) ?? "{}")).toMatchObject({
			open: true,
			tabs: ["files"],
			active: "files",
		});
		expect(JSON.parse(window.localStorage.getItem(workbenchStorageKey("session-a")) ?? "{}")).toMatchObject({
			open: true,
			tabs: ["changes", "trace"],
			active: "trace",
		});
		second.unmount();
	});

	function container_isCollapsed(_result: unknown): boolean {
		return document.querySelector("aside.conv-workbench")?.classList.contains("is-collapsed") ?? false;
	}

	it("窄视口自动全屏覆盖 main-body 且不移动/重挂载对话列与输入框，拖宽自动回拆分；窄屏还原收起后拖宽不重开", () => {
		installBridge();
		const { container } = render(
			<Providers
				actions={[
					{ type: "init", app: { ...app, project: { ...project, session: sessionA } } },
					eventsSeed(sessionA.meta.id),
					{ type: "sidebar", open: true },
				]}
			>
				<WorkbenchShell>
					<ChatPage />
				</WorkbenchShell>
			</Providers>,
		);
		const aside = container.querySelector("aside.conv-workbench") as HTMLElement;
		// 760×520 下先展开工作台（默认收起态点击顶栏按钮）
		setViewport(760, 520);
		fireEvent.click(screen.getByRole("button", { name: "工作台" }));
		expect(aside.classList.contains("is-fullscreen")).toBe(true);
		expect(aside.parentElement).toBe(container.querySelector(".main-body"));
		const chatColumn = container.querySelector(".chat-column") as HTMLElement;
		const composerNode = container.querySelector(".composer") as HTMLElement;
		expect(chatColumn).not.toBeNull();
		expect(composerNode).not.toBeNull();

		// 拖宽满足拆分条件且用户未手动锁全屏 → 自动回到拆分
		setViewport(1440, 900);
		expect(aside.classList.contains("is-fullscreen")).toBe(false);
		expect(aside.classList.contains("is-collapsed")).toBe(false);

		// 再次变窄进入自动全屏后点“还原” → 收起工作台，之后变宽也不自动重开
		setViewport(900, 600);
		expect(aside.classList.contains("is-fullscreen")).toBe(true);
		fireEvent.click(screen.getByRole("button", { name: "还原" }));
		expect(aside.classList.contains("is-collapsed")).toBe(true);
		setViewport(1440, 900);
		expect(aside.classList.contains("is-collapsed")).toBe(true);

		// 全程同一个对话列与输入区 DOM 节点，没有重挂载
		expect(container.querySelector(".chat-column")).toBe(chatColumn);
		expect(container.querySelector(".composer")).toBe(composerNode);
	});

	it("Esc 避让输入焦点、已打开菜单与顶栏搜索；搜索开关与顶栏开关行为自洽", () => {
		installBridge();
		const { container } = render(
			<Providers
				actions={[
					{ type: "init", app: { ...app, project: { ...project, session: sessionA } } },
					eventsSeed(sessionA.meta.id),
					{ type: "sidebar", open: true },
				]}
			>
				<WorkbenchShell>
					<ChatPage />
				</WorkbenchShell>
				<input data-testid="outside-input" />
			</Providers>,
		);
		const aside = container.querySelector("aside.conv-workbench") as HTMLElement;
		fireEvent.click(screen.getByRole("button", { name: "工作台" }));
		expect(aside.classList.contains("is-collapsed")).toBe(false);

		// 1) 输入框焦点按 Esc 不收起
		const input = screen.getByTestId("outside-input");
		input.focus();
		fireEvent.keyDown(input, { key: "Escape" });
		expect(aside.classList.contains("is-collapsed")).toBe(false);

		// 2) 展开面板已自动带一个「新标签页」；+ 直接再建一个、不弹菜单；标签右键菜单打开时按 Esc 只关菜单
		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		expect(screen.queryByRole("menu")).toBeNull();
		const newTabs = screen.getAllByRole("tab", { name: "新标签页" });
		expect(newTabs).toHaveLength(2);
		expect(newTabs[1]?.getAttribute("aria-selected")).toBe("true");
		fireEvent.contextMenu(newTabs[1] as HTMLElement);
		expect(screen.getByRole("menu")).toBeTruthy();
		fireEvent.keyDown(window, { key: "Escape" });
		expect(screen.queryByRole("menu")).toBeNull();
		expect(aside.classList.contains("is-collapsed")).toBe(false);

		// 3) 从新标签页打开文件（替换新标签页）；顶栏搜索打开时若工作台开着则收起并保留标签；再次点工作台会关闭搜索并恢复
		fireEvent.click(screen.getByRole("button", { name: /打开代码与文档/ }));
		fireEvent.click(screen.getByRole("button", { name: "搜索对话" }));
		expect(aside.classList.contains("is-collapsed")).toBe(true);
		expect(screen.getByRole("button", { name: "工作台" }).getAttribute("aria-pressed")).toBe("false");
		fireEvent.keyDown(window, { key: "Escape" });
		expect(aside.classList.contains("is-collapsed")).toBe(true);

		fireEvent.click(screen.getByRole("button", { name: "工作台" }));
		expect(aside.classList.contains("is-collapsed")).toBe(false);
		expect(screen.getByRole("tab", { name: "文件" }).getAttribute("aria-selected")).toBe("true");
	});

	it("全屏切换不丢草稿输入值（通过 store draft 与 DOM 引用同时验证）", () => {
		installBridge();
		const { container } = render(
			<Providers
				actions={[
					{ type: "init", app: { ...app, project: { ...project, session: sessionA } } },
					eventsSeed(sessionA.meta.id),
					{ type: "sidebar", open: true },
					{ type: "draft-text", text: "保留我的草稿" },
				]}
			>
				<WorkbenchShell>
					<ChatPage />
				</WorkbenchShell>
			</Providers>,
		);
		const draftBefore = container.textContent;
		expect(draftBefore).toContain("保留我的草稿");
		fireEvent.click(screen.getByRole("button", { name: "工作台" }));
		fireEvent.click(screen.getByRole("button", { name: "全屏" }));
		expect(container.querySelector("aside.conv-workbench")?.classList.contains("is-fullscreen")).toBe(true);
		expect(container.textContent).toContain("保留我的草稿");
		fireEvent.click(screen.getByRole("button", { name: "还原" }));
		expect(container.querySelector("aside.conv-workbench")?.classList.contains("is-fullscreen")).toBe(false);
		expect(container.textContent).toContain("保留我的草稿");
	});
});

describe("全应用常驻右侧面板", () => {
	function PageHost(): JSX.Element {
		const { state } = useApp();
		return (
			<WorkbenchShell>
				{state.page === "chat" ? <ChatPage /> : null}
				{state.page === "files" ? <FilesPage /> : null}
			</WorkbenchShell>
		);
	}

	it("新建任务页显示常驻展开/收起按钮，点击展开启动器，再点激活态按钮收起；面板顶栏不再有关闭按钮", () => {
		installBridge();
		const { container } = render(
			<Providers actions={[{ type: "init", app: { ...app, project } }]}>
				<PageHost />
			</Providers>,
		);
		const aside = container.querySelector("aside.conv-workbench") as HTMLElement;
		expect(aside.classList.contains("is-collapsed")).toBe(true);
		expect(container.querySelector(".new-task-stage")).not.toBeNull();
		fireEvent.click(screen.getByRole("button", { name: "展开右侧面板" }));
		expect(aside.classList.contains("is-collapsed")).toBe(false);
		expect(container.querySelector(".launcher-title")?.textContent).toBe("新标签页");
		// 新建任务视图：不显示会话资源与解释性副标题，只保留可用工具卡
		expect(container.querySelector(".launcher-tools")).not.toBeNull();
		expect(screen.getByRole("button", { name: "打开代码与文档" })).toBeTruthy();
		expect(container.querySelector(".launcher-rows")).toBeNull();
		expect(container.querySelector(".launcher-sub")).toBeNull();
		expect(container.querySelector(".launcher-head")).toBeNull();
		expect(container.querySelector(".launcher-group-label")).toBeNull();
		expect(container.querySelector(".launcher-tip")).toBeNull();
		// 展开后按钮不消失，切换为激活态的「收起右侧面板」；面板顶栏不再提供 X 关闭按钮
		expect(screen.queryByRole("button", { name: "展开右侧面板" })).toBeNull();
		expect(screen.queryByRole("button", { name: "关闭面板" })).toBeNull();
		const collapseButton = screen.getByRole("button", { name: "收起右侧面板" });
		expect(collapseButton.classList.contains("is-active")).toBe(true);
		expect(collapseButton.getAttribute("aria-pressed")).toBe("true");
		fireEvent.click(collapseButton);
		expect(aside.classList.contains("is-collapsed")).toBe(true);
		expect(screen.getByRole("button", { name: "展开右侧面板" })).toBeTruthy();
	});

	it("切换左侧页面时面板常驻并保留标签；非对话页收起后右上角出现展开按钮", () => {
		installBridge();
		const dispatchRef: { current: ((a: Action) => void) | undefined } = { current: undefined };
		const { container } = render(
			<Providers
				actions={[
					{ type: "init", app: { ...app, project: { ...project, session: sessionA } } },
					eventsSeed(sessionA.meta.id),
					{ type: "sidebar", open: true },
				]}
			>
				<StoreControl dispatchRef={dispatchRef} />
				<PageHost />
			</Providers>,
		);
		// 对话页：顶栏开关打开并打开文件标签
		fireEvent.click(screen.getByRole("button", { name: "工作台" }));
		fireEvent.click(screen.getByRole("button", { name: /打开代码与文档/ }));
		expect(screen.getByRole("tab", { name: "文件" }).getAttribute("aria-selected")).toBe("true");

		// 切到文件页：面板仍在，标签不丢
		act(() => {
			dispatchRef.current?.({ type: "page", page: "files" });
		});
		expect(container.querySelector(".files-page")).not.toBeNull();
		const aside = container.querySelector("aside.conv-workbench") as HTMLElement;
		expect(aside.classList.contains("is-collapsed")).toBe(false);
		expect(screen.getByRole("tab", { name: "文件" })).toBeTruthy();

		// 非对话页点右上角激活态「收起右侧面板」→ 按钮恢复为展开态；点击后重新展开
		fireEvent.click(screen.getByRole("button", { name: "收起右侧面板" }));
		expect(aside.classList.contains("is-collapsed")).toBe(true);
		fireEvent.click(screen.getByRole("button", { name: "展开右侧面板" }));
		expect(aside.classList.contains("is-collapsed")).toBe(false);
	});
});

describe("嵌入页面按面板容器宽切单双栏（4.5 / 7.1）", () => {
	it("FilesPage embedded：>=560 双栏并列，<560 单页切换与返回按钮", async () => {
		const bridge = installBridge();
		mockContainerWidth = 600;
		const onActiveFileChange = vi.fn();
		const { container } = render(
			<Providers actions={[{ type: "init", app: { ...app, project } }]}>
				<FilesPage embedded active onActiveFileChange={onActiveFileChange} />
			</Providers>,
		);
		const tree = container.querySelector(".file-tree-pane") as HTMLElement;
		const preview = container.querySelector(".file-preview-pane") as HTMLElement;
		// 双栏均可见（jsdom 中 hidden 属性决定显隐），且不带 is-single 修饰类
		expect(tree.hasAttribute("hidden")).toBe(false);
		expect(preview.hasAttribute("hidden")).toBe(false);
		expect(container.querySelector(".files-body")?.classList.contains("is-single")).toBe(false);
		expect(container.querySelector(".page-head")).toBeNull(); // 内嵌隐藏 PageHeader

		// 缩小容器宽到 320 → 单页（初始显示文件树），容器挂 is-single 使树/预览宽度切为 100%
		setContainerWidth(320);
		expect(tree.hasAttribute("hidden")).toBe(false);
		expect(preview.hasAttribute("hidden")).toBe(true);
		expect(container.querySelector(".files-body")?.classList.contains("is-single")).toBe(true);

		// 先等根目录异步加载出 docs 目录，再展开 docs 等子文件加载
		const docsDir = await screen.findByText("docs");
		fireEvent.click(docsDir);
		await waitFor(() => expect(bridge.workspaceList).toHaveBeenCalledWith("docs"));
		const fileButton = await screen.findByText("a.md");
		fireEvent.click(fileButton);
		expect(tree.hasAttribute("hidden")).toBe(true);
		expect(preview.hasAttribute("hidden")).toBe(false);
		await waitFor(() => expect(bridge.workspaceRead).toHaveBeenCalledWith("docs/a.md"));
		expect(screen.getByRole("button", { name: "返回" })).toBeTruthy();
		await waitFor(() => expect(onActiveFileChange).toHaveBeenLastCalledWith("a.md"));
		const headInfo = container.querySelector(".file-preview-head-info") as HTMLElement;
		expect([...(headInfo.children as HTMLCollectionOf<Element>)].map((child) => child.tagName)).toEqual([
			"BUTTON",
			"STRONG",
			"SMALL",
		]);
		expect(container.querySelector(".file-preview-head > .icon-close")).not.toBeNull();

		// 返回按钮回文件树（is-single 保持，树仍撑满容器）
		fireEvent.click(screen.getByRole("button", { name: "返回" }));
		expect(onActiveFileChange).toHaveBeenLastCalledWith(undefined);
		expect(tree.hasAttribute("hidden")).toBe(false);
		expect(preview.hasAttribute("hidden")).toBe(true);
		expect(container.querySelector(".files-body")?.classList.contains("is-single")).toBe(true);

		// 拖回 600px → 恢复双栏
		setContainerWidth(600);
		expect(tree.hasAttribute("hidden")).toBe(false);
		expect(preview.hasAttribute("hidden")).toBe(false);
	});

	it("FilesPage 文件预览按扩展名渲染代码语法高亮", async () => {
		const bridge = installBridge();
		bridge.workspaceList.mockImplementation((path: string) =>
			Promise.resolve({
				ok: true,
				value: path === "" ? [{ name: "package.json", path: "package.json", kind: "file", bytes: 24 }] : [],
			}),
		);
		bridge.workspaceRead.mockResolvedValue({
			ok: true,
			value: {
				path: "package.json",
				bytes: 24,
				mtimeMs: 0,
				text: '{\n  "name": "moros"\n}',
				binary: false,
				truncated: false,
			},
		});
		mockContainerWidth = 600;
		const { container } = render(
			<Providers actions={[{ type: "init", app: { ...app, project } }]}>
				<FilesPage embedded active />
			</Providers>,
		);
		fireEvent.click(await screen.findByText("package.json"));
		await waitFor(() => expect(bridge.workspaceRead).toHaveBeenCalledWith("package.json"));
		await waitFor(() => expect(container.querySelector(".code-view .hljs-attr")).not.toBeNull());
		expect(container.querySelector(".code-view .hljs-string")).not.toBeNull();
		expect((container.querySelector(".code-view") as HTMLElement).style.getPropertyValue("--line-number-digits")).toBe(
			"2",
		);
	});

	it("FilesPage embedded：新建任务未指定工作区时不展示默认任务根", () => {
		const bridge = installBridge();
		const tasksProject = {
			...project,
			root: "C:/tasks",
			name: "Moros",
			target: { kind: "tasks" },
		} as unknown as ProjectSnapshot;
		render(
			<Providers actions={[{ type: "init", app: { ...app, project: tasksProject } }]}>
				<FilesPage embedded active />
			</Providers>,
		);
		expect(screen.getByText("先打开一个工作区")).toBeTruthy();
		expect(screen.queryByText("Moros")).toBeNull();
		expect(screen.queryByText("空目录")).toBeNull();
		expect(bridge.workspaceList).not.toHaveBeenCalled();
	});

	it("ChangesPage embedded：snapshot <560 单页点文件只在面板内看 diff 并返回列表，>=560 双栏", async () => {
		const bridge = installBridge();
		const makeDiff = (path: string, text: string) => ({
			path,
			hunks: [
				{
					oldStart: 1,
					oldCount: 1,
					newStart: 1,
					newCount: 1,
					lines: [{ kind: "add" as const, oldLine: null, newLine: 1, text }],
				},
			],
			added: 1,
			removed: 0,
			binary: false,
		});
		bridge.sessionsChanges.mockResolvedValue({
			ok: true,
			value: [
				{ seq: 1, path: "src/a.ts", op: "modify", ts: "2026-12-26T00:00:00Z" },
				{ seq: 2, path: "src/b.ts", op: "create", ts: "2026-12-26T00:00:01Z" },
			],
		});
		bridge.sessionsChangeStats.mockResolvedValue({
			ok: true,
			value: { files: 2, added: 2, removed: 0 },
		});
		const diffGet = vi.fn().mockImplementation((seq: number) =>
			Promise.resolve({
				ok: true,
				value: makeDiff(seq === 1 ? "src/a.ts" : "src/b.ts", seq === 1 ? "aaa-new" : "bbb-new"),
			}),
		);
		(window.moros as unknown as Record<string, unknown>).diffGet = diffGet;

		mockContainerWidth = 320;
		const { container } = render(
			<Providers actions={[{ type: "init", app: { ...app, project: { ...project, session: sessionA } } }]}>
				<ChangesPage embedded active />
			</Providers>,
		);
		expect(container.querySelector(".page-head")).toBeNull();
		const list = container.querySelector(".change-list") as HTMLElement;
		const pane = container.querySelector(".diff-pane") as HTMLElement;
		expect(list).not.toBeNull();

		// 320px 初始显示列表，不请求 diff
		await waitFor(() => expect(bridge.sessionsChanges).toHaveBeenCalledWith("session-a"));
		expect(list.hasAttribute("hidden")).toBe(false);
		expect(pane.hasAttribute("hidden")).toBe(true);
		expect(diffGet).not.toHaveBeenCalled();

		// 点第一行 src/a.ts → 面板内展示 diff，顶栏含“返回列表”和路径，隐藏列表
		fireEvent.click(screen.getByText("src/a.ts").closest("button") as HTMLElement);
		await waitFor(() => expect(diffGet).toHaveBeenCalledWith(1));
		expect(list.hasAttribute("hidden")).toBe(true);
		expect(pane.hasAttribute("hidden")).toBe(false);
		expect(await screen.findByText("aaa-new")).toBeTruthy();
		expect(screen.getByRole("button", { name: "返回列表" })).toBeTruthy();
		expect(container.querySelector(".wb-detail-path")?.textContent).toContain("src/a.ts");

		// 点返回列表 → 回到列表，diff 详情隐藏
		fireEvent.click(screen.getByRole("button", { name: "返回列表" }));
		expect(list.hasAttribute("hidden")).toBe(false);
		expect(pane.hasAttribute("hidden")).toBe(true);

		// 拖到 600px → 双栏同时可见，且出现选中项 diff
		setContainerWidth(600);
		expect(list.hasAttribute("hidden")).toBe(false);
		expect(pane.hasAttribute("hidden")).toBe(false);
	});
});
