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

	it("modelsList 调用 models_list 并返回模型目录", async () => {
		const bridge = createTauriBridge();
		const catalog = {
			providers: [{ name: "fake", models: [{ id: "m-1", maxTokens: 1000, reasoning: false, input: ["text"] }] }],
			selected: { provider: "fake", model: "m-1" },
		};
		invokeMock.mockResolvedValueOnce(catalog);

		await expect(bridge.modelsList()).resolves.toEqual({ ok: true, value: catalog });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "models_list");
	});

	it("configSummary 调用 config_summary 并返回配置摘要", async () => {
		const bridge = createTauriBridge();
		const summary = {
			provider: "fake",
			model: "m-1",
			approval: "ask",
			reasoningEffort: "off",
			providers: ["fake"],
			mcpServers: [],
			skipped: [],
		};
		invokeMock.mockResolvedValueOnce(summary);

		await expect(bridge.configSummary()).resolves.toEqual({ ok: true, value: summary });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "config_summary");
	});

	it("skillsList 调用 skills_list 并返回技能摘要列表", async () => {
		const bridge = createTauriBridge();
		const skills = [{ name: "demo", description: "Demo", scope: "user", path: "/home/u/.moros/skills/demo/SKILL.md" }];
		invokeMock.mockResolvedValueOnce(skills);

		await expect(bridge.skillsList()).resolves.toEqual({ ok: true, value: skills });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "skills_list");
	});

	it("mcpStatus 调用 mcp_status 并返回服务器状态列表", async () => {
		const bridge = createTauriBridge();
		const statuses = [{ name: "disabled", status: "disabled", detail: "" }];
		invokeMock.mockResolvedValueOnce(statuses);

		await expect(bridge.mcpStatus()).resolves.toEqual({ ok: true, value: statuses });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "mcp_status");
	});

	it("mcpReconnect 调用 mcp_reconnect 并传递服务器名称", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce("Reconnected fixture: 6 tool(s)");

		await expect(bridge.mcpReconnect("fixture")).resolves.toEqual({
			ok: true,
			value: "Reconnected fixture: 6 tool(s)",
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "mcp_reconnect", { name: "fixture" });
	});

	it("mcpHealth 调用 mcp_health 并返回健康检查行", async () => {
		const bridge = createTauriBridge();
		const lines = ["fixture: ok", "disabled: disabled"];
		invokeMock.mockResolvedValueOnce(lines);

		await expect(bridge.mcpHealth()).resolves.toEqual({ ok: true, value: lines });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "mcp_health");
	});

	it("mcpServerUpsert 调用 mcp_server_upsert 并透传名称与草稿", async () => {
		const bridge = createTauriBridge();
		const draft = {
			type: "http" as const,
			url: "http://127.0.0.1:1/mcp",
			headers: { "X-Test": "1" },
		};
		const detail = { name: "docs", ...draft };
		invokeMock.mockResolvedValueOnce(detail);

		await expect(bridge.mcpServerUpsert("docs", draft)).resolves.toEqual({ ok: true, value: detail });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "mcp_server_upsert", { name: "docs", draft });
	});

	it("mcpServerRemove 调用 mcp_server_remove 并透传名称", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(null);

		await expect(bridge.mcpServerRemove("docs")).resolves.toEqual({ ok: true, value: null });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "mcp_server_remove", { name: "docs" });
	});

	it("mcpServerDetail 调用 mcp_server_detail 并返回详情或 null", async () => {
		const bridge = createTauriBridge();
		const detail = {
			name: "docs",
			type: "http" as const,
			url: "https://example.com/mcp",
			headers: { Authorization: "Bearer token" },
		};
		invokeMock.mockResolvedValueOnce(detail);

		await expect(bridge.mcpServerDetail("docs")).resolves.toEqual({ ok: true, value: detail });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "mcp_server_detail", { name: "docs" });

		invokeMock.mockResolvedValueOnce(null);
		await expect(bridge.mcpServerDetail("missing")).resolves.toEqual({ ok: true, value: null });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "mcp_server_detail", { name: "missing" });
	});

	it("mcpReload 调用 mcp_reload 并返回 null", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(null);

		await expect(bridge.mcpReload()).resolves.toEqual({ ok: true, value: null });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "mcp_reload");
	});

	it("imagesPick 调用 images_pick 并透传取消或预览结果", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(null);
		invokeMock.mockResolvedValueOnce({
			id: "image-1",
			mediaType: "image/png",
			width: 10,
			height: 20,
			bytes: 24,
			dataUrl: "data:image/png;base64,AA==",
		});

		await expect(bridge.imagesPick()).resolves.toEqual({ ok: true, value: null });
		await expect(bridge.imagesPick()).resolves.toEqual({
			ok: true,
			value: {
				id: "image-1",
				mediaType: "image/png",
				width: 10,
				height: 20,
				bytes: 24,
				dataUrl: "data:image/png;base64,AA==",
			},
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "images_pick");
		expect(invokeMock).toHaveBeenNthCalledWith(2, "images_pick");
	});

	it("filesPick 调用 files_pick 并透传取消、图片附件与文件引用结果", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(null);
		invokeMock.mockResolvedValueOnce({
			kind: "image",
			image: {
				id: "image-1",
				mediaType: "image/png",
				width: 10,
				height: 20,
				bytes: 24,
				dataUrl: "data:image/png;base64,AA==",
			},
		});
		invokeMock.mockResolvedValueOnce({
			kind: "file",
			path: "C:/tmp/notes.txt",
			name: "notes.txt",
		});

		await expect(bridge.filesPick()).resolves.toEqual({ ok: true, value: null });
		await expect(bridge.filesPick()).resolves.toEqual({
			ok: true,
			value: {
				kind: "image",
				image: {
					id: "image-1",
					mediaType: "image/png",
					width: 10,
					height: 20,
					bytes: 24,
					dataUrl: "data:image/png;base64,AA==",
				},
			},
		});
		await expect(bridge.filesPick()).resolves.toEqual({
			ok: true,
			value: {
				kind: "file",
				path: "C:/tmp/notes.txt",
				name: "notes.txt",
			},
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "files_pick");
		expect(invokeMock).toHaveBeenNthCalledWith(2, "files_pick");
		expect(invokeMock).toHaveBeenNthCalledWith(3, "files_pick");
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

	it("archivedSessionDelete 调用 archived_session_delete 并透传 ID", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(null);

		await expect(bridge.archivedSessionDelete("archived-2")).resolves.toEqual({ ok: true, value: null });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "archived_session_delete", { id: "archived-2" });
	});

	it("sessionPin 调用 session_pin 并透传 ID 与置顶状态", async () => {
		const bridge = createTauriBridge();
		const ids = ["session-1", "session-2"];
		invokeMock.mockResolvedValueOnce(ids);

		await expect(bridge.sessionPin("session-1", true)).resolves.toEqual({ ok: true, value: ids });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "session_pin", { id: "session-1", pinned: true });
	});

	it("sidebarSetWidth 调用 sidebar_set_width 并返回钳制后的宽度", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(360);

		await expect(bridge.sidebarSetWidth(360)).resolves.toEqual({ ok: true, value: 360 });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "sidebar_set_width", { width: 360 });
	});

	it("panelSetWidth 调用 panel_set_width 并返回钳制后的宽度", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(420);

		await expect(bridge.panelSetWidth(420)).resolves.toEqual({ ok: true, value: 420 });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "panel_set_width", { width: 420 });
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
