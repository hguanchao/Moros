// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useEffect, useState, type JSX, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { SessionMeta } from "@moros/core/session/session-manager.ts";
import type { AppSnapshot, DesktopBridge, RpcResult, WindowState } from "../src/shared/contract.ts";
import { AppProvider, useApp, type Action } from "../src/store/state.tsx";
import { ConfirmProvider } from "../src/components/ConfirmDialog.tsx";
import { QuickPicker } from "../src/components/QuickPicker.tsx";
import { Sidebar } from "../src/components/Sidebar.tsx";
import { TitleBar } from "../src/components/TitleBar.tsx";

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

beforeEach(() => {
	vi.stubGlobal(
		"ResizeObserver",
		class ResizeObserver {
			observe(): void {}
			unobserve(): void {}
			disconnect(): void {}
		},
	);
	vi.stubGlobal("moros", {
		windowState: vi.fn().mockResolvedValue({
			ok: true,
			value: { maximized: false, fullScreen: false },
		} as RpcResult<WindowState>),
	} as unknown as DesktopBridge);
});

function session(overrides: Partial<SessionMeta> & Pick<SessionMeta, "id" | "title" | "projectRoot">): SessionMeta {
	return {
		createdAt: "2026-12-25T08:00:00Z",
		updatedAt: "2026-12-26T08:00:00Z",
		mode: "standard",
		archived: false,
		...overrides,
	} as SessionMeta;
}

const app: AppSnapshot = {
	version: "test",
	platform: "win32",
	taskRoot: "C:/tasks",
	recentProjects: [
		{ root: "C:/work/alpha", name: "Alpha", lastOpenedAt: "2026-12-26T09:00:00Z" },
		{ root: "C:/work/beta", name: "Beta", lastOpenedAt: "2026-12-25T09:00:00Z" },
	],
	sidebarWidth: 280,
	panelWidth: 420,
	pinnedSessionIds: [],
};

const sessions: readonly SessionMeta[] = [
	session({ id: "task-1", title: "整理收件箱", projectRoot: "C:/tasks" }),
	session({ id: "a-1", title: "修复登录问题", projectRoot: "C:/work/alpha" }),
	session({ id: "a-2", title: "整理文档", projectRoot: "C:/work/alpha" }),
	session({ id: "b-1", title: "部署脚本", projectRoot: "C:/work/beta" }),
];

const seededActions: readonly Action[] = [
	{ type: "init", app, shouldRestoreSession: false },
	{ type: "sessions", items: sessions },
];

function Seed({ actions }: { readonly actions: readonly Action[] }): null {
	const { state, dispatch } = useApp();
	useEffect(() => {
		if (state.ready) return;
		for (const action of actions) dispatch(action);
	}, [state.ready, actions, dispatch]);
	return null;
}

function Providers({
	children,
	actions = seededActions,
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

function SearchHarness({ initialOpen = false }: { readonly initialOpen?: boolean }): JSX.Element {
	const [quickPickOpen, setQuickPickOpen] = useState(initialOpen);
	return (
		<>
			<TitleBar
				sidebarOpen
				onToggleSidebar={(): void => undefined}
				quickPickOpen={quickPickOpen}
				onOpenQuickPick={() => setQuickPickOpen(true)}
			/>
			<Sidebar open />
			<QuickPicker
				open={quickPickOpen}
				onClose={() => setQuickPickOpen(false)}
				onToggleSidebar={(): void => undefined}
			/>
		</>
	);
}

describe("标题栏全局搜索入口（阶段 3 / 5.2 修订）", () => {
	it("搜索按钮紧跟侧栏开关、位于后退/前进之前，带完整 ARIA 与快捷键 tooltip，点击只触发打开", async () => {
		const onOpenQuickPick = vi.fn();
		render(
			<Providers>
				<TitleBar
					sidebarOpen
					onToggleSidebar={(): void => undefined}
					quickPickOpen={false}
					onOpenQuickPick={onOpenQuickPick}
				/>
			</Providers>,
		);
		const search = await screen.findByRole("button", { name: "打开全局搜索" });
		const left = document.querySelector(".titlebar-left");
		expect(left).not.toBeNull();
		const buttons = Array.from(left?.querySelectorAll("button") ?? []);
		expect(buttons.map((button) => button.getAttribute("aria-label"))).toEqual([
			"收起侧栏",
			"打开全局搜索",
			"后退",
			"前进",
		]);
		expect(search.className).toContain("titlebar-search-trigger");
		expect(search.getAttribute("aria-haspopup")).toBe("dialog");
		expect(search.getAttribute("aria-expanded")).toBe("false");
		expect(search.getAttribute("aria-keyshortcuts")).toBe("Control+K");
		expect(search.getAttribute("data-tooltip")).toBe("全局搜索（Ctrl K）");
		expect(search.querySelector("svg")).not.toBeNull();

		fireEvent.click(search);
		expect(onOpenQuickPick).toHaveBeenCalledTimes(1);
	});

	it("打开态高亮并同步 aria-expanded；设置页隐藏后退/前进但保留搜索按钮", async () => {
		render(
			<Providers>
				<TitleBar
					sidebarOpen
					onToggleSidebar={(): void => undefined}
					quickPickOpen
					onOpenQuickPick={(): void => undefined}
				/>
			</Providers>,
		);
		const search = await screen.findByRole("button", { name: "打开全局搜索" });
		expect(search.className).toContain("is-active");
		expect(search.getAttribute("aria-expanded")).toBe("true");

		cleanup();
		render(
			<Providers actions={[...seededActions, { type: "page", page: "settings" }]}>
				<TitleBar
					sidebarOpen
					onToggleSidebar={(): void => undefined}
					quickPickOpen={false}
					onOpenQuickPick={(): void => undefined}
				/>
			</Providers>,
		);
		await waitFor(() => expect(screen.queryByRole("button", { name: "后退" })).toBeNull());
		expect(screen.queryByRole("button", { name: "前进" })).toBeNull();
		expect(screen.getByRole("button", { name: "打开全局搜索" })).toBeTruthy();
		expect(document.querySelector(".titlebar-left button[aria-label='收起侧栏']")).not.toBeNull();
	});

	it("点击搜索按钮打开居中 QuickPick、自动聚焦输入框，Esc 关闭后焦点回到搜索按钮", async () => {
		render(
			<Providers>
				<SearchHarness />
			</Providers>,
		);
		const search = await screen.findByRole("button", { name: "打开全局搜索" });
		search.focus();
		fireEvent.click(search);

		const dialog = await screen.findByRole("dialog", { name: "快速打开" });
		expect(dialog.classList.contains("quick-pick")).toBe(true);
		expect(document.querySelector(".quick-pick")).toBe(dialog);
		expect(dialog.getAttribute("aria-modal")).toBe("true");
		expect(document.querySelector(".quick-pick-backdrop")?.parentElement).toBe(document.body);
		const input = screen.getByRole("combobox", { name: "快速打开" });
		expect(document.activeElement).toBe(input);
		expect(search.getAttribute("aria-expanded")).toBe("true");

		fireEvent.change(input, { target: { value: "修复" } });
		expect(screen.getByRole("option").textContent).toContain("修复登录问题");
		fireEvent.keyDown(input, { key: "Escape" });
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(document.activeElement).toBe(search);
		await waitFor(() => expect(search.getAttribute("aria-expanded")).toBe("false"));
	});

	it("无记录触发元素时关闭 QuickPick 优先把焦点回退到标题栏搜索按钮", async () => {
		render(
			<Providers>
				<SearchHarness initialOpen />
			</Providers>,
		);
		const input = await screen.findByRole("combobox", { name: "快速打开" });
		expect(document.activeElement).toBe(input);
		fireEvent.keyDown(input, { key: "Escape" });
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(document.activeElement).toBe(screen.getByRole("button", { name: "打开全局搜索" }));
	});

	it("侧栏不再渲染搜索输入框，任务与工作区列表保持完整且项目可正常展开/收起", async () => {
		render(
			<Providers>
				<Sidebar open />
			</Providers>,
		);
		await screen.findByText("Alpha");
		expect(document.querySelector(".sidebar-search")).toBeNull();
		expect(screen.queryByPlaceholderText("搜索任务…")).toBeNull();
		expect(screen.queryByRole("button", { name: "打开全局搜索" })).toBeNull();
		expect(screen.queryByText("无匹配结果")).toBeNull();
		expect(screen.getByText("整理收件箱")).toBeTruthy();
		expect(screen.getByText("修复登录问题")).toBeTruthy();
		expect(screen.getByText("整理文档")).toBeTruthy();
		expect(screen.getByText("Beta")).toBeTruthy();
		expect(screen.getByText("部署脚本")).toBeTruthy();

		const alphaRow = screen.getByText("Alpha").closest("button");
		expect(alphaRow?.getAttribute("aria-expanded")).toBe("false");
		fireEvent.click(alphaRow as Element);
		expect(alphaRow?.getAttribute("aria-expanded")).toBe("true");
		fireEvent.click(alphaRow as Element);
		expect(alphaRow?.getAttribute("aria-expanded")).toBe("false");
	});
});
