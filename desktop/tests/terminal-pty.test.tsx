// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { JSX } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { DesktopBridge, TerminalDataChunk, TerminalExitInfo } from "../src/shared/contract.ts";
import { I18nProvider } from "../src/i18n/index.tsx";
import { TerminalPage } from "../src/views/TerminalPage.tsx";

interface FakeTerm {
	cols: number;
	rows: number;
	written: unknown[];
	disposed: boolean;
	emitData: (data: string) => void;
}

const fake = vi.hoisted(() => ({ terminals: [] as FakeTerm[] }));

vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("@xterm/xterm", () => {
	class FakeTerminal {
		cols = 80;
		rows = 24;
		written: unknown[] = [];
		disposed = false;
		handlers: Array<(data: string) => void> = [];
		open(): void {}
		loadAddon(): void {}
		focus(): void {}
		onData(handler: (data: string) => void): { dispose: () => void } {
			this.handlers.push(handler);
			return { dispose: () => undefined };
		}
		write(data: unknown): void {
			this.written.push(data);
		}
		dispose(): void {
			this.disposed = true;
		}
		emitData(data: string): void {
			for (const handler of this.handlers) handler(data);
		}
	}
	return {
		Terminal: class extends FakeTerminal {
			constructor() {
				super();
				fake.terminals.push(this);
			}
		},
	};
});
vi.mock("@xterm/addon-fit", () => ({
	FitAddon: class {
		fit(): void {}
	},
}));

beforeEach(() => {
	fake.terminals.length = 0;
	vi.stubGlobal(
		"ResizeObserver",
		class {
			observe(): void {}
			unobserve(): void {}
			disconnect(): void {}
		},
	);
});

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

function wrap(node: JSX.Element): JSX.Element {
	return <I18nProvider choice="zh-CN">{node}</I18nProvider>;
}

function stubBridge() {
	const dataHandlers: Array<(chunk: TerminalDataChunk) => void> = [];
	const exitHandlers: Array<(info: TerminalExitInfo) => void> = [];
	const bridge = {
		gitBranches: vi.fn().mockResolvedValue({ ok: true, value: { branches: ["main"], current: "main" } }),
		terminalOpen: vi.fn().mockResolvedValue({ ok: true, value: { id: "t1", cwd: "C:/project" } }),
		terminalWrite: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		terminalResize: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		terminalKill: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		onTerminalData: (handler: (chunk: TerminalDataChunk) => void) => {
			dataHandlers.push(handler);
			return () => undefined;
		},
		onTerminalExit: (handler: (info: TerminalExitInfo) => void) => {
			exitHandlers.push(handler);
			return () => undefined;
		},
	};
	vi.stubGlobal("moros", bridge as unknown as DesktopBridge);
	return { bridge, dataHandlers, exitHandlers };
}

describe("终端 TerminalPage（xterm.js + PTY）", () => {
	it("打开持久 PTY 会话：输出流写入 xterm、键盘输入回写、卸载时终止会话", async () => {
		const { bridge, dataHandlers } = stubBridge();
		const { unmount } = render(wrap(<TerminalPage root="C:/project" />));
		await waitFor(() => expect(bridge.terminalOpen).toHaveBeenCalledWith("C:/project", undefined, 80, 24));
		const term = fake.terminals[0];
		expect(term).toBeDefined();
		act(() => {
			for (const handler of dataHandlers) handler({ id: "t1", dataBase64: btoa("hello") });
			for (const handler of dataHandlers) handler({ id: "other", dataBase64: btoa("ignored") });
		});
		const written = term?.written.find((item): item is Uint8Array => item instanceof Uint8Array);
		expect(written).toBeDefined();
		expect(new TextDecoder().decode(written)).toBe("hello");
		act(() => term?.emitData("ls\r"));
		expect(bridge.terminalWrite).toHaveBeenCalledWith("t1", "ls\r");
		await waitFor(() => expect(screen.queryByText(/正在启动终端/)).toBeNull());
		unmount();
		expect(bridge.terminalKill).toHaveBeenCalledWith("t1");
	});

	it("shell 退出后展示退出态并可重新启动新会话", async () => {
		const { bridge, exitHandlers } = stubBridge();
		render(wrap(<TerminalPage root="C:/project" />));
		await waitFor(() => expect(bridge.terminalOpen).toHaveBeenCalledTimes(1));
		act(() => {
			for (const handler of exitHandlers) handler({ id: "t1", exitCode: 0 });
		});
		expect(await screen.findByText("终端已退出")).toBeTruthy();
		expect(fake.terminals[0]?.written.some((item) => typeof item === "string" && item.includes("进程已退出"))).toBe(
			true,
		);
		fireEvent.click(screen.getByRole("button", { name: "重新启动" }));
		await waitFor(() => expect(bridge.terminalOpen).toHaveBeenCalledTimes(2));
	});

	it("未打开工作区时展示空态且不启动会话", () => {
		const { bridge } = stubBridge();
		render(wrap(<TerminalPage root={undefined} />));
		expect(screen.getByText("终端需要工作区")).toBeTruthy();
		expect(bridge.terminalOpen).not.toHaveBeenCalled();
	});
});
