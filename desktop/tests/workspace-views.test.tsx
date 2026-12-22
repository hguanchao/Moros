// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createRef, useEffect, useState, type JSX, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionMeta } from "@moros/core/session/session-manager.ts";
import type { EventRecord } from "@moros/core/events/schema.ts";
import type { AppSnapshot, DesktopBridge, ProjectSnapshot, SessionView } from "../src/shared/contract.ts";
import { useApp, AppProvider, type Action } from "../src/store/state.tsx";
import { ConfirmProvider } from "../src/components/ConfirmDialog.tsx";
import { Dropdown } from "../src/components/Dropdown.tsx";
import { Sidebar } from "../src/components/Sidebar.tsx";
import { ConversationPanel, type ConversationPanelHandle } from "../src/components/ConversationPanel.tsx";
import { Composer } from "../src/components/Composer.tsx";
import { ChangesPage } from "../src/views/ChangesPage.tsx";
import { FilesPage } from "../src/views/FilesPage.tsx";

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

function StateProbe(): JSX.Element {
	const { state } = useApp();
	return <div data-testid="state-probe">{JSON.stringify({ page: state.page, focus: state.pendingFocus })}</div>;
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

const panelCurrent = {
	meta: sessionMeta,
	readOnly: false,
	running: false,
	effort: "off",
	approval: "ask",
	plan: false,
	metrics: { contextUsed: 1200, inputTokens: 2000, outputTokens: 400, cacheHitRate: 0.5 },
	live: { running: false, paused: false, text: "", reasoning: "", toolOutputs: {} },
	queued: 0,
} as unknown as SessionView;

const panelEvents = [
	{ seq: 1, ts: "2026-12-09T00:00:01.000Z", type: "user.input", payload: { text: "写报告" } },
	{
		seq: 2,
		ts: "2026-12-09T00:00:02.000Z",
		type: "llm.request",
		payload: { model: "test", endpoint: "chat", messageCount: 1 },
	},
	{
		seq: 3,
		ts: "2026-12-09T00:00:03.000Z",
		type: "tool.call",
		payload: { tool: "write", args: "{}", toolCallId: "call-1" },
	},
	{
		seq: 4,
		ts: "2026-12-09T00:00:04.000Z",
		type: "tool.result",
		payload: { toolCallId: "call-1", result: "ok" },
	},
	{
		seq: 5,
		ts: "2026-12-09T00:00:05.000Z",
		type: "file.changed",
		payload: { path: "docs/report.md", op: "create", before: null, after: "hash", snapshotId: "snap-1" },
	},
] as unknown as readonly EventRecord[];

describe("代码工作视图", () => {
	it("工作台不再展示假的标签与浏览器入口", () => {
		render(
			<Providers>
				<ConversationPanel
					current={panelCurrent}
					events={[]}
					open
					todo={undefined}
					subagent={undefined}
					runError={undefined}
					onClose={() => undefined}
				/>
			</Providers>,
		);
		expect(screen.queryByText("打开浏览器")).toBeNull();
		expect(screen.queryByText("查看文件")).toBeNull();
		expect(screen.queryByText("查看文件夹")).toBeNull();
		expect(screen.queryByText("查看变更")).toBeNull();
		expect(screen.queryByText("打开终端")).toBeNull();
		expect(screen.queryByRole("button", { name: "关闭面板" })).toBeNull();
		expect(screen.getByRole("tab", { name: /新标签页/ })).toBeTruthy();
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
	it("运行中只显示停止按钮，不再提供暂停和继续", async () => {
		vi.stubGlobal(
			"ResizeObserver",
			class {
				observe(): void {}
				unobserve(): void {}
				disconnect(): void {}
			},
		);
		const abort = vi.fn().mockResolvedValue({ ok: true, value: undefined });
		vi.stubGlobal("moros", {
			chatAbort: abort,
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
		render(
			<Providers actions={actions}>
				<Composer />
			</Providers>,
		);
		const stopButton = await screen.findByRole("button", { name: "停止当前回合" });
		fireEvent.click(stopButton);
		await waitFor(() => expect(abort).toHaveBeenCalled());
		expect(screen.queryByRole("button", { name: "暂停当前回合" })).toBeNull();
		expect(screen.queryByRole("button", { name: "继续当前回合" })).toBeNull();
	});
});

describe("附件与引用菜单", () => {
	/** jsdom 不实现 Range 的布局查询；编辑器与补全定位只用到坐标，补一个零矩形即可。 */
	function stubEditorEnvironment(): void {
		(Range.prototype as unknown as { getBoundingClientRect: () => DOMRect }).getBoundingClientRect = () =>
			({
				x: 0,
				y: 0,
				top: 0,
				left: 0,
				bottom: 0,
				right: 0,
				width: 0,
				height: 0,
				toJSON: () => ({}),
			}) as DOMRect;
		vi.stubGlobal(
			"ResizeObserver",
			class {
				observe(): void {}
				unobserve(): void {}
				disconnect(): void {}
			},
		);
	}

	function stubBridge(extra: Partial<DesktopBridge> = {}): void {
		vi.stubGlobal("moros", {
			workspaceList: vi.fn().mockResolvedValue({ ok: true, value: [] }),
			skillsList: vi.fn().mockResolvedValue({ ok: true, value: [] }),
			gitBranches: vi.fn().mockResolvedValue({ ok: true, value: { branches: [], current: undefined } }),
			chatLive: vi.fn().mockResolvedValue({ ok: true, value: { sessionId: "session-1", live: false, queued: [] } }),
			workspaceDefaults: vi.fn(),
			modelsList: vi.fn().mockResolvedValue({ ok: true, value: { providers: [] } }),
			sessionSelectModel: vi.fn(),
			sessionSelectEffort: vi.fn(),
			sessionSelectApproval: vi.fn(),
			sessionSetPlan: vi.fn(),
			settingsUpdate: vi.fn(),
			...extra,
		} as unknown as DesktopBridge);
	}

	function renderComposer(): void {
		render(
			<Providers actions={[{ type: "init", app: { ...app, project } }]}>
				<Composer />
			</Providers>,
		);
	}

	it("添加文件 → 工作区文件：浏览目录、搜索并插入引用 chip", async () => {
		type WorkspaceListResult = Awaited<ReturnType<DesktopBridge["workspaceList"]>>;
		stubEditorEnvironment();
		const workspaceList = vi.fn(async (path: string): Promise<WorkspaceListResult> => {
			if (path === "") {
				return {
					ok: true,
					value: [
						{ name: "docs", path: "docs", kind: "directory" },
						{ name: "README.md", path: "README.md", kind: "file" },
					],
				};
			}
			if (path === "docs") return { ok: true, value: [{ name: "guide.md", path: "docs/guide.md", kind: "file" }] };
			return { ok: true, value: [] };
		});
		stubBridge({ workspaceList });
		renderComposer();

		fireEvent.click(await screen.findByRole("button", { name: "添加附件与引用" }));
		// 旧的图片入口已移除；一级只有「添加文件」，二级是上传/工作区
		expect(screen.queryByText("图片文件")).toBeNull();
		expect(screen.queryByText("图片链接")).toBeNull();
		fireEvent.click(screen.getByText("添加文件"));
		fireEvent.click(screen.getByText("工作区文件"));

		// 三级面板：搜索框 + 目录 + 文件；目录展开后出现子文件
		expect(await screen.findByPlaceholderText("搜索当前工作区文件")).toBeTruthy();
		await waitFor(() => expect(screen.getByText("README.md")).toBeTruthy());
		fireEvent.click(screen.getByText("docs"));
		await waitFor(() => expect(screen.getByText("guide.md")).toBeTruthy());

		// 点击文件：菜单整体关闭，@ 引用 chip 写进输入框
		fireEvent.click(screen.getByText("README.md"));
		await waitFor(() => {
			expect(document.querySelector(".composer-input .editor-chip")?.textContent).toContain("README.md");
		});
		// 菜单退场动画结束后再卸载。
		await waitFor(() => expect(screen.queryByText("添加文件")).toBeNull());
	});

	it("工作区文件面板支持按关键词过滤", async () => {
		type WorkspaceListResult = Awaited<ReturnType<DesktopBridge["workspaceList"]>>;
		stubEditorEnvironment();
		const workspaceList = vi.fn(async (path: string): Promise<WorkspaceListResult> =>
			path === ""
				? {
						ok: true,
						value: [
							{ name: "docs", path: "docs", kind: "directory" },
							{ name: "README.md", path: "README.md", kind: "file" },
						],
					}
				: { ok: true, value: [{ name: "guide.md", path: "docs/guide.md", kind: "file" }] },
		);
		stubBridge({ workspaceList });
		renderComposer();

		fireEvent.click(await screen.findByRole("button", { name: "添加附件与引用" }));
		fireEvent.click(screen.getByText("添加文件"));
		fireEvent.click(screen.getByText("工作区文件"));
		const search = await screen.findByPlaceholderText("搜索当前工作区文件");
		await waitFor(() => expect(screen.getByText("docs")).toBeTruthy());

		fireEvent.change(search, { target: { value: "guide" } });
		await waitFor(() => {
			expect(screen.getByText("docs/guide.md")).toBeTruthy();
			expect(screen.queryByText("README.md")).toBeNull();
		});
	});

	it("上传文件：外部文本文件插入 @ 引用 chip", async () => {
		stubEditorEnvironment();
		const filesPick = vi
			.fn()
			.mockResolvedValue({ ok: true, value: { kind: "file", path: "C:\\tmp\\报告.md", name: "报告.md" } });
		stubBridge({ filesPick });
		renderComposer();

		fireEvent.click(await screen.findByRole("button", { name: "添加附件与引用" }));
		fireEvent.click(screen.getByText("添加文件"));
		fireEvent.click(screen.getByText("上传文件"));
		await waitFor(() => expect(filesPick).toHaveBeenCalled());
		await waitFor(() => {
			expect(document.querySelector(".composer-input .editor-chip")?.textContent).toContain("报告.md");
		});
	});
});

describe("对话右侧审阅台", () => {
	it("openPlanTab 新增计划页签并渲染 Markdown 预览", () => {
		const ref = createRef<ConversationPanelHandle>();
		render(
			<Providers>
				<ConversationPanel
					ref={ref}
					current={panelCurrent}
					events={[]}
					open
					todo={undefined}
					subagent={undefined}
					runError={undefined}
					onClose={() => undefined}
				/>
			</Providers>,
		);

		act(() => ref.current?.openPlanTab({ text: "# 计划标题\n\n1. 步骤一", path: ".moros/plans/test.md" }));
		expect(screen.getByRole("tab", { name: "计划" })).toBeTruthy();
		expect(screen.getByText("计划标题")).toBeTruthy();
		expect(screen.getByText(".moros/plans/test.md")).toBeTruthy();

		// 再次打开应更新同一个计划页签，不堆叠。
		act(() => ref.current?.openPlanTab({ text: "# 新计划\n\n1. 新步骤" }));
		expect(screen.getAllByRole("tab")).toHaveLength(2);
		expect(screen.getByText("新计划")).toBeTruthy();
		expect(screen.getByText("计划预览")).toBeTruthy();
	});

	it("连续新建的标签页都有独立 ID，最后一个关闭后自动收起面板", () => {
		const onClose = vi.fn();
		function PanelHarness(): JSX.Element {
			const [open, setOpen] = useState(true);
			return (
				<ConversationPanel
					current={panelCurrent}
					events={[]}
					open={open}
					todo={undefined}
					subagent={undefined}
					runError={undefined}
					onClose={() => {
						setOpen(false);
						onClose();
					}}
				/>
			);
		}

		render(
			<Providers>
				<PanelHarness />
			</Providers>,
		);

		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		expect(screen.getAllByRole("tab")).toHaveLength(3);

		const closeButtons = screen.getAllByRole("button", { name: /关闭新标签页/ });
		fireEvent.click(closeButtons[0]!);
		expect(screen.getAllByRole("tab")).toHaveLength(2);

		fireEvent.click(screen.getAllByRole("button", { name: /关闭新标签页/ })[0]!);
		expect(screen.getAllByRole("tab")).toHaveLength(1);
		expect(onClose).not.toHaveBeenCalled();

		fireEvent.click(screen.getAllByRole("button", { name: /关闭新标签页/ })[0]!);
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(screen.queryAllByRole("tab")).toHaveLength(0);
	});

	it("右键标签页显示操作菜单，可关闭其他标签", () => {
		const onClose = vi.fn();
		function PanelHarness(): JSX.Element {
			const [open, setOpen] = useState(true);
			return (
				<ConversationPanel
					current={panelCurrent}
					events={[]}
					open={open}
					todo={undefined}
					subagent={undefined}
					runError={undefined}
					onClose={() => {
						setOpen(false);
						onClose();
					}}
				/>
			);
		}

		render(
			<Providers>
				<PanelHarness />
			</Providers>,
		);

		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		const tabs = screen.getAllByRole("tab");
		fireEvent.contextMenu(tabs[1]!);

		expect(screen.queryByRole("menuitem", { name: "新建标签页" })).toBeNull();
		expect(screen.getByRole("menuitem", { name: "关闭标签" })).toBeTruthy();
		expect(screen.getByRole("menuitem", { name: "关闭其他标签" })).toBeTruthy();
		expect(screen.getByRole("menuitem", { name: "关闭所有标签" })).toBeTruthy();
		expect(screen.queryByRole("menuitem", { name: "关闭右侧标签" })).toBeNull();

		fireEvent.click(screen.getByRole("menuitem", { name: "关闭其他标签" }));
		expect(screen.getAllByRole("tab")).toHaveLength(1);

		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		fireEvent.contextMenu(screen.getAllByRole("tab")[0]!);
		fireEvent.click(screen.getByRole("menuitem", { name: "关闭所有标签" }));
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(screen.queryAllByRole("tab")).toHaveLength(0);
	});

	it("四个页签可切换，变更页请求现有接口，产物点击携带定位路径", async () => {
		const sessionsChanges = vi.fn().mockResolvedValue({ ok: true, value: [] });
		const sessionsChangeStats = vi.fn().mockResolvedValue({ ok: true, value: { files: 0, added: 0, removed: 0 } });
		const gitWorkspaceStatus = vi
			.fn()
			.mockResolvedValue({ ok: true, value: { staged: [], unstaged: [], untracked: [] } });
		const copyText = vi.fn().mockResolvedValue({ ok: true, value: undefined });
		const revealWorkspaceFile = vi.fn().mockResolvedValue({ ok: true, value: undefined });
		const traceGet = vi.fn().mockResolvedValue({ ok: true, value: [] });
		vi.stubGlobal("moros", {
			gitBranches: vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }),
			gitWorkspaceStatus,
			sessionsChanges,
			sessionsChangeStats,
			copyText,
			revealWorkspaceFile,
			traceGet,
		} as unknown as DesktopBridge);

		render(
			<Providers actions={[{ type: "init", app: { ...app, project: { ...project, session: panelCurrent } } }]}>
				<ConversationPanel
					current={panelCurrent}
					events={panelEvents}
					open
					todo={undefined}
					subagent={undefined}
					runError={undefined}
					onClose={() => undefined}
				/>
				<StateProbe />
			</Providers>,
		);

		expect(screen.getAllByRole("tab")).toHaveLength(1);
		expect(screen.getByRole("tab", { name: /新标签页/ }).getAttribute("aria-selected")).toBe("true");
		expect(screen.getByRole("button", { name: "打开概览" })).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: "打开概览" }));
		expect(screen.getAllByRole("tab")).toHaveLength(2);
		expect(screen.getByRole("tab", { name: "概览" }).getAttribute("aria-selected")).toBe("true");
		expect(screen.getByText("会话信息")).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		fireEvent.click(screen.getByRole("button", { name: "打开变更" }));
		await waitFor(() => expect(sessionsChanges).toHaveBeenCalledWith("session-1"));
		expect(sessionsChangeStats).toHaveBeenCalledWith("session-1");
		expect(gitWorkspaceStatus).toHaveBeenCalledWith("C:/project");

		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		fireEvent.click(screen.getByRole("button", { name: "打开产物" }));
		fireEvent.click(screen.getByRole("button", { name: "docs/report.md" }));
		await waitFor(() => {
			const probe = screen.getByTestId("state-probe").textContent ?? "";
			expect(probe).toContain('"page":"files"');
			expect(probe).toContain('"path":"docs/report.md"');
		});

		fireEvent.click(screen.getByRole("button", { name: "复制路径" }));
		await waitFor(() => expect(copyText).toHaveBeenCalledWith("docs/report.md"));
		fireEvent.click(screen.getByRole("button", { name: "在文件管理器中显示" }));
		await waitFor(() => expect(revealWorkspaceFile).toHaveBeenCalledWith("docs/report.md"));

		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		fireEvent.click(screen.getByRole("button", { name: "打开轨迹" }));
		await waitFor(() => expect(traceGet).toHaveBeenCalledWith("session-1"));
		// 轨迹在面板标签页内直接渲染完整视图，不再只显示摘要与跳转按钮。
		expect(screen.getByRole("button", { name: "全屏查看" })).toBeTruthy();
		expect(screen.getByRole("searchbox", { name: "搜索轨迹" })).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: "关闭概览" }));
		expect(screen.queryByRole("tab", { name: "概览" })).toBeNull();
		const beforeAdd = screen.getAllByRole("tab").length;
		fireEvent.click(screen.getByRole("button", { name: "新建标签页" }));
		expect(screen.getAllByRole("tab")).toHaveLength(beforeAdd + 1);
		const selected = screen.getAllByRole("tab").filter((item) => item.getAttribute("aria-selected") === "true");
		expect(selected[0]?.textContent).toContain("新标签页");

		const closeNewTabButtons = screen.getAllByRole("button", { name: /关闭新标签页/ });
		fireEvent.click(closeNewTabButtons[0]!);
		expect(screen.getAllByRole("tab")).toHaveLength(beforeAdd);
	});
});

describe("文件定位", () => {
	it("消费 file focus 后展开目录树并选中文件", async () => {
		const workspaceList = vi.fn().mockImplementation((path: string) =>
			Promise.resolve({
				ok: true,
				value:
					path === ""
						? [{ name: "docs", path: "docs", kind: "directory" }]
						: [{ name: "report.md", path: "docs/report.md", kind: "file", bytes: 24 }],
			}),
		);
		const workspaceRead = vi.fn().mockResolvedValue({
			ok: true,
			value: { path: "docs/report.md", bytes: 24, mtimeMs: 0, text: "report content", binary: false, truncated: false },
		});
		vi.stubGlobal("moros", {
			workspaceList,
			workspaceRead,
		} as unknown as DesktopBridge);

		render(
			<Providers
				actions={[
					{ type: "init", app: { ...app, project } },
					{ type: "page", page: "files", focus: { kind: "file", path: "docs/report.md" } },
				]}
			>
				<FilesPage />
				<StateProbe />
			</Providers>,
		);

		await waitFor(() => expect(workspaceRead).toHaveBeenCalledWith("docs/report.md"));
		expect(screen.getByText("docs/report.md")).toBeTruthy();
		await waitFor(() => expect(workspaceList).toHaveBeenCalledWith("docs"));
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

describe("模型下拉菜单", () => {
	it("供应商标题固定在滚动区外，滚动条不会穿过标题", () => {
		const { container } = render(
			<Dropdown
				className="model-picker"
				value="m1"
				options={[
					{ value: "m1", label: "Model 1", group: "模型" },
					{ value: "m2", label: "Model 2", group: "模型" },
				]}
				onChange={() => undefined}
				menuHeader={<div className="dropdown-menu-header">供应商标题</div>}
				scrollableGroup="模型"
			/>,
		);

		fireEvent.click(screen.getByRole("button"));
		const menu = container.querySelector(".model-picker .dropdown-menu");
		const header = container.querySelector(".dropdown-menu-header");
		const scroll = container.querySelector(".model-picker .dropdown-menu-scroll");
		expect(menu).not.toBeNull();
		expect(header?.parentElement).toBe(menu);
		expect(scroll?.contains(header as Node)).toBe(false);
		expect(scroll?.querySelectorAll('[role="option"]')).toHaveLength(2);
		expect(scroll?.querySelector(".dropdown-group.is-scrollable")?.querySelectorAll('[role="option"]')).toHaveLength(2);
	});

	it("推理强度使用可拖动的离散档位滑块", () => {
		const onChange = vi.fn();
		const { container } = render(
			<Dropdown
				className="model-picker"
				value="low"
				options={[
					{ value: "model-1", label: "Model 1", group: "模型" },
					{
						value: "off",
						label: "不启用",
						description: "关闭推理，速度最快",
						group: "推理强度",
						layout: "slider",
					},
					{
						value: "low",
						label: "低",
						description: "较少推理，节省额度",
						group: "推理强度",
						layout: "slider",
						selected: true,
					},
					{ value: "high", label: "高", group: "推理强度", layout: "slider" },
				]}
				onChange={onChange}
			/>,
		);

		fireEvent.click(screen.getByRole("button"));
		const slider = screen.getByRole("slider");
		expect(slider.getAttribute("value")).toBe("1");
		expect(container.querySelector(".dropdown-slider-value")?.textContent).toBe("低");
		expect(container.querySelector(".dropdown-slider-description")?.textContent).toBe("较少推理，节省额度");
		expect(container.querySelectorAll(".dropdown-slider-tick")).toHaveLength(3);
		expect(container.querySelector(".dropdown-slider-rail-fill")?.getAttribute("style")).toContain(
			"width: calc(50% + 0px)",
		);
		expect(container.querySelectorAll(".dropdown-slider-particle")).toHaveLength(0);
		expect(container.querySelectorAll(".dropdown-slider-burst")).toHaveLength(0);

		// 单击不应进入拖动态：滑块直接吸附到点击档位，不会出现按下时跳到原始位置再回弹。
		fireEvent.pointerDown(slider, { clientX: 50 });
		expect(container.querySelector(".dropdown-slider-thumb")?.classList.contains("is-dragging")).toBe(false);
		fireEvent.pointerUp(window, { clientX: 50 });
		expect(container.querySelector(".dropdown-slider-thumb")?.classList.contains("is-dragging")).toBe(false);

		fireEvent.change(slider, { target: { value: "2" } });
		expect(onChange).toHaveBeenCalledWith("high");
		// 拖动过程中菜单保持打开，才能连续看到档位与说明变化。
		expect(container.querySelector(".model-picker .dropdown-menu")).not.toBeNull();
	});

	it("切换到最大档位才显示星尘粒子和炸开效果", () => {
		const { container, rerender } = render(
			<Dropdown
				className="model-picker"
				value="off"
				options={[
					{ value: "off", label: "不启用", group: "推理强度", layout: "slider", selected: true },
					{ value: "high", label: "高", group: "推理强度", layout: "slider" },
				]}
				onChange={() => {}}
			/>,
		);

		fireEvent.click(screen.getByRole("button"));
		expect(container.querySelectorAll(".dropdown-slider-particle")).toHaveLength(0);
		expect(container.querySelectorAll(".dropdown-slider-burst")).toHaveLength(0);

		rerender(
			<Dropdown
				className="model-picker"
				value="high"
				options={[
					{ value: "off", label: "不启用", group: "推理强度", layout: "slider" },
					{ value: "high", label: "高", group: "推理强度", layout: "slider", selected: true },
				]}
				onChange={() => {}}
			/>,
		);

		const particleCount = container.querySelectorAll(".dropdown-slider-particle").length;
		expect(particleCount).toBeGreaterThanOrEqual(10);
		expect(particleCount).toBeLessThanOrEqual(18);
		expect(container.querySelectorAll(".dropdown-slider-burst")).toHaveLength(1);
		expect(container.querySelectorAll(".dropdown-slider-burst-flash")).toHaveLength(1);
		expect(container.querySelectorAll(".dropdown-slider-burst-ring")).toHaveLength(1);
		expect(container.querySelectorAll(".dropdown-slider-burst-spark")).toHaveLength(12);
		expect(container.querySelector(".dropdown-slider-thumb")?.classList.contains("is-max")).toBe(true);
	});
});
