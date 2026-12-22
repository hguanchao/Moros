import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { createTauriBridge } from "../src/bridge/tauri.ts";
import type { PushMessage } from "../src/shared/contract.ts";

const invokeMock = vi.mocked(invoke);
const listenMock = vi.mocked(listen);

beforeEach(() => {
	invokeMock.mockReset();
	listenMock.mockReset();
});

describe("Tauri 桌面桥接", () => {
	it("workspace 命令映射到 Tauri 命令并透传参数", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce([{ name: "a.ts", kind: "file", size: 1 }]);
		invokeMock.mockResolvedValueOnce([{ name: "b.ts", kind: "file", size: 2 }]);

		await expect(bridge.workspaceList("src", true)).resolves.toEqual({
			ok: true,
			value: [{ name: "a.ts", kind: "file", size: 1 }],
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "workspace_list", { path: "src", includeHidden: true });

		await expect(bridge.workspaceList("src")).resolves.toEqual({
			ok: true,
			value: [{ name: "b.ts", kind: "file", size: 2 }],
		});
		expect(invokeMock).toHaveBeenNthCalledWith(2, "workspace_list", { path: "src" });
	});

	it("workspace 读文本与二进制命令映射", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({ path: "a.txt", text: "hi", binary: false, truncated: false });
		invokeMock.mockResolvedValueOnce({
			path: "a.png",
			bytes: 1,
			mime: "image/png",
			dataUrl: "data:image/png;base64,AA==",
			truncated: false,
		});

		await expect(bridge.workspaceRead("a.txt")).resolves.toMatchObject({ ok: true });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "workspace_read", { path: "a.txt" });
		await expect(bridge.workspaceReadBinary("a.png")).resolves.toMatchObject({ ok: true });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "workspace_read_binary", { path: "a.png" });
	});

	it("Tauri reject 对象与字符串都转成 RpcResult 错误", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockRejectedValueOnce({ message: "路径非法", code: "invalid-request" });
		invokeMock.mockRejectedValueOnce("命令不存在");

		await expect(bridge.workspaceRead("")).resolves.toEqual({
			ok: false,
			error: { code: "invalid-request", message: "路径非法" },
		});
		await expect(bridge.workspaceReadBinary("x")).resolves.toEqual({
			ok: false,
			error: { message: "命令不存在" },
		});
	});

	it("窗口命令映射到 Tauri 命令", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({ maximized: true, fullScreen: false });
		invokeMock.mockResolvedValue(undefined);

		await expect(bridge.windowState()).resolves.toEqual({
			ok: true,
			value: { maximized: true, fullScreen: false },
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "window_state");
		await expect(bridge.windowMinimize()).resolves.toEqual({ ok: true, value: undefined });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "window_minimize");
		await expect(bridge.windowToggleMaximize()).resolves.toEqual({ ok: true, value: undefined });
		expect(invokeMock).toHaveBeenNthCalledWith(3, "window_toggle_maximize");
		await expect(bridge.windowClose()).resolves.toEqual({ ok: true, value: undefined });
		expect(invokeMock).toHaveBeenNthCalledWith(4, "window_close");
		await expect(bridge.windowSetTheme(true)).resolves.toEqual({ ok: true, value: undefined });
		expect(invokeMock).toHaveBeenNthCalledWith(5, "window_set_theme", { dark: true });
	});

	it("appState 调用 app_state 并返回启动快照", async () => {
		const bridge = createTauriBridge();
		const snapshot = {
			version: "0.1.0",
			platform: "win32",
			taskRoot: "/documents/Moros",
			recentProjects: [],
			sidebarWidth: 280,
			panelWidth: 320,
			pinnedSessionIds: [],
		};
		invokeMock.mockResolvedValueOnce(snapshot);

		await expect(bridge.appState()).resolves.toEqual({ ok: true, value: snapshot });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "app_state");
	});

	it("settingsGet 调用 settings_get 并返回设置快照", async () => {
		const bridge = createTauriBridge();
		const snapshot = {
			config: { ui: { theme: "auto", fontSize: 14 } },
			providers: [],
			skipped: [],
			configPath: "/home/.moros/config.toml",
			providersPath: "/home/.moros/providers.json",
		};
		invokeMock.mockResolvedValueOnce(snapshot);

		await expect(bridge.settingsGet()).resolves.toEqual({ ok: true, value: snapshot });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "settings_get");
	});

	it("sessionsList 调用 sessions_list 并透传查询对象", async () => {
		const bridge = createTauriBridge();
		const page = { items: [], nextCursor: 1 };
		invokeMock.mockResolvedValueOnce(page);
		const query = {
			target: { kind: "tasks" as const },
			query: "alpha",
			includeArchived: false,
			cursor: 0,
			limit: 20,
		};

		await expect(bridge.sessionsList(query)).resolves.toEqual({ ok: true, value: page });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "sessions_list", { query });
	});

	it("archivedSessionsList 调用 archived_sessions_list 并透传查询对象", async () => {
		const bridge = createTauriBridge();
		const page = { items: [], projects: [], nextCursor: 50 };
		invokeMock.mockResolvedValueOnce(page);
		const query = { query: "old", projectRoot: "E:\\Projects\\Moros", cursor: 50, limit: 50 };

		await expect(bridge.archivedSessionsList(query)).resolves.toEqual({ ok: true, value: page });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "archived_sessions_list", { query });
	});

	it("archivedSessionRestore 调用 archived_session_restore 并透传 ID", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(null);

		await expect(bridge.archivedSessionRestore("archived-1")).resolves.toEqual({ ok: true, value: null });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "archived_session_restore", { id: "archived-1" });
	});

	it("未迁移方法返回 not-implemented 且不发 IPC", async () => {
		const bridge = createTauriBridge();
		const result = await bridge.openProjectDialog();
		expect(result.ok).toBe(false);
		if (!result.ok) {
			expect(result.error.code).toBe("not-implemented");
			expect(result.error.message).toContain("openProjectDialog");
		}
		expect(invokeMock).not.toHaveBeenCalled();
	});

	it("onPush 订阅 moros:push 并返回可重复调用的退订函数", async () => {
		const bridge = createTauriBridge();
		const unlisten = vi.fn();
		let handler: ((event: { payload: PushMessage }) => void) | undefined;
		listenMock.mockImplementationOnce((eventName, callback) => {
			expect(eventName).toBe("moros:push");
			handler = callback as unknown as (event: { payload: PushMessage }) => void;
			return Promise.resolve(unlisten);
		});

		const received: PushMessage[] = [];
		const unsubscribe = bridge.onPush((message) => received.push(message));
		await Promise.resolve();
		const message: PushMessage = { type: "workspace", paths: ["a.ts"] };
		handler?.({ payload: message });
		expect(received).toEqual([message]);

		unsubscribe();
		unsubscribe();
		expect(unlisten).toHaveBeenCalledTimes(1);
	});

	it("onPush 在 listen 完成前退订会立即卸载监听", async () => {
		const bridge = createTauriBridge();
		const unlisten = vi.fn();
		let resolveListen!: (stop: () => void) => void;
		listenMock.mockReturnValueOnce(
			new Promise((resolve) => {
				resolveListen = resolve;
			}),
		);

		const unsubscribe = bridge.onPush(() => undefined);
		unsubscribe();
		resolveListen(unlisten);
		await Promise.resolve();
		expect(unlisten).toHaveBeenCalledTimes(1);
	});
});
