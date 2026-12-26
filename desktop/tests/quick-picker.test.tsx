// @vitest-environment jsdom
import { cleanup, createEvent, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useEffect, useState, type JSX, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { SessionMeta } from "@moros/core/session/session-manager.ts";
import type { AppSnapshot, DesktopBridge, ProjectSnapshot, RpcResult } from "../src/shared/contract.ts";
import { AppProvider, useApp, type Action } from "../src/store/state.tsx";
import { QuickPicker } from "../src/components/QuickPicker.tsx";

const app: AppSnapshot = {
	version: "test",
	platform: "win32",
	taskRoot: "C:/tasks",
	recentProjects: [
		{ root: "C:/work/moros", name: "Moros", lastOpenedAt: "2026-12-26T09:00:00Z" },
		{
			root: "C:/work/alpha",
			name: "Alpha Studio",
			roots: ["C:/work/alpha", "D:/shared"],
			lastOpenedAt: "2026-12-25T09:00:00Z",
		},
	],
	sidebarWidth: 280,
	panelWidth: 420,
	pinnedSessionIds: [],
};

function session(overrides: Partial<SessionMeta> & Pick<SessionMeta, "id" | "title" | "projectRoot">): SessionMeta {
	return {
		createdAt: "2026-12-25T08:00:00Z",
		updatedAt: "2026-12-26T08:00:00Z",
		mode: "standard",
		archived: false,
		...overrides,
	} as SessionMeta;
}

const sessions: readonly SessionMeta[] = [
	session({
		id: "s1",
		title: "修复登录问题",
		projectRoot: "C:/work/moros",
		updatedAt: "2026-12-26T10:00:00Z",
	}),
	session({
		id: "s2",
		title: "重构侧栏布局",
		projectRoot: "C:/work/alpha",
		updatedAt: "2026-12-26T09:00:00Z",
	}),
	session({
		id: "s3",
		title: "整理发布清单",
		projectRoot: "C:/work/moros",
		updatedAt: "2026-12-24T09:00:00Z",
	}),
	session({
		id: "s4",
		title: "已归档任务",
		projectRoot: "C:/work/moros",
		archived: true,
	}),
];

function seedActions(extra: readonly Action[] = []): readonly Action[] {
	return [{ type: "init", app, shouldRestoreSession: false }, { type: "sessions", items: sessions }, ...extra];
}

let bridge: {
	sessionsActivate: ReturnType<typeof vi.fn>;
	prepareWorkspace: ReturnType<typeof vi.fn>;
	openProjectDialog: ReturnType<typeof vi.fn>;
};

beforeEach(() => {
	bridge = {
		sessionsActivate: vi.fn(),
		prepareWorkspace: vi.fn(),
		openProjectDialog: vi.fn(),
	};
	vi.stubGlobal("moros", bridge as unknown as DesktopBridge);
	vi.spyOn(console, "error").mockImplementation(() => undefined);
});

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

function Seeded({
	actions,
	children,
}: {
	readonly actions: readonly Action[];
	readonly children: ReactNode;
}): JSX.Element | null {
	const { state, dispatch } = useApp();
	useEffect(() => {
		if (state.ready) return;
		for (const action of actions) dispatch(action);
	}, [state.ready, actions, dispatch]);
	return state.ready ? <>{children}</> : null;
}

function PickerHost({
	initialOpen = true,
	listenToggle = false,
	onClose,
	onToggleSidebar,
}: {
	readonly initialOpen?: boolean;
	readonly listenToggle?: boolean;
	readonly onClose?: () => void;
	readonly onToggleSidebar?: () => void;
}): JSX.Element {
	const [open, setOpen] = useState(initialOpen);
	const { state } = useApp();
	useEffect(() => {
		if (!listenToggle) return;
		const onKeyDown = (event: KeyboardEvent): void => {
			if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== "k") return;
			event.preventDefault();
			setOpen((value) => !value);
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, [listenToggle]);

	const close = (): void => {
		onClose?.();
		setOpen(false);
	};

	return (
		<>
			<button type="button" data-testid="focus-target">
				trigger
			</button>
			<span data-testid="picker-open">{open ? "open" : "closed"}</span>
			<span data-testid="page-probe">{state.page}</span>
			<span data-testid="draft-project-probe">{state.draft.project?.root ?? ""}</span>
			<span data-testid="draft-workspace-probe">
				{state.draftWorkspace?.kind === "project" ? state.draftWorkspace.root : ""}
			</span>
			<QuickPicker open={open} onClose={close} onToggleSidebar={onToggleSidebar ?? ((): void => undefined)} />
		</>
	);
}

function renderPicker(
	props: {
		readonly initialOpen?: boolean;
		readonly listenToggle?: boolean;
		readonly onClose?: () => void;
		readonly onToggleSidebar?: () => void;
	} = {},
	extra: readonly Action[] = [],
): void {
	render(
		<AppProvider>
			<Seeded actions={seedActions(extra)}>
				<PickerHost {...props} />
			</Seeded>
		</AppProvider>,
	);
}

describe("全局 QuickPick（阶段 3 / 5.2）", () => {
	it("Ctrl/Cmd+K 开关，打开记录并聚焦输入框、锁定焦点，切换关闭后恢复原焦点", async () => {
		renderPicker({ initialOpen: false, listenToggle: true });
		const trigger = await screen.findByTestId("focus-target");
		trigger.focus();
		expect(document.activeElement).toBe(trigger);

		fireEvent.keyDown(trigger, { key: "k", ctrlKey: true });
		const input = await screen.findByRole("combobox", { name: "快速打开" });
		const dialog = screen.getByRole("dialog", { name: "快速打开" });
		expect(document.activeElement).toBe(input);
		expect(document.querySelector(".quick-pick-backdrop")?.parentElement).toBe(document.body);
		expect(dialog.getAttribute("aria-modal")).toBe("true");

		fireEvent.keyDown(input, { key: "Tab" });
		expect(document.activeElement).toBe(input);

		fireEvent.keyDown(input, { key: "k", ctrlKey: true });
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(document.activeElement).toBe(trigger);

		fireEvent.keyDown(trigger, { key: "k", metaKey: true });
		await screen.findByRole("dialog", { name: "快速打开" });
		fireEvent.keyDown(screen.getByRole("combobox"), { key: "Escape" });
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(document.activeElement).toBe(trigger);

		fireEvent.keyDown(trigger, { key: "k", ctrlKey: true });
		await screen.findByRole("dialog", { name: "快速打开" });
		const backdrop = document.querySelector(".quick-pick-backdrop");
		const backdropDown = createEvent.pointerDown(backdrop as Element);
		fireEvent(backdrop as Element, backdropDown);
		expect(backdropDown.defaultPrevented).toBe(true);
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(document.activeElement).toBe(trigger);
	});

	it("点击遮罩与窗口 resize 关闭面板，点击面板内部不关闭", async () => {
		const onClose = vi.fn();
		renderPicker({ onClose });
		await screen.findByRole("dialog", { name: "快速打开" });
		const panel = document.querySelector(".quick-pick");
		expect(panel).not.toBeNull();
		fireEvent.pointerDown(panel as Element);
		expect(onClose).not.toHaveBeenCalled();

		const backdrop = document.querySelector(".quick-pick-backdrop");
		fireEvent.pointerDown(backdrop as Element);
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(screen.queryByRole("dialog")).toBeNull();

		cleanup();
		renderPicker({});
		await screen.findByRole("dialog", { name: "快速打开" });
		fireEvent(window, new Event("resize"));
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("分组顺序命令→任务→工作区，隐藏归档任务；上下键循环、hover 同步、空态隐藏分区", async () => {
		renderPicker();
		const input = await screen.findByRole("combobox", { name: "快速打开" });
		await screen.findByText("修复登录问题");
		expect(screen.queryByText("已归档任务")).toBeNull();

		const groups = screen.getAllByRole("group");
		expect(groups.map((group) => group.querySelector(".quick-pick-group-title")?.textContent)).toEqual([
			"命令",
			"任务",
			"工作区",
		]);

		const options = screen.getAllByRole("option");
		expect(options).toHaveLength(9);
		expect(options[0]?.textContent).toContain("新建任务");
		expect(options[0]?.getAttribute("aria-selected")).toBe("true");
		expect(input.getAttribute("role")).toBe("combobox");
		expect(input.getAttribute("aria-expanded")).toBe("true");
		expect(input.getAttribute("aria-controls")).toBe(screen.getByRole("listbox").id);
		expect(input.getAttribute("aria-activedescendant")).toBe(options[0]?.id);

		fireEvent.keyDown(input, { key: "ArrowUp" });
		expect(options[options.length - 1]?.getAttribute("aria-selected")).toBe("true");
		expect(input.getAttribute("aria-activedescendant")).toBe(options[options.length - 1]?.id);

		fireEvent.keyDown(input, { key: "ArrowDown" });
		expect(options[0]?.getAttribute("aria-selected")).toBe("true");

		fireEvent.mouseMove(options[2] as Element);
		expect(options[2]?.getAttribute("aria-selected")).toBe("true");
		expect(options[0]?.getAttribute("aria-selected")).toBe("false");

		fireEvent.change(input, { target: { value: "MOROS 修复" } });
		expect(screen.getAllByRole("option")).toHaveLength(1);
		expect(screen.getByRole("option").textContent).toContain("修复登录问题");
		expect(screen.getAllByRole("group")).toHaveLength(1);
		expect(screen.queryByText("命令")).toBeNull();
		expect(screen.queryByText("工作区")).toBeNull();

		fireEvent.change(input, { target: { value: "完全不存在" } });
		expect(screen.getByText("没有匹配的结果")).toBeTruthy();
		expect(screen.queryAllByRole("option")).toHaveLength(0);
		expect(screen.queryAllByRole("group")).toHaveLength(0);
		const footerText = document.querySelector(".quick-pick-footer")?.textContent ?? "";
		expect(footerText).toContain("↑↓ 选择");
		expect(footerText).toContain("Enter 打开");
		expect(footerText).toContain("Esc 关闭");
	});

	it("Enter 执行设置命令并先关闭面板，焦点恢复，页面切到设置", async () => {
		const order: string[] = [];
		renderPicker({ onClose: () => order.push("close") }, [{ type: "page", page: "files" }]);
		const trigger = await screen.findByTestId("focus-target");
		trigger.focus();
		const input = await screen.findByRole("combobox", { name: "快速打开" });
		expect(await screen.findByTestId("page-probe")).toHaveProperty("textContent", "files");

		fireEvent.change(input, { target: { value: "设置" } });
		const option = screen.getByRole("option");
		expect(option.textContent).toContain("设置");
		fireEvent.keyDown(input, { key: "Enter" });

		expect(order).toEqual(["close"]);
		await waitFor(() => expect(screen.getByTestId("page-probe").textContent).toBe("settings"));
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(document.activeElement).toBe(trigger);
	});

	it("点击命令项关闭面板并切换侧栏；新建任务命令回到聊天页且重复触发只执行一次", async () => {
		const onToggleSidebar = vi.fn();
		const onClose = vi.fn();
		renderPicker({ onClose, onToggleSidebar }, [{ type: "page", page: "files" }]);
		const input = await screen.findByRole("combobox", { name: "快速打开" });
		fireEvent.change(input, { target: { value: "切换侧栏" } });
		fireEvent.click(screen.getByRole("option"));
		expect(onToggleSidebar).toHaveBeenCalledTimes(1);
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(screen.queryByRole("dialog")).toBeNull();

		cleanup();
		const newTaskClose = vi.fn();
		renderPicker({ onClose: newTaskClose }, [{ type: "page", page: "files" }]);
		const nextInput = await screen.findByRole("combobox", { name: "快速打开" });
		fireEvent.change(nextInput, { target: { value: "新建任务" } });
		const newTaskOption = screen.getByRole("option");
		expect(newTaskOption.textContent).toContain("新建任务");
		fireEvent.keyDown(nextInput, { key: "Enter" });
		fireEvent.keyDown(nextInput, { key: "Enter" });
		expect(newTaskClose).toHaveBeenCalledTimes(1);
		await waitFor(() => expect(screen.getByTestId("page-probe").textContent).toBe("chat"));
	});

	it("打开工作区命令调用既有对话框动作并捕获失败，不产生未处理 rejection", async () => {
		bridge.openProjectDialog.mockResolvedValue({ ok: true, value: null } as RpcResult<null>);
		const onClose = vi.fn();
		renderPicker({ onClose });
		const input = await screen.findByRole("combobox", { name: "快速打开" });
		fireEvent.change(input, { target: { value: "打开工作区" } });
		fireEvent.keyDown(input, { key: "Enter" });
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(bridge.openProjectDialog).toHaveBeenCalledTimes(1);
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

		cleanup();
		bridge.openProjectDialog.mockResolvedValue({
			ok: false,
			error: { code: "dialog-failed", message: "dialog failed" },
		});
		renderPicker();
		const failedInput = await screen.findByRole("combobox", { name: "快速打开" });
		fireEvent.change(failedInput, { target: { value: "打开工作区" } });
		fireEvent.keyDown(failedInput, { key: "Enter" });
		await waitFor(() => expect(console.error).toHaveBeenCalled());
	});

	it("选择任务先关闭 QuickPick 再激活会话，并记录错误而不是抛出未处理 rejection", async () => {
		const order: string[] = [];
		bridge.sessionsActivate.mockImplementation((id: string) => {
			order.push(`activate:${id}`);
			return Promise.resolve({ ok: false, error: { code: "test", message: "boom" } });
		});
		renderPicker({
			onClose: () => order.push("close"),
		});
		const input = await screen.findByRole("combobox", { name: "快速打开" });
		await screen.findByText("修复登录问题");
		fireEvent.change(input, { target: { value: "moros 修复" } });
		expect(screen.getByRole("option").textContent).toContain("修复登录问题");
		fireEvent.keyDown(input, { key: "Enter" });

		expect(order).toEqual(["close", "activate:s1"]);
		await waitFor(() => expect(console.error).toHaveBeenCalled());
	});

	it("选择工作区进入新任务页、选中工作区并准备目标工作区（含多根目录）", async () => {
		const project = {
			root: "C:/work/alpha",
			roots: ["C:/work/alpha", "D:/shared"],
			name: "Alpha Studio",
			target: { kind: "project", root: "C:/work/alpha", roots: ["C:/work/alpha", "D:/shared"] },
			recentProjects: app.recentProjects,
			trust: { required: false, decision: true, files: [], skillDirectories: [] },
			models: { providers: [] },
			skills: [],
			mcp: [],
			warnings: [],
		} as unknown as ProjectSnapshot;
		bridge.prepareWorkspace.mockResolvedValue({ ok: true, value: project } as RpcResult<ProjectSnapshot>);
		const order: string[] = [];
		renderPicker({ onClose: () => order.push("close") }, [{ type: "page", page: "files" }]);
		const input = await screen.findByRole("combobox", { name: "快速打开" });
		await screen.findByText("Alpha Studio");
		fireEvent.change(input, { target: { value: "alpha" } });
		expect(screen.getAllByRole("option")).toHaveLength(2);
		fireEvent.keyDown(input, { key: "ArrowDown" });
		const activeId = input.getAttribute("aria-activedescendant");
		expect(document.getElementById(activeId ?? "")?.textContent).toContain("Alpha Studio");
		fireEvent.keyDown(input, { key: "Enter" });

		expect(order).toEqual(["close"]);
		expect(bridge.prepareWorkspace).toHaveBeenCalledWith({
			kind: "project",
			root: "C:/work/alpha",
			roots: ["C:/work/alpha", "D:/shared"],
		});
		await waitFor(() => expect(screen.getByTestId("draft-workspace-probe").textContent).toBe("C:/work/alpha"));
		expect(screen.getByTestId("draft-project-probe").textContent).toBe("C:/work/alpha");
		expect(screen.getByTestId("page-probe").textContent).toBe("chat");
	});
});
