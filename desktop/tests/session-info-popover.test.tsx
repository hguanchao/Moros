// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useRef, useState, type JSX } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionMetrics } from "@moros/core/core.ts";
import { I18nProvider } from "../src/i18n/index.tsx";
import { SessionInfoPopover, type SessionInfoPopoverProps } from "../src/components/SessionInfoPopover.tsx";
import type { SubagentGroup, TodoView } from "../src/utils/task-view.ts";
import type { RunError } from "../src/store/state.tsx";

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

const metrics = {
	contextUsed: 32_000,
	cacheHitRate: 0.5,
	inputTokens: 2_400,
	outputTokens: 600,
	cacheReadTokens: 21_000,
	cacheWriteTokens: 0,
} as unknown as SessionMetrics;

const todo: TodoView = {
	items: [
		{ content: "梳理顶栏结构", status: "completed" },
		{ content: "实现上下文环形按钮", status: "in_progress" },
	],
};

const subagents: SubagentGroup = {
	members: [
		{ callId: "c1", task: "检查顶栏布局", status: "done", steps: 3, totalTokens: 1_200, durationMs: 5_000 },
		{ callId: "c2", task: "回归测试", status: "failed", failure: "断言失败" },
	],
};

type HarnessProps = Omit<SessionInfoPopoverProps, "triggerRef" | "onClose">;

function Harness(props: HarnessProps): JSX.Element {
	const triggerRef = useRef<HTMLButtonElement | null>(null);
	const [open, setOpen] = useState(true);
	return (
		<I18nProvider choice="zh-CN">
			<button
				ref={triggerRef}
				type="button"
				data-testid="trigger"
				onPointerDown={(event) => event.stopPropagation()}
				onClick={() => setOpen((value) => !value)}
			>
				打开会话信息
			</button>
			<div data-testid="outside" data-tooltip="outside" />
			{open ? <SessionInfoPopover {...props} triggerRef={triggerRef} onClose={() => setOpen(false)} /> : null}
		</I18nProvider>
	);
}

function stubBridge(gitBranches: ReturnType<typeof vi.fn>): void {
	vi.stubGlobal("moros", { gitBranches });
}

function baseProps(overrides: Partial<HarnessProps> = {}): HarnessProps {
	return {
		workspaceName: "Alpha",
		workspaceRoot: "C:/work/alpha",
		sessionId: "session-1234567890",
		readOnly: false,
		metrics,
		contextWindow: 128_000,
		running: false,
		...overrides,
	};
}

describe("SessionInfoPopover", () => {
	it("头部展示工作区名/路径 tooltip、分支加载成功、会话 ID 前 12 位与只读标记", async () => {
		const gitBranches = vi.fn().mockResolvedValue({
			ok: true,
			value: { branches: ["main", "feat/popover"], current: "feat/popover" },
		});
		stubBridge(gitBranches);
		render(<Harness {...baseProps({ readOnly: true })} />);

		const dialog = screen.getByRole("dialog", { name: "会话信息" });
		expect(dialog).toBeTruthy();
		expect(dialog.parentElement).toBe(document.body);
		expect(screen.getByText("Alpha")).toBeTruthy();
		expect(screen.getByText("只读会话")).toBeTruthy();
		const path = document.querySelector(".session-info-workspace-path");
		expect(path?.textContent).toBe("C:/work/alpha");
		expect(path?.getAttribute("data-tooltip")).toBe("C:/work/alpha");
		const id = document.querySelector(".session-info-id");
		expect(id?.textContent).toBe("session-1234");
		expect(id?.getAttribute("data-tooltip")).toBe("session-1234567890");

		expect(document.querySelector(".session-info-branch")?.textContent).toBe("…");
		await waitFor(() => expect(document.querySelector(".session-info-branch")?.textContent).toBe("feat/popover"));
		expect(gitBranches).toHaveBeenCalledTimes(1);
		expect(gitBranches).toHaveBeenCalledWith("C:/work/alpha");
		expect(document.querySelector(".session-info-branch")?.getAttribute("data-branch-state")).toBe("ready");
		expect(document.querySelector(".session-info-branch")?.getAttribute("data-tooltip")).toBe("feat/popover");
	});

	it("分支读取失败时静默显示 —；成功但当前分支缺失或无 root 时同样显示 —", async () => {
		const errorSpy = vi.spyOn(console, "error");
		const rejectBranches = vi.fn().mockRejectedValue(new Error("not a git repository"));
		stubBridge(rejectBranches);
		const first = render(<Harness {...baseProps()} />);
		await waitFor(() => expect(document.querySelector(".session-info-branch")?.textContent).toBe("—"));
		expect(document.querySelector(".session-info-branch")?.getAttribute("data-tooltip")).toBeNull();
		expect(errorSpy).not.toHaveBeenCalled();
		first.unmount();

		const missingCurrent = vi.fn().mockResolvedValue({ ok: true, value: { branches: [] } });
		stubBridge(missingCurrent);
		const second = render(<Harness {...baseProps()} />);
		await waitFor(() => expect(document.querySelector(".session-info-branch")?.textContent).toBe("—"));
		second.unmount();

		const noRoot = vi.fn();
		stubBridge(noRoot);
		render(<Harness {...baseProps({ workspaceRoot: "" })} />);
		expect(document.querySelector(".session-info-branch")?.textContent).toBe("—");
		expect(document.querySelector(".session-info-workspace-path")?.textContent).toBe("—");
		expect(noRoot).not.toHaveBeenCalled();
	});

	it("有窗口时展示进度条、百分比、已用/窗口、缓存命中与输入输出", () => {
		stubBridge(vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }));
		render(<Harness {...baseProps()} />);
		const bar = screen.getByRole("progressbar", { name: "上下文" });
		expect(bar.getAttribute("aria-valuenow")).toBe("25");
		expect(bar.querySelector(".session-info-meter-fill")?.getAttribute("style")).toContain("width: 25%");
		expect(document.querySelector(".session-info-percent")?.textContent).toBe("25%");
		expect(screen.getByText("已用 / 窗口")).toBeTruthy();
		expect(screen.getByText("32,000 / 128,000 tokens")).toBeTruthy();
		expect(screen.getByText("缓存命中")).toBeTruthy();
		expect(screen.getByText("50%")).toBeTruthy();
		expect(screen.getByText("输入")).toBeTruthy();
		expect(screen.getByText("2,400 tokens")).toBeTruthy();
		expect(screen.getByText("输出")).toBeTruthy();
		expect(screen.getByText("600 tokens")).toBeTruthy();
	});

	it("无窗口上限时不显示百分比/进度条，只显示已用、缓存命中、输入、输出", () => {
		stubBridge(vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }));
		render(<Harness {...baseProps({ contextWindow: undefined })} />);
		expect(screen.queryByRole("progressbar")).toBeNull();
		expect(document.querySelector(".session-info-percent")).toBeNull();
		expect(screen.getByText("已用")).toBeTruthy();
		expect(screen.getByText("32,000 tokens")).toBeTruthy();
		expect(screen.queryByText("已用 / 窗口")).toBeNull();
		expect(screen.queryByText(/\/ 128,000/)).toBeNull();
		expect(screen.getByText("50%")).toBeTruthy();
		expect(screen.getByText("2,400 tokens")).toBeTruthy();
		expect(screen.getByText("600 tokens")).toBeTruthy();
	});

	it("阈值色阶与百分比取整一致：80% 警告、95% 危险、0.75% 取 1%", () => {
		stubBridge(vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }));
		const warn = render(
			<Harness {...baseProps({ metrics: { ...metrics, contextUsed: 102_400 } as SessionMetrics })} />,
		);
		expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("80");
		expect(document.querySelector(".session-info-percent")?.textContent).toBe("80%");
		expect(document.querySelector(".session-info-meter-fill")?.className).toContain("tone-warn");
		warn.unmount();

		const danger = render(
			<Harness {...baseProps({ metrics: { ...metrics, contextUsed: 121_600 } as SessionMetrics })} />,
		);
		expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("95");
		expect(document.querySelector(".session-info-percent")?.textContent).toBe("95%");
		expect(document.querySelector(".session-info-meter-fill")?.className).toContain("tone-danger");
		danger.unmount();

		render(<Harness {...baseProps({ metrics: { ...metrics, contextUsed: 960 } as SessionMetrics })} />);
		expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("1");
		expect(document.querySelector(".session-info-percent")?.textContent).toBe("1%");
	});

	it("当前任务与子任务有内容时展示计数和列表，无内容时展示空态", () => {
		stubBridge(vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }));
		const filled = render(<Harness {...baseProps({ todo, subagents, running: true })} />);
		expect(screen.getByText("进行中 1 · 已完成 1")).toBeTruthy();
		expect(screen.getByText("梳理顶栏结构")).toBeTruthy();
		expect(screen.getByText("实现上下文环形按钮")).toBeTruthy();
		expect(screen.getByText("已完成 1 · 失败 1")).toBeTruthy();
		expect(screen.getByText("检查顶栏布局")).toBeTruthy();
		expect(screen.getByText("回归测试")).toBeTruthy();
		expect(screen.queryByText("暂无待办")).toBeNull();
		expect(screen.queryByText("暂无子任务")).toBeNull();
		filled.unmount();

		render(<Harness {...baseProps({ todo: { items: [] }, subagents: undefined })} />);
		expect(screen.getByText("暂无待办")).toBeTruthy();
		expect(screen.getByText("暂无子任务")).toBeTruthy();
	});

	it("只有存在运行错误时才渲染运行错误块", () => {
		stubBridge(vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }));
		const llmError: RunError = {
			text: "HTTP 429 too many requests",
			source: "llm",
			status: 429,
			retry: true,
			switchModel: true,
		};
		const first = render(<Harness {...baseProps({ runError: llmError })} />);
		expect(screen.getByText("运行错误")).toBeTruthy();
		const alert = screen.getByRole("alert");
		expect(alert.className).toContain("notice-error");
		expect(alert.textContent).toContain("模型服务请求过于频繁，请稍后重试或切换模型：HTTP 429 too many requests");
		first.unmount();

		const runError: RunError = { text: "脚本执行失败", source: "run", retry: false, switchModel: false };
		const second = render(<Harness {...baseProps({ runError })} />);
		expect(screen.getByRole("alert").textContent).toBe("脚本执行失败");
		second.unmount();

		render(<Harness {...baseProps({ runError: undefined })} />);
		expect(screen.queryByText("运行错误")).toBeNull();
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("定位完成、首帧可见后才聚焦浮层", () => {
		stubBridge(vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }));
		const originalFocus = HTMLElement.prototype.focus;
		const states: Array<{ visibility: string; top: string }> = [];
		vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (this: HTMLElement, options?: FocusOptions) {
			if (this.classList.contains("session-info-popover")) {
				states.push({ visibility: this.style.visibility, top: this.style.top });
			}
			originalFocus.call(this, options);
		});
		render(<Harness {...baseProps()} />);
		expect(states).toHaveLength(1);
		expect(states[0]?.visibility).not.toBe("hidden");
		expect(states[0]?.top).not.toBe("");
		expect(document.activeElement).toBe(screen.getByRole("dialog"));
	});

	it("挂载聚焦浮层；Esc 关闭并归还焦点，关闭按钮同样归还焦点", () => {
		stubBridge(vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }));
		const first = render(<Harness {...baseProps()} />);
		const dialog = screen.getByRole("dialog");
		expect(document.activeElement).toBe(dialog);
		const trigger = screen.getByTestId("trigger");
		fireEvent.keyDown(window, { key: "Escape" });
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(document.activeElement).toBe(trigger);
		first.unmount();

		render(<Harness {...baseProps()} />);
		fireEvent.click(screen.getByRole("button", { name: "关闭" }));
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(document.activeElement).toBe(screen.getByTestId("trigger"));
	});

	it("内部 pointerdown/滚动不关闭；外部 pointerdown、外部滚动与 resize 关闭", () => {
		stubBridge(vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }));
		const first = render(<Harness {...baseProps()} />);
		const dialog = screen.getByRole("dialog");
		fireEvent.pointerDown(dialog);
		fireEvent.scroll(dialog);
		expect(screen.queryByRole("dialog")).toBeTruthy();
		fireEvent.pointerDown(screen.getByTestId("outside"));
		expect(screen.queryByRole("dialog")).toBeNull();
		first.unmount();

		const second = render(<Harness {...baseProps()} />);
		fireEvent.scroll(screen.getByTestId("outside"));
		expect(screen.queryByRole("dialog")).toBeNull();
		second.unmount();

		render(<Harness {...baseProps()} />);
		fireEvent(window, new Event("resize"));
		expect(screen.queryByRole("dialog")).toBeNull();
	});
});
