// @vitest-environment jsdom
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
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
	vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});

const catalog = {
	providers: [
		{
			name: "mock",
			models: [
				{ id: "mock-model", name: "Mock Model", contextWindow: 128_000, reasoning: true, input: ["text"] },
				{
					id: "second-model",
					name: "Second Model",
					contextWindow: 1_000_000,
					reasoning: true,
					input: ["text", "image"],
					capabilities: ["web-search"],
				},
			],
		},
	],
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

function makeSession(models: ModelCatalog): SessionView {
	const meta = {
		id: "session-model-picker",
		title: "模型选择器测试",
		updatedAt: new Date().toISOString(),
		createdAt: new Date().toISOString(),
		projectRoot: "C:/project",
		approval: "ask",
		model: { provider: "mock", model: "mock-model" },
		effort: "off",
	} as unknown as SessionMeta;
	return {
		meta,
		readOnly: false,
		running: false,
		model: { provider: "mock", model: "mock-model" },
		effort: "off",
		approval: "ask",
		plan: false,
		metrics: {
			contextUsed: 32_000,
			cacheHitRate: 0.5,
			inputTokens: 2_400,
			outputTokens: 600,
			cacheReadTokens: 0,
			cacheWriteTokens: 0,
		},
		live: { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} },
		queued: 0,
		models,
	} as unknown as SessionView;
}

function installBridge(): {
	readonly sessionSelectModel: ReturnType<typeof vi.fn>;
	readonly sessionSelectEffort: ReturnType<typeof vi.fn>;
} {
	const sessionSelectModel = vi.fn().mockResolvedValue({ ok: true, value: undefined });
	const sessionSelectEffort = vi.fn().mockResolvedValue({ ok: true, value: undefined });
	const base: Record<string, unknown> = {
		sessionSelectModel,
		sessionSelectEffort,
		sessionsChanges: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		sessionsChangeStats: vi.fn().mockResolvedValue({ ok: true, value: { files: 0, added: 0, removed: 0 } }),
		gitWorkspaceStatus: vi.fn().mockResolvedValue({ ok: true, value: { staged: [], unstaged: [], untracked: [] } }),
		gitBranches: vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }),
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
	return { sessionSelectModel, sessionSelectEffort };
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

function renderChat(models: ModelCatalog = catalog): void {
	const session = makeSession(models);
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

describe("Composer 尾栏模型胶囊与思考强度胶囊（Loopline 1:1）", () => {
	it("模型胶囊显示 provider-mark + 模型名，强度胶囊显示当前档位；未打开时不渲染浮层", () => {
		installBridge();
		renderChat();
		const modelPill = document.querySelector<HTMLButtonElement>(".composer-foot .pill-btn.model-pill");
		expect(modelPill).not.toBeNull();
		expect(modelPill?.querySelector(".provider-mark")?.textContent).toBe("M");
		expect(modelPill?.textContent).toContain("Mock Model");
		expect(modelPill?.getAttribute("aria-haspopup")).toBe("dialog");
		expect(modelPill?.getAttribute("aria-expanded")).toBe("false");

		const effortPill = document.querySelector<HTMLButtonElement>(".composer-foot .pill-btn.effort-pill");
		expect(effortPill).not.toBeNull();
		expect(effortPill?.textContent).toBe("推理关闭");
		expect(effortPill?.getAttribute("data-level")).toBe("off");
		expect(document.querySelector(".model-picker")).toBeNull();
		expect(document.querySelector(".effort-panel")).toBeNull();
	});

	it("模型胶囊打开 Scalable Model Picker：搜索过滤、回车切换、选中后关闭", async () => {
		const bridge = installBridge();
		renderChat();
		fireEvent.click(document.querySelector<HTMLButtonElement>(".pill-btn.model-pill")!);

		const panel = document.querySelector<HTMLDivElement>(".model-picker");
		expect(panel).not.toBeNull();
		expect(panel?.getAttribute("role")).toBe("dialog");
		expect(panel?.querySelector(".mp-search input")?.getAttribute("placeholder")).toBe("搜索 1 个供应商、2 个模型…");
		// 默认落在当前模型所属供应商：标记 + mock · 2 个模型
		expect(panel?.querySelector(".mp-list-head .provider-mark")?.textContent).toBe("M");
		expect(panel?.querySelector(".mp-list-head")?.textContent).toBe("Mmock · 2 个模型");
		expect(panel?.querySelectorAll(".mp-row")).toHaveLength(2);
		expect(panel?.querySelector(".mp-row.is-selected .mp-name")?.textContent).toBe("Mock Model");

		const input = panel!.querySelector<HTMLInputElement>(".mp-search input")!;
		fireEvent.change(input, { target: { value: "second" } });
		expect(panel?.querySelector(".mp-list-head")?.textContent).toBe("搜索结果 · 1 个模型");
		const rows = panel!.querySelectorAll<HTMLButtonElement>(".mp-row");
		expect(rows).toHaveLength(1);
		expect(rows[0]?.textContent).toContain("Second Model");
		expect(rows[0]?.textContent).toContain("联网 · 多模态 · 推理 · 1M");

		fireEvent.keyDown(input, { key: "Enter" });
		await waitFor(() => expect(bridge.sessionSelectModel).toHaveBeenCalledWith("mock", "second-model"));
		expect(document.querySelector(".model-picker")).toBeNull();
	});

	it("模型胶囊支持 ↑↓ 与 Esc 关闭，侧栏可切到全部模型", () => {
		installBridge();
		renderChat();
		const trigger = document.querySelector<HTMLButtonElement>(".pill-btn.model-pill")!;
		fireEvent.click(trigger);
		const panel = document.querySelector<HTMLDivElement>(".model-picker")!;
		const input = panel.querySelector<HTMLInputElement>(".mp-search input")!;
		const navs = Array.from(panel.querySelectorAll<HTMLButtonElement>(".mp-nav-item"));
		const allButton = navs.find((button) => button.textContent?.includes("全部模型"));
		fireEvent.click(allButton!);
		expect(panel.querySelector(".mp-list-head")?.textContent).toBe("全部模型 · 2 个模型");
		fireEvent.keyDown(input, { key: "ArrowDown" });
		fireEvent.keyDown(input, { key: "ArrowUp" });
		expect(panel.querySelector(".mp-row.is-active")?.textContent).toContain("Mock Model");
		fireEvent.keyDown(window, { key: "Escape" });
		expect(document.querySelector(".model-picker")).toBeNull();
		expect(document.activeElement).toBe(trigger);
	});

	it("强度胶囊打开 Loopline Effort Slider：显示档位轨道与刻度，切换档位后调用 sessionSelectEffort", async () => {
		const bridge = installBridge();
		renderChat();
		fireEvent.click(document.querySelector<HTMLButtonElement>(".pill-btn.effort-pill")!);

		const panel = document.querySelector<HTMLDivElement>(".effort-panel");
		expect(panel).not.toBeNull();
		expect(panel?.getAttribute("role")).toBe("dialog");
		expect(panel?.querySelector(".effort-header h2")?.textContent).toBe("思考强度");
		expect(panel?.querySelector(".effort-header output")?.textContent).toBe("推理关闭");
		expect(panel?.querySelectorAll(".effort-dots i")).toHaveLength(7);
		expect(panel?.querySelector(".effort-energy canvas")?.getAttribute("width")).toBe("720");

		const range = panel!.querySelector<HTMLInputElement>('input[type="range"]')!;
		expect(range.max).toBe("6");
		expect(range.value).toBe("0");
		fireEvent.change(range, { target: { value: "3" } });
		await waitFor(() => expect(bridge.sessionSelectEffort).toHaveBeenCalledWith("medium"));
		expect(panel?.querySelector(".effort-header output")?.textContent).toBe("中");
		expect(panel?.querySelector(".effort-track")?.getAttribute("data-level")).toBe("medium");

		fireEvent.keyDown(window, { key: "Escape" });
		expect(document.querySelector(".effort-panel")).toBeNull();
	});

	it("模型只有 Off 一档时不显示思考强度胶囊", () => {
		const singleStep = {
			providers: [
				{
					name: "plain",
					models: [{ id: "plain-model", contextWindow: 64_000, reasoning: false, input: ["text"] }],
				},
			],
		} as unknown as ModelCatalog;
		installBridge();
		renderChat(singleStep);
		expect(document.querySelector(".pill-btn.model-pill")).not.toBeNull();
		expect(document.querySelector(".pill-btn.effort-pill")).toBeNull();
	});
});
