// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useEffect, type JSX, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionMeta } from "@moros/core/session/session-manager.ts";
import type { AppSnapshot, DesktopBridge, ProjectSnapshot } from "../src/shared/contract.ts";
import { useApp, AppProvider, type Action } from "../src/store/state.tsx";
import { ConfirmProvider } from "../src/components/ConfirmDialog.tsx";
import { Sidebar } from "../src/components/Sidebar.tsx";
import { ConversationPanel } from "../src/components/ConversationPanel.tsx";
import { Composer } from "../src/components/Composer.tsx";
import { ChangesPage } from "../src/views/ChangesPage.tsx";

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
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

function withCodeWorkspace(enabled: boolean): Action {
	return {
		type: "settings",
		settings: { config: { ui: { codeWorkspace: enabled } } } as never,
	};
}

const app = {
	version: "test",
	platform: "win32",
	taskRoot: "C:/tasks",
	recentProjects: [{ root: "C:/project", name: "project" }],
	sidebarWidth: 240,
	panelWidth: 320,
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

const sessionMeta = {
	id: "session-1",
	title: "会话",
	updatedAt: new Date().toISOString(),
	createdAt: new Date().toISOString(),
	projectRoot: "C:/project",
	approval: "ask",
	model: { provider: "test", model: "test" },
	effort: "off",
} as unknown as SessionMeta;

describe("代码工作视图", () => {
	it("设置开启时侧栏显示文件、变更与轨迹入口", () => {
		const { container } = render(
			<Providers actions={[withCodeWorkspace(true)]}>
				<Sidebar open />
			</Providers>,
		);
		expect(screen.getByText("文件树")).toBeTruthy();
		expect(screen.getByText("执行轨迹")).toBeTruthy();
		expect(container.querySelector(".workspace-nav")).not.toBeNull();
	});

	it("设置关闭时不显示代码工作视图导航", () => {
		const { container } = render(
			<Providers actions={[withCodeWorkspace(false)]}>
				<Sidebar open />
			</Providers>,
		);
		expect(container.querySelector(".workspace-nav")).toBeNull();
	});

	it("工作台不再展示假的标签与浏览器入口", () => {
		render(
			<Providers>
				<ConversationPanel current={{} as never} events={[]} open onClose={() => undefined} />
			</Providers>,
		);
		expect(screen.queryByText("新建标签页")).toBeNull();
		expect(screen.queryByText("打开浏览器")).toBeNull();
		expect(screen.getByText("查看文件")).toBeTruthy();
	});
});

describe("Git 工作区变更", () => {
	it("无会话时也能从变更页进入只读 Git 工作区", async () => {
		const gitStatus = vi.fn().mockResolvedValue({ ok: true, value: { staged: [], unstaged: [], untracked: [] } });
		vi.stubGlobal("moros", {
			gitWorkspaceStatus: gitStatus,
			gitWorkspaceDiff: vi.fn(),
		} as unknown as DesktopBridge);

		render(
			<Providers actions={[{ type: "init", app: { ...app, project } }]}>
				<ChangesPage />
			</Providers>,
		);
		fireEvent.click(screen.getByText("Git 工作区"));
		await waitFor(() => expect(gitStatus).toHaveBeenCalledWith("C:/project"));
		expect(screen.getByText("工作区没有 Git 变更")).toBeTruthy();
		expect(screen.queryByText("回滚整个任务")).toBeNull();
	});
});

describe("运行控制", () => {
	it("运行中显示暂停，暂停后显示继续，并调用对应接口", async () => {
		vi.stubGlobal(
			"ResizeObserver",
			class {
				observe(): void {}
				unobserve(): void {}
				disconnect(): void {}
			},
		);
		const pause = vi.fn().mockResolvedValue({ ok: true, value: undefined });
		const resume = vi.fn().mockResolvedValue({ ok: true, value: undefined });
		vi.stubGlobal("moros", {
			chatPause: pause,
			chatResume: resume,
			chatAbort: vi.fn(),
			chatSend: vi.fn(),
			chatLive: vi.fn().mockResolvedValue({ ok: true, value: { sessionId: "session-1", live: false, queued: [] } }),
			workspaceDefaults: vi.fn(),
			settingsUpdate: vi.fn(),
			sessionSelectModel: vi.fn(),
			sessionSelectEffort: vi.fn(),
			sessionSelectApproval: vi.fn(),
			sessionSetPlan: vi.fn(),
			modelsList: vi.fn(),
		} as unknown as DesktopBridge);

		const runningProject = {
			...project,
			session: {
				meta: sessionMeta,
				readOnly: false,
				running: true,
				effort: "off",
				approval: "ask",
				plan: false,
				metrics: { contextUsed: 0, inputTokens: 0, outputTokens: 0, cacheHitRate: 0 },
				live: { running: true, paused: false, text: "", reasoning: "", toolOutputs: {} },
				queued: 0,
			},
		} as unknown as ProjectSnapshot;

		const actions: Action[] = [
			{ type: "init", app: { ...app, project: runningProject } },
			{ type: "push", message: { type: "run", sessionId: "session-1", runId: "run-1", state: "running" } },
		];
		const view = render(
			<Providers actions={actions}>
				<Composer />
			</Providers>,
		);
		const pauseButton = await screen.findByRole("button", { name: "暂停当前回合" });
		fireEvent.click(pauseButton);
		await waitFor(() => expect(pause).toHaveBeenCalled());

		const pausedActions: Action[] = [
			{ type: "init", app: { ...app, project: runningProject } },
			{ type: "push", message: { type: "run", sessionId: "session-1", runId: "run-1", state: "paused" } },
		];
		view.rerender(
			<Providers actions={pausedActions}>
				<Composer />
			</Providers>,
		);
		const resumeButton = await screen.findByRole("button", { name: "继续当前回合" });
		fireEvent.click(resumeButton);
		await waitFor(() => expect(resume).toHaveBeenCalled());
	});
});

describe("会话菜单操作", () => {
	it("提供分叉与导出入口并接线现有接口", async () => {
		vi.stubGlobal(
			"ResizeObserver",
			class {
				observe(): void {}
				unobserve(): void {}
				disconnect(): void {}
			},
		);
		const fork = vi.fn().mockResolvedValue({ ok: true, value: {} });
		const exportSession = vi.fn().mockResolvedValue({ ok: true, value: null });
		vi.stubGlobal("moros", {
			sessionsFork: fork,
			sessionsExport: exportSession,
		} as unknown as DesktopBridge);

		render(
			<Providers
				actions={[
					{ type: "init", app },
					{ type: "sessions", items: [sessionMeta] },
				]}
			>
				<Sidebar open />
			</Providers>,
		);
		const menuButton = await screen.findByRole("button", { name: "会话 操作" });
		fireEvent.click(menuButton);
		fireEvent.click(screen.getByText("分叉会话"));
		await waitFor(() => expect(fork).toHaveBeenCalledWith("session-1"));

		fireEvent.click(menuButton as Element);
		fireEvent.click(screen.getByText("导出会话"));
		await waitFor(() => expect(exportSession).toHaveBeenCalledWith("session-1"));
	});
});
