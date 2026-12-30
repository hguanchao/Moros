// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useEffect, type JSX, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { EventRecord, SessionMeta } from "@moros/core";
import type { AppSnapshot, DesktopBridge, ProjectSnapshot, SessionView } from "../src/shared/contract.ts";
import { AppProvider, useApp, type Action } from "../src/store/state.tsx";
import { ConfirmProvider } from "../src/components/ConfirmDialog.tsx";
import { WorkbenchShell } from "../src/components/WorkbenchShell.tsx";
import { ChatPage } from "../src/views/ChatPage.tsx";

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	window.localStorage.clear();
});

beforeEach(() => {
	window.localStorage.clear();
	window.innerWidth = 1440;
	window.innerHeight = 900;
	class MockResizeObserver {
		observe(): void {}
		unobserve(): void {}
		disconnect(): void {}
	}
	vi.stubGlobal("ResizeObserver", MockResizeObserver);
});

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

const session = {
	meta: {
		id: "session-summary",
		title: "摘要测试",
		updatedAt: "2026-12-30T00:00:10.000Z",
		createdAt: "2026-12-30T00:00:00.000Z",
		projectRoot: "C:/project",
		approval: "ask",
		model: { provider: "test", model: "test" },
		effort: "off",
	} as unknown as SessionMeta,
	readOnly: false,
	running: false,
	effort: "off",
	approval: "ask",
	plan: false,
	metrics: { contextUsed: 1200, inputTokens: 2000, outputTokens: 400, cacheHitRate: 0.5 },
	live: { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} },
	queued: 0,
} as unknown as SessionView;

const EVENTS: readonly EventRecord[] = [
	{
		seq: 1,
		ts: "2026-12-30T00:00:01.000Z",
		type: "tool.call",
		payload: { tool: "plan", args: { plan: "# 第一阶段\n\n1. 搭建场景\n2. 接入地形" }, toolCallId: "plan-a" },
	},
	{
		seq: 2,
		ts: "2026-12-30T00:00:02.000Z",
		type: "plan.approved",
		payload: { toolCallId: "plan-a", path: ".moros/plans/plan-1.md" },
	},
	{
		seq: 3,
		ts: "2026-12-30T00:00:03.000Z",
		type: "tool.call",
		payload: { tool: "plan", args: { plan: "# 第二阶段\n\n1. 增加作物\n2. 增加天气" }, toolCallId: "plan-b" },
	},
	{
		seq: 4,
		ts: "2026-12-30T00:00:04.000Z",
		type: "file.changed",
		payload: { path: "src/a.ts", op: "create", before: null, after: "a", snapshotId: "s1" },
	},
	{
		seq: 5,
		ts: "2026-12-30T00:00:05.000Z",
		type: "file.changed",
		payload: { path: "src/b.ts", op: "modify", before: "b", after: "bb", snapshotId: "s2" },
	},
	{
		seq: 6,
		ts: "2026-12-30T00:00:06.000Z",
		type: "tool.call",
		payload: { tool: "web_fetch", args: { url: "https://example.com/docs" }, toolCallId: "fetch-1" },
	},
	{
		seq: 7,
		ts: "2026-12-30T00:00:07.000Z",
		type: "tool.result",
		payload: { tool: "web_fetch", toolCallId: "fetch-1", result: "页面正文", isError: false },
	},
] as unknown as readonly EventRecord[];

function installBridge(): void {
	const diff = (path: string, text: string) => ({
		path,
		hunks: [
			{
				oldStart: 1,
				oldCount: 0,
				newStart: 1,
				newCount: 1,
				lines: [{ kind: "add" as const, oldLine: null, newLine: 1, text }],
			},
		],
		added: 1,
		removed: 0,
		binary: false,
	});
	const base: Record<string, unknown> = {
		sessionsChanges: vi.fn().mockResolvedValue({
			ok: true,
			value: [
				{ seq: 4, path: "src/a.ts", op: "create", ts: "2026-12-30T00:00:04.000Z" },
				{ seq: 5, path: "src/b.ts", op: "modify", ts: "2026-12-30T00:00:05.000Z" },
			],
		}),
		sessionsChangeStats: vi.fn().mockResolvedValue({ ok: true, value: { files: 2, added: 2, removed: 1 } }),
		diffGet: vi.fn().mockImplementation((seq: number) =>
			Promise.resolve({
				ok: true,
				value: diff(seq === 4 ? "src/a.ts" : "src/b.ts", seq === 4 ? "aaa-new" : "bbb-new"),
			}),
		),
		traceGet: vi.fn().mockResolvedValue({
			ok: true,
			value: [
				{
					id: "turn-1",
					index: 1,
					prompt: "实现功能",
					steps: [
						{
							id: "step-1",
							kind: "tool",
							title: "写入文件",
							status: "ok",
							tool: "write",
							argsObject: { path: "src/a.ts" },
						},
						{
							id: "step-2",
							kind: "tool",
							title: "运行构建",
							status: "ok",
							tool: "bash",
							argsObject: { command: "npm run build" },
						},
					],
				},
			],
		}),
		workspaceList: vi.fn().mockResolvedValue({ ok: true, value: [] }),
		workspaceRead: vi.fn().mockResolvedValue({
			ok: true,
			value: { path: "src/a.ts", bytes: 1, mtimeMs: 0, text: "a", binary: false, truncated: false },
		}),
		panelSetWidth: vi.fn().mockResolvedValue({ ok: true, value: 420 }),
		modelsList: vi.fn().mockResolvedValue({ ok: true, value: { providers: [] } }),
		copyText: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		revealWorkspaceFile: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		openExternal: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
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
	useEffect(() => {
		for (const action of actions) dispatch(action);
	}, [dispatch, actions]);
	return null;
}

function Providers({ children }: { readonly children: ReactNode }): JSX.Element {
	return (
		<AppProvider>
			<Seed
				actions={[
					{ type: "init", app: { ...app, project: { ...project, session } } },
					{
						type: "events",
						sessionId: "session-summary",
						page: { events: EVENTS, revisionSeq: 0, lastSeq: 7 },
					} as unknown as Action,
					{ type: "sidebar", open: true },
				]}
			/>
			<ConfirmProvider>{children}</ConfirmProvider>
		</AppProvider>
	);
}

function renderApp(): ReturnType<typeof render> {
	return render(
		<Providers>
			<WorkbenchShell>
				<ChatPage />
			</WorkbenchShell>
		</Providers>,
	);
}

describe("对话摘要与工作台详情", () => {
	it("摘要浮层按六类固定顺序展示最新内容，无底部操作行，多版本计划显示状态", async () => {
		installBridge();
		renderApp();
		fireEvent.click(screen.getByRole("button", { name: "摘要" }));
		const dialog = await screen.findByRole("dialog", { name: "摘要" });
		expect(within(dialog).getByText("共 2 次计划 · 第 2 次 · 待批准")).toBeTruthy();
		expect(within(dialog).getByText("计划")).toBeTruthy();
		expect(within(dialog).getByText("变更")).toBeTruthy();
		expect(within(dialog).getByText("产物")).toBeTruthy();
		expect(within(dialog).getByText("文件")).toBeTruthy();
		expect(within(dialog).getByText("来源")).toBeTruthy();
		await waitFor(() => expect(within(dialog).getByText("轨迹")).toBeTruthy());
		expect(dialog.querySelectorAll(".summary-section")).toHaveLength(6);
		expect(dialog.querySelector(".summary-foot")).toBeNull();
		// 计划只预览最新计划的步骤
		expect(within(dialog).getByText("增加作物")).toBeTruthy();
		expect(within(dialog).queryByText("搭建场景")).toBeNull();
	});

	it("点击标题查看全部 diff 卡片，点击单条只展示单个文件并可返回全部", async () => {
		installBridge();
		const { container } = renderApp();
		fireEvent.click(screen.getByRole("button", { name: "摘要" }));
		fireEvent.click(await screen.findByRole("button", { name: "查看全部变更" }));
		expect(screen.getByRole("tab", { name: "变更" }).getAttribute("aria-selected")).toBe("true");
		await waitFor(() => expect(container.querySelectorAll(".summary-change-card")).toHaveLength(2));
		expect(screen.queryByText("本次会话的变更")).toBeTruthy();
		expect(container.querySelector(".conv-wb-pane-changes .change-list")).toBeNull();
		await screen.findByText("bbb-new");

		fireEvent.click(screen.getByRole("button", { name: "摘要" }));
		const dialog = await screen.findByRole("dialog", { name: "摘要" });
		const changesSection = dialog.querySelectorAll(".summary-section")[1] as HTMLElement;
		fireEvent.click(within(changesSection).getAllByRole("button", { name: /src\/b\.ts/ })[0] as HTMLElement);
		expect(screen.getByText("变更 · 单个文件")).toBeTruthy();
		await waitFor(() => expect(container.querySelectorAll(".summary-change-card")).toHaveLength(1));
		await screen.findByText("bbb-new");
		fireEvent.click(screen.getByRole("button", { name: "查看全部" }));
		await waitFor(() => expect(container.querySelectorAll(".summary-change-card")).toHaveLength(2));
	});

	it("计划全部视图展示多版本列表与文档路径，单条步骤打开单个步骤详情", async () => {
		installBridge();
		renderApp();
		fireEvent.click(screen.getByRole("button", { name: "摘要" }));
		fireEvent.click(await screen.findByRole("button", { name: "查看全部计划" }));
		expect(screen.getByRole("tab", { name: "计划" }).getAttribute("aria-selected")).toBe("true");
		expect(screen.getByText("本会话的计划")).toBeTruthy();
		expect(screen.getAllByRole("button", { name: /第 \d 次 · / })).toHaveLength(2);
		expect(screen.getByText("尚未生成计划文档")).toBeTruthy();
		// 切到已批准的第 1 次计划，显示文档路径与打开文档
		fireEvent.click(screen.getByRole("button", { name: /第 1 次 · 第一阶段/ }));
		expect(screen.getByText(".moros/plans/plan-1.md")).toBeTruthy();
		expect(screen.getByRole("button", { name: /打开文档/ })).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: "摘要" }));
		const dialog = await screen.findByRole("dialog", { name: "摘要" });
		fireEvent.click(within(dialog).getByRole("button", { name: /增加天气/ }));
		expect(screen.getByText("计划 · 单个步骤")).toBeTruthy();
		expect(screen.queryByText("全部计划")).toBeNull();
		expect(screen.getByRole("button", { name: "查看全部" })).toBeTruthy();
	});
});
