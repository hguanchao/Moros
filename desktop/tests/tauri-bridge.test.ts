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

	it("workspaceDefaults 调用 workspace_defaults 并透传工作区目标", async () => {
		const bridge = createTauriBridge();
		const defaults = { provider: "fixture", model: "sample", reasoningEffort: "high", approval: "ask" };
		invokeMock.mockResolvedValueOnce(defaults).mockResolvedValueOnce({
			reasoningEffort: "off",
			approval: "ask",
		});

		await expect(bridge.workspaceDefaults({ kind: "project", root: "E:\\work\\demo" })).resolves.toEqual({
			ok: true,
			value: defaults,
		});
		await expect(bridge.workspaceDefaults({ kind: "tasks" })).resolves.toEqual({
			ok: true,
			value: { reasoningEffort: "off", approval: "ask" },
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "workspace_defaults", {
			target: { kind: "project", root: "E:\\work\\demo" },
		});
		expect(invokeMock).toHaveBeenNthCalledWith(2, "workspace_defaults", {
			target: { kind: "tasks" },
		});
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
		await expect(bridge.windowSetTheme(null)).resolves.toEqual({ ok: true, value: undefined });
		expect(invokeMock).toHaveBeenNthCalledWith(6, "window_set_theme", { dark: null });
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

	it("settingsUpdate 调用 settings_update 并透传设置补丁", async () => {
		const bridge = createTauriBridge();
		const patch = {
			provider: "fake",
			model: "sample",
			reasoningEffort: "high" as const,
			ui: { theme: "dark" as const, fontSize: 16 },
			limits: { maxTurns: 7 },
		};
		const snapshot = {
			config: { provider: "fake", model: "sample", ui: { theme: "dark", fontSize: 16 } },
			providers: [],
			skipped: [],
			configPath: "/home/.moros/config.toml",
			providersPath: "/home/.moros/providers.json",
		};
		invokeMock.mockResolvedValueOnce(snapshot);

		await expect(bridge.settingsUpdate(patch)).resolves.toEqual({ ok: true, value: snapshot });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "settings_update", { patch });
	});

	it("settingsUpsertProvider 调用 settings_upsert_provider 并透传名称与草稿", async () => {
		const bridge = createTauriBridge();
		const draft = {
			api: "chat-completions" as const,
			baseUrl: "https://fixture.example/v1",
			apiKey: "***",
			models: [],
		};
		const snapshot = {
			config: {},
			providers: [{ name: "fixture", apiKey: { display: "***", source: "literal" }, models: [] }],
			skipped: [],
			configPath: "/home/.moros/config.toml",
			providersPath: "/home/.moros/providers.json",
		};
		invokeMock.mockResolvedValueOnce(snapshot);

		await expect(bridge.settingsUpsertProvider("fixture", draft)).resolves.toEqual({
			ok: true,
			value: snapshot,
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "settings_upsert_provider", { name: "fixture", draft });
	});

	it("settingsDeleteProvider 调用 settings_delete_provider 并透传名称", async () => {
		const bridge = createTauriBridge();
		const snapshot = {
			config: {},
			providers: [],
			skipped: [],
			configPath: "/home/.moros/config.toml",
			providersPath: "/home/.moros/providers.json",
		};
		invokeMock.mockResolvedValueOnce(snapshot);

		await expect(bridge.settingsDeleteProvider("fixture")).resolves.toEqual({ ok: true, value: snapshot });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "settings_delete_provider", { name: "fixture" });
	});

	it("settingsRenameProvider 调用 settings_rename_provider 并透传新旧名称", async () => {
		const bridge = createTauriBridge();
		const snapshot = {
			config: { provider: "renamed" },
			providers: [{ name: "renamed", apiKey: { display: "***", source: "literal" }, models: [] }],
			skipped: [],
			configPath: "/home/.moros/config.toml",
			providersPath: "/home/.moros/providers.json",
		};
		invokeMock.mockResolvedValueOnce(snapshot);

		await expect(bridge.settingsRenameProvider("fixture", "renamed")).resolves.toEqual({
			ok: true,
			value: snapshot,
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "settings_rename_provider", {
			from: "fixture",
			to: "renamed",
		});
	});

	it("settingsRevealSecret 调用 settings_reveal_secret 并透传名称", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce("${MOROS_TEST_KEY}");

		await expect(bridge.settingsRevealSecret("fixture")).resolves.toEqual({
			ok: true,
			value: "${MOROS_TEST_KEY}",
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "settings_reveal_secret", { name: "fixture" });
	});

	it("settingsLookupModelMetadata 调用 settings_lookup_model_metadata 并透传模型 ID", async () => {
		const bridge = createTauriBridge();
		const metadata = {
			name: "GLM-4.7",
			contextWindow: 202752,
			maxTokens: 16384,
			input: ["text"],
			reasoningEfforts: ["medium"],
		};
		invokeMock.mockResolvedValueOnce(metadata);

		await expect(bridge.settingsLookupModelMetadata("glm-4.7")).resolves.toEqual({ ok: true, value: metadata });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "settings_lookup_model_metadata", { id: "glm-4.7" });

		invokeMock.mockResolvedValueOnce(null);
		await expect(bridge.settingsLookupModelMetadata("unknown-model")).resolves.toEqual({ ok: true, value: null });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "settings_lookup_model_metadata", { id: "unknown-model" });
	});

	it("settingsDiscoverModels 调用 settings_discover_models 并透传请求", async () => {
		const bridge = createTauriBridge();
		const input = { api: "chat-completions" as const, baseUrl: "https://example.test/v1", apiKey: "sk-test" };
		const models = [{ id: "model-a", name: "Model A", contextWindow: 64000, reasoning: true }];
		invokeMock.mockResolvedValueOnce(models);

		await expect(bridge.settingsDiscoverModels(input)).resolves.toEqual({ ok: true, value: models });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "settings_discover_models", { input });
	});

	it("userInstructionsGet 调用 user_instructions_get 并返回快照", async () => {
		const bridge = createTauriBridge();
		const snapshot = {
			content: "Use concise answers.\n",
			revision: "a".repeat(64),
			oversized: false,
			maxBytes: 32768,
		};
		invokeMock.mockResolvedValueOnce(snapshot);

		await expect(bridge.userInstructionsGet()).resolves.toEqual({ ok: true, value: snapshot });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "user_instructions_get");
	});

	it("userInstructionsSave 调用 user_instructions_save 并透传内容与期望版本", async () => {
		const bridge = createTauriBridge();
		const saved = {
			content: "Use concise answers.\n",
			revision: "b".repeat(64),
			oversized: false,
			maxBytes: 32768,
		};
		const cleared = { content: "", revision: null, oversized: false, maxBytes: 32768 };
		invokeMock.mockResolvedValueOnce(saved).mockResolvedValueOnce(cleared);

		await expect(bridge.userInstructionsSave("Use concise answers.\n", "a".repeat(64))).resolves.toEqual({
			ok: true,
			value: saved,
		});
		await expect(bridge.userInstructionsSave("", null)).resolves.toEqual({ ok: true, value: cleared });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "user_instructions_save", {
			content: "Use concise answers.\n",
			expectedRevision: "a".repeat(64),
		});
		expect(invokeMock).toHaveBeenNthCalledWith(2, "user_instructions_save", {
			content: "",
			expectedRevision: null,
		});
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

	it("imagesFromWorkspace 调用 images_from_workspace 并透传预览", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({
			id: "image-1",
			mediaType: "image/png",
			width: 10,
			height: 20,
			bytes: 24,
			dataUrl: "data:image/png;base64,AA==",
		});

		await expect(bridge.imagesFromWorkspace("shots/photo.png")).resolves.toEqual({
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
		expect(invokeMock).toHaveBeenNthCalledWith(1, "images_from_workspace", { path: "shots/photo.png" });
	});

	it("imagesFromBytes 将字节编码为 base64 并透传带或不带媒体类型的预览", async () => {
		const bridge = createTauriBridge();
		const bytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
		const preview = {
			id: "image-1",
			mediaType: "image/png",
			width: 10,
			height: 20,
			bytes: 24,
			dataUrl: "data:image/png;base64,AA==",
		};
		invokeMock.mockResolvedValueOnce(preview);
		invokeMock.mockResolvedValueOnce(preview);

		await expect(bridge.imagesFromBytes(bytes, "image/png")).resolves.toEqual({ ok: true, value: preview });
		await expect(bridge.imagesFromBytes(bytes)).resolves.toEqual({ ok: true, value: preview });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "images_from_bytes", {
			bytesBase64: "iVBORw0KGgo=",
			mediaType: "image/png",
		});
		expect(invokeMock).toHaveBeenNthCalledWith(2, "images_from_bytes", {
			bytesBase64: "iVBORw0KGgo=",
		});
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

	it("filesPickFolder 调用 files_pick_folder 并透传目录引用结果", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({
			kind: "directory",
			path: "C:/tmp/docs",
			name: "docs",
		});

		await expect(bridge.filesPickFolder()).resolves.toEqual({
			ok: true,
			value: {
				kind: "directory",
				path: "C:/tmp/docs",
				name: "docs",
			},
		});
		expect(invokeMock).toHaveBeenCalledWith("files_pick_folder");
	});

	it("fileReadPicked 调用 file_read_picked 并透传读取结果", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({
			path: "C:/tmp/notes.txt",
			bytes: 5,
			mtimeMs: 1700000000000,
			text: "hello",
			binary: false,
			truncated: false,
		});

		await expect(bridge.fileReadPicked("C:/tmp/notes.txt")).resolves.toEqual({
			ok: true,
			value: {
				path: "C:/tmp/notes.txt",
				bytes: 5,
				mtimeMs: 1700000000000,
				text: "hello",
				binary: false,
				truncated: false,
			},
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "file_read_picked", { path: "C:/tmp/notes.txt" });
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

	it("attachmentRead 调用 attachment_read 并透传附件内容", async () => {
		const bridge = createTauriBridge();
		const result = {
			attachmentId: "img_1",
			mediaType: "image/png" as const,
			width: 10,
			height: 20,
			dataUrl: "data:image/png;base64,iVBORw==",
		};
		invokeMock.mockResolvedValueOnce(result);

		await expect(bridge.attachmentRead("session-1", "img_1")).resolves.toEqual({ ok: true, value: result });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "attachment_read", {
			sessionId: "session-1",
			attachmentId: "img_1",
		});
	});

	it("sessionsEvents 调用 sessions_events 并仅在提供时传递分页参数", async () => {
		const bridge = createTauriBridge();
		const page = {
			events: [],
			revisionSeq: 0,
			lastSeq: 3,
		};
		invokeMock.mockResolvedValueOnce(page).mockResolvedValueOnce(page);

		await expect(bridge.sessionsEvents("session-1")).resolves.toEqual({ ok: true, value: page });
		await expect(bridge.sessionsEvents("session-1", 4, 200)).resolves.toEqual({ ok: true, value: page });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "sessions_events", { id: "session-1" });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "sessions_events", {
			id: "session-1",
			beforeSeq: 4,
			limit: 200,
		});
	});

	it("sessionsChanges 调用 sessions_changes 并透传可选会话 ID", async () => {
		const bridge = createTauriBridge();
		const changes = [{ seq: 2, path: "src/a.ts", op: "modify", ts: "2026-12-23T00:00:00.000Z" }];
		invokeMock.mockResolvedValueOnce(changes).mockResolvedValueOnce([]);

		await expect(bridge.sessionsChanges("session-1")).resolves.toEqual({ ok: true, value: changes });
		await expect(bridge.sessionsChanges()).resolves.toEqual({ ok: true, value: [] });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "sessions_changes", { id: "session-1" });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "sessions_changes", {});
	});

	it("sessionsChangeStats 调用 sessions_change_stats 并返回净变更统计", async () => {
		const bridge = createTauriBridge();
		const stats = { files: 3, added: 4, removed: 2 };
		invokeMock.mockResolvedValueOnce(stats);

		await expect(bridge.sessionsChangeStats("session-1")).resolves.toEqual({ ok: true, value: stats });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "sessions_change_stats", { id: "session-1" });
	});

	it("sessionsReplay 调用 sessions_replay 并返回原始事件", async () => {
		const bridge = createTauriBridge();
		const events = [{ seq: 1, ts: "2026-12-23T00:00:00.000Z", type: "session.created", payload: { title: "Replay" } }];
		invokeMock.mockResolvedValueOnce(events);

		await expect(bridge.sessionsReplay("session-1")).resolves.toEqual({ ok: true, value: events });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "sessions_replay", { id: "session-1" });
	});

	it("messageFeedback 调用 message_feedback 并透传会话、目标序号与评分", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce(undefined);

		await expect(bridge.messageFeedback("session-1", 7, "up")).resolves.toEqual({
			ok: true,
			value: undefined,
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "message_feedback", {
			sessionId: "session-1",
			targetSeq: 7,
			rating: "up",
		});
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

	it("openProjectDialog 调用 open_project_dialog 并返回项目快照", async () => {
		const bridge = createTauriBridge();
		const snapshot = { root: "E:\\demo", roots: ["E:\\demo"], name: "demo" };
		invokeMock.mockResolvedValueOnce(snapshot);

		await expect(bridge.openProjectDialog()).resolves.toEqual({ ok: true, value: snapshot });
		expect(invokeMock).toHaveBeenNthCalledWith(1, "open_project_dialog");
	});

	it("openProject 按需透传 roots，prepareWorkspace 透传目标", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({ root: "E:\\demo" });
		invokeMock.mockResolvedValueOnce({ root: "E:\\tasks" });
		const target = { kind: "tasks" as const };

		await expect(bridge.openProject("E:\\demo")).resolves.toEqual({ ok: true, value: { root: "E:\\demo" } });
		await expect(bridge.prepareWorkspace(target)).resolves.toEqual({
			ok: true,
			value: { root: "E:\\tasks" },
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "open_project", { path: "E:\\demo" });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "prepare_workspace", { target });
	});

	it("sessionsCreate 与 sessionsFork 透传输入并可省略 uptoSeq", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({ project: {}, session: {} });
		invokeMock.mockResolvedValueOnce({ meta: { id: "session-2" } });
		const input = { target: { kind: "tasks" as const } };

		await expect(bridge.sessionsCreate(input)).resolves.toEqual({
			ok: true,
			value: { project: {}, session: {} },
		});
		await expect(bridge.sessionsFork("session-1")).resolves.toEqual({
			ok: true,
			value: { meta: { id: "session-2" } },
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "sessions_create", { input });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "sessions_fork", { id: "session-1" });
	});

	it("chatSend、chatQueueReorder 与 approvalRespond 透传运行控制参数", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({ mode: "queued" });
		invokeMock.mockResolvedValueOnce(undefined);
		invokeMock.mockResolvedValueOnce(undefined);
		const input = { sessionId: "session-1", text: "hi" };

		await expect(bridge.chatSend(input)).resolves.toEqual({ ok: true, value: { mode: "queued" } });
		await expect(bridge.chatQueueReorder("session-1", ["a", "b"])).resolves.toEqual({
			ok: true,
			value: undefined,
		});
		await expect(bridge.approvalRespond("approval-1", "allow-session")).resolves.toEqual({
			ok: true,
			value: undefined,
		});
		expect(invokeMock).toHaveBeenNthCalledWith(1, "chat_send", { input });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "chat_queue_reorder", {
			sessionId: "session-1",
			ids: ["a", "b"],
		});
		expect(invokeMock).toHaveBeenNthCalledWith(3, "approval_respond", {
			id: "approval-1",
			decision: "allow-session",
		});
	});

	it("skillUpsert 与 settingsTestModel 走显式 Tauri 命令", async () => {
		const bridge = createTauriBridge();
		invokeMock.mockResolvedValueOnce({ name: "demo", description: "", scope: "user", path: "p" });
		invokeMock.mockResolvedValueOnce({ ok: true, durationMs: 12, text: "pong" });
		const draft = { name: "demo", description: "", body: "body" };
		const request = { api: "openai-completions", baseUrl: "https://example.test/v1", modelId: "m" };

		await bridge.skillUpsert(draft);
		await bridge.settingsTestModel(request as never);
		expect(invokeMock).toHaveBeenNthCalledWith(1, "skill_upsert", { draft });
		expect(invokeMock).toHaveBeenNthCalledWith(2, "settings_test_model", { input: request });
	});

	it("未知方法返回 not-implemented 且不发 IPC", async () => {
		const bridge = createTauriBridge() as unknown as {
			unknownFeature: () => Promise<{ ok: boolean; error?: { code?: string; message?: string } }>;
		};
		const result = await bridge.unknownFeature();
		expect(result.ok).toBe(false);
		expect(result.error?.code).toBe("not-implemented");
		expect(result.error?.message).toContain("unknownFeature");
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
