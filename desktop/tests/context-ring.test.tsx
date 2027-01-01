// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useEffect, useRef, type JSX, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ModelCatalog } from "@moros/core";
import type { SessionMeta } from "@moros/core";
import type { AppSnapshot, DesktopBridge, ProjectSnapshot, SessionView } from "../src/shared/contract.ts";
import { AppProvider, useApp, type Action } from "../src/store/state.tsx";
import { ConfirmProvider } from "../src/components/ConfirmDialog.tsx";
import { I18nProvider } from "../src/i18n/index.tsx";
import { ChatPage } from "../src/views/ChatPage.tsx";
import { WorkbenchShell } from "../src/components/WorkbenchShell.tsx";

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

beforeEach(() => {
	window.localStorage.clear();
	vi.stubGlobal(
		"ResizeObserver",
		class ResizeObserver {
			observe(): void {}
			unobserve(): void {}
			disconnect(): void {}
		},
	);
});

const catalog = {
	providers: [{ name: "mock", models: [{ id: "mock-model", contextWindow: 128_000 }] }],
} as unknown as ModelCatalog;

const app = {
	version: "test",
	platform: "win32",
	taskRoot: "C:/tasks",
	recentProjects: [{ root: "C:/project", name: "project" }],
	sidebarWidth: 240,
	panelWidth: 420,
	pinnedSessionIds: [],
} as unknown as AppSnapshot;

function makeProject(session: SessionView, models: ModelCatalog): ProjectSnapshot {
	return {
		root: "C:/project",
		name: "project",
		target: { kind: "project", root: "C:/project" },
		recentProjects: [],
		trust: { required: false, decision: true, files: [], skillDirectories: [] },
		models,
		skills: [],
		mcp: [],
		warnings: [],
		session,
	} as unknown as ProjectSnapshot;
}

function makeSession(
	used: number,
	options: { readonly readOnly?: boolean | undefined; readonly models?: ModelCatalog | undefined } = {},
): SessionView {
	const meta = {
		id: "session-1234567890",
		title: "上下文测试会话",
		updatedAt: new Date().toISOString(),
		createdAt: new Date().toISOString(),
		projectRoot: "C:/project",
		approval: "ask",
		model: { provider: "mock", model: "mock-model" },
		effort: "off",
	} as unknown as SessionMeta;
	return {
		meta,
		readOnly: options.readOnly === true,
		running: false,
		model: { provider: "mock", model: "mock-model" },
		effort: "off",
		approval: "ask",
		plan: false,
		metrics: {
			contextUsed: used,
			cacheHitRate: 0.5,
			inputTokens: 2_400,
			outputTokens: 600,
			cacheReadTokens: 21_000,
			cacheWriteTokens: 0,
		},
		live: { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} },
		queued: 0,
	} as unknown as SessionView;
}

function installBridge(gitBranchesImpl?: ReturnType<typeof vi.fn>): void {
	const base: Record<string, unknown> = {
		sessionsChanges: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		sessionsChangeStats: vi.fn().mockResolvedValue({ ok: true, value: { files: 0, added: 0, removed: 0 } }),
		gitWorkspaceStatus: vi.fn().mockResolvedValue({ ok: true, value: { staged: [], unstaged: [], untracked: [] } }),
		gitBranches:
			gitBranchesImpl ?? vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }),
		traceGet: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		workspaceList: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		workspaceSearch: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		panelSetWidth: vi.fn().mockResolvedValue({ ok: true, value: 420 }),
		copyText: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		windowState: vi.fn().mockResolvedValue({ ok: true, value: { maximized: false, fullScreen: false } }),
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
}

function Seed({ actions }: { readonly actions: readonly Action[] }): null {
	const { dispatch } = useApp();
	const ran = useRef(false);
	useEffect(() => {
		if (ran.current) return;
		ran.current = true;
		for (const action of actions) dispatch(action);
	}, [actions, dispatch]);
	return null;
}

function Providers({
	children,
	actions,
}: {
	readonly children: ReactNode;
	readonly actions: readonly Action[];
}): JSX.Element {
	return (
		<AppProvider>
			<I18nProvider choice="zh-CN">
				<Seed actions={actions} />
				<ConfirmProvider>{children}</ConfirmProvider>
			</I18nProvider>
		</AppProvider>
	);
}

function renderChat(options: {
	readonly used: number;
	readonly readOnly?: boolean | undefined;
	readonly models?: ModelCatalog | undefined;
}): void {
	const models = options.models ?? catalog;
	const session = makeSession(options.used, { readOnly: options.readOnly, models });
	const actions: Action[] = [
		{ type: "init", app: { ...app, project: makeProject(session, models) } as unknown as AppSnapshot },
		{
			type: "events",
			sessionId: session.meta.id,
			page: { events: [], revisionSeq: 1, lastSeq: 0 },
		} as unknown as Action,
		{ type: "sidebar", open: true },
	];
	render(
		<Providers actions={actions}>
			<WorkbenchShell>
				<ChatPage />
			</WorkbenchShell>
		</Providers>,
	);
}

function ringButton(): HTMLButtonElement {
	const ring = document.querySelector<HTMLButtonElement>(".context-ring-trigger");
	if (ring === null) throw new Error("context ring trigger not found");
	return ring;
}

describe("ChatPage 上下文环形按钮（Composer 尾栏）与信息 popover 集成", () => {
	it("顶栏只保留搜索→工作台，上下文环形移入输入框右下角，命中模型按百分比绘制", () => {
		installBridge();
		renderChat({ used: 32_000, readOnly: true });

		const buttons = Array.from(document.querySelectorAll<HTMLButtonElement>(".main-bar-right > button"));
		expect(buttons).toHaveLength(2);
		expect(buttons[0]?.getAttribute("aria-label")).toBe("搜索对话");
		expect(buttons[1]?.getAttribute("aria-label")).toBe("工作台");
		expect(document.querySelector(".main-bar-right .context-ring-trigger")).toBeNull();
		expect(document.querySelector(".usage-pill")).toBeNull();
		expect(document.querySelector(".main-bar-left .pill")).toBeNull();

		const ring = ringButton();
		expect(ring.closest(".composer .cf-right")).toBeTruthy();
		expect(ring.getAttribute("aria-haspopup")).toBe("dialog");
		expect(ring.getAttribute("aria-expanded")).toBe("false");
		expect(ring.getAttribute("aria-label")).toBe("上下文已用 25%（32,000 / 128,000 tokens）");
		expect(ring.getAttribute("data-tooltip")).toBe(ring.getAttribute("aria-label"));

		const svg = ring.querySelector("svg.context-ring");
		expect(svg?.getAttribute("width")).toBe("20");
		expect(svg?.getAttribute("height")).toBe("20");
		expect(svg?.querySelector(".context-ring-track")?.getAttribute("r")).toBe("8");
		expect(svg?.querySelector(".context-ring-track")?.getAttribute("stroke-width")).toBe("2");
		const fill = svg?.querySelector(".context-ring-fill");
		expect(fill?.hasAttribute("pathLength") ? fill?.getAttribute("pathLength") : fill?.getAttribute("pathlength")).toBe(
			"100",
		);
		expect(fill?.getAttribute("stroke-dashoffset")).toBe("75");
		expect(fill?.classList.contains("tone-brand")).toBe(true);

		fireEvent.pointerDown(ring);
		fireEvent.click(ring);
		expect(screen.getByRole("dialog", { name: "会话信息" })).toBeTruthy();
		expect(ring.getAttribute("aria-expanded")).toBe("true");
		expect(screen.getByText("只读会话")).toBeTruthy();
		expect(screen.getByText("session-1234")).toBeTruthy();
		expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("25");
	});

	it("阈值与四舍五入在顶栏 tooltip 与 popover 中一致", () => {
		installBridge();
		const cases = [
			{ used: 960, tone: "brand", percent: "1%", offset: "99" },
			{ used: 102_400, tone: "warn", percent: "80%", offset: "20" },
			{ used: 121_600, tone: "danger", percent: "95%", offset: "5" },
		] as const;
		for (const item of cases) {
			renderChat({ used: item.used });
			const ring = ringButton();
			expect(ring.getAttribute("aria-label")).toContain(`上下文已用 ${item.percent}`);
			const fill = ring.querySelector(".context-ring-fill");
			expect(fill?.getAttribute("stroke-dashoffset")).toBe(item.offset);
			expect(fill?.classList.contains(`tone-${item.tone}`)).toBe(true);
			fireEvent.pointerDown(ring);
			fireEvent.click(ring);
			expect(document.querySelector(".session-info-percent")?.textContent).toBe(item.percent);
			expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe(item.percent.replace("%", ""));
			cleanup();
			installBridge();
		}
	});

	it("未知模型/无窗口时只画轨道，tooltip 与 aria-label 只显示已用 tokens 且不含百分比；popover 不显示进度条", async () => {
		const gitBranches = vi.fn().mockRejectedValue(new Error("not a git repository"));
		installBridge(gitBranches);
		const noWindowCatalog = {
			providers: [{ name: "mock", models: [{ id: "mock-model", contextWindow: 0 }] }],
		} as unknown as ModelCatalog;
		renderChat({ used: 500, models: noWindowCatalog });

		const ring = ringButton();
		expect(ring.querySelector(".context-ring-track")).toBeTruthy();
		expect(ring.querySelector(".context-ring-fill")).toBeNull();
		expect(ring.getAttribute("aria-label")).toBe("上下文已用 500 tokens");
		expect(ring.getAttribute("aria-label")).not.toContain("%");
		expect(ring.getAttribute("data-tooltip")).toBe("上下文已用 500 tokens");

		fireEvent.pointerDown(ring);
		fireEvent.click(ring);
		expect(screen.getByRole("dialog", { name: "会话信息" })).toBeTruthy();
		expect(screen.queryByRole("progressbar")).toBeNull();
		expect(document.querySelector(".session-info-percent")).toBeNull();
		expect(screen.getByText("已用")).toBeTruthy();
		expect(screen.getByText("500 tokens")).toBeTruthy();
		expect(screen.getByText("50%")).toBeTruthy();
		expect(screen.getByText("暂无待办")).toBeTruthy();
		expect(screen.getByText("暂无子任务")).toBeTruthy();
		expect(screen.getByText("project")).toBeTruthy();
		expect(document.querySelector(".session-info-workspace-path")?.getAttribute("data-tooltip")).toBe("C:/project");
		await waitFor(() => expect(gitBranches).toHaveBeenCalledWith("C:/project"));
		await waitFor(() => expect(document.querySelector(".session-info-branch")?.textContent).toBe("—"));

		// 再次点击触发按钮：pointerdown 被阻止，不会先被外点关闭导致 click 重新打开。
		fireEvent.pointerDown(ring);
		fireEvent.click(ring);
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(ring.getAttribute("aria-expanded")).toBe("false");
	});

	it("打开 popover 后 Esc 关闭并归还焦点，同时不会误关已打开的工作台", () => {
		installBridge();
		renderChat({ used: 32_000 });
		const buttons = Array.from(document.querySelectorAll<HTMLButtonElement>(".main-bar-right > button"));
		const workbench = buttons[1]!;
		fireEvent.click(workbench);
		expect(workbench.getAttribute("aria-pressed")).toBe("true");

		const ring = ringButton();
		fireEvent.pointerDown(ring);
		fireEvent.click(ring);
		const dialog = screen.getByRole("dialog", { name: "会话信息" });
		expect(document.activeElement).toBe(dialog);
		fireEvent.keyDown(window, { key: "Escape" });
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(document.activeElement).toBe(ring);
		expect(workbench.getAttribute("aria-pressed")).toBe("true");
	});
});
