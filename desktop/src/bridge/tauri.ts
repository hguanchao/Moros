import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
	PUSH_CHANNEL,
	type ArchivedSessionsQuery,
	type DesktopBridge,
	type PushMessage,
	type RpcError,
	type RpcResult,
	type SessionListQuery,
} from "../shared/contract.ts";

const NOT_IMPLEMENTED = "not-implemented";

type InvokeArgs = Record<string, unknown>;

function toRpcError(error: unknown): RpcError {
	if (typeof error === "object" && error !== null) {
		const { message, code } = error as { message?: unknown; code?: unknown };
		if (typeof message === "string") {
			return typeof code === "string" ? { code, message } : { message };
		}
	}
	return { message: typeof error === "string" ? error : String(error) };
}

async function invokeCommand<T>(command: string, args?: InvokeArgs): Promise<RpcResult<T>> {
	try {
		const value = args === undefined ? await invoke<T>(command) : await invoke<T>(command, args);
		return { ok: true, value };
	} catch (error) {
		return { ok: false, error: toRpcError(error) };
	}
}

function subscribePush(listener: (message: PushMessage) => void): () => void {
	let unlisten: UnlistenFn | undefined;
	let disposed = false;
	void listen<PushMessage>(PUSH_CHANNEL, (event) => {
		listener(event.payload);
	})
		.then((stop) => {
			if (disposed) stop();
			else unlisten = stop;
		})
		.catch((error: unknown) => {
			console.warn(`[moros] 无法订阅宿主事件：${toRpcError(error).message}`);
		});
	return () => {
		disposed = true;
		unlisten?.();
		unlisten = undefined;
	};
}

function notImplemented(method: string): Promise<RpcResult<never>> {
	return Promise.resolve({
		ok: false,
		error: { code: NOT_IMPLEMENTED, message: `桌面命令尚未迁移：${method}` },
	});
}

const implemented = {
	appState: () => invokeCommand("app_state"),
	settingsGet: () => invokeCommand("settings_get"),
	sessionsList: (query: SessionListQuery) => invokeCommand("sessions_list", { query }),
	archivedSessionsList: (query: ArchivedSessionsQuery) => invokeCommand("archived_sessions_list", { query }),
	archivedSessionRestore: (id: string) => invokeCommand<void>("archived_session_restore", { id }),

	workspaceList: (path: string, includeHidden?: boolean) =>
		invokeCommand("workspace_list", includeHidden === undefined ? { path } : { path, includeHidden }),
	workspaceRead: (path: string) => invokeCommand("workspace_read", { path }),
	workspaceReadBinary: (path: string) => invokeCommand("workspace_read_binary", { path }),

	windowMinimize: () => invokeCommand<void>("window_minimize"),
	windowToggleMaximize: () => invokeCommand<void>("window_toggle_maximize"),
	windowClose: () => invokeCommand<void>("window_close"),
	windowState: () => invokeCommand("window_state"),
	windowSetTheme: (dark: boolean) => invokeCommand("window_set_theme", { dark }),

	onPush: subscribePush,
};

export function createTauriBridge(): DesktopBridge {
	return new Proxy(implemented as unknown as DesktopBridge, {
		get(target, property, receiver) {
			if (typeof property !== "string") return Reflect.get(target, property, receiver);
			if (Object.hasOwn(target, property)) return Reflect.get(target, property, receiver);
			if (property === "then") return undefined;
			return () => notImplemented(property);
		},
	});
}

let installed: DesktopBridge | undefined;

/** 在 Tauri WebView 中暴露 `window.moros`；Electron preload 已暴露时保持不动。 */
export function installTauriBridge(): void {
	if ("moros" in window) return;
	installed ??= createTauriBridge();
	Object.defineProperty(window, "moros", {
		value: installed,
		configurable: false,
		enumerable: true,
		writable: false,
	});
}
