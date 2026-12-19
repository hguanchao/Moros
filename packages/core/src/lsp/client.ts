import { spawn as nodeSpawn, type ChildProcess } from "node:child_process";
import process from "node:process";

import crossSpawn from "cross-spawn";

import { isRecord } from "../guards.ts";
import type { LspServerConfig } from "./config.ts";
import {
	LspMessageReader,
	parseDiagnostics,
	parseLocations,
	parseWorkspaceEdit,
	serializeLspMessage,
	type LspDiagnostic,
	type LspLocation,
	type LspWorkspaceEdit,
} from "./protocol.ts";

export interface LspClientOptions {
	readonly server: LspServerConfig;
	readonly projectRoot: string;
	readonly requestTimeoutMs: number;
	readonly env?: NodeJS.ProcessEnv;
	readonly spawnProcess?: typeof crossSpawn;
	readonly onWarning?: (message: string) => void;
}

interface PendingRequest {
	readonly resolve: (value: unknown) => void;
	readonly reject: (error: unknown) => void;
	readonly timer: NodeJS.Timeout;
	readonly signal?: AbortSignal;
	readonly abort?: () => void;
}

export class LspAbortError extends Error {
	constructor() {
		super("LSP request aborted");
		this.name = "AbortError";
	}
}

/** 单个 language server 的 stdio 客户端：按需启动、JSON-RPC 请求、诊断通知与关闭清理。 */
export class LspClient {
	readonly #options: LspClientOptions;
	readonly #reader = new LspMessageReader();
	readonly #pending = new Map<number, PendingRequest>();
	readonly #diagnostics = new Map<string, LspDiagnostic[]>();
	readonly #diagnosticVersions = new Map<string, number>();
	readonly #diagnosticWaiters = new Map<string, Set<() => void>>();
	readonly #documentVersions = new Map<string, number>();
	readonly #documentTexts = new Map<string, string>();
	#child: ChildProcess | undefined;
	#ready: Promise<void> | undefined;
	#nextId = 1;
	#capabilities: Record<string, unknown> = {};
	#closed = false;

	constructor(options: LspClientOptions) {
		this.#options = options;
	}

	get isRunning(): boolean {
		return this.#child !== undefined && this.#child.exitCode === null;
	}

	/** 首次使用时启动 server 并完成 initialize/initialized 握手。 */
	start(): Promise<void> {
		this.#ready ??= this.#initialize();
		return this.#ready;
	}

	async syncDocument(uri: string, languageId: string, text: string, signal?: AbortSignal): Promise<void> {
		await this.start();
		const previous = this.#documentTexts.get(uri);
		if (previous === text) return;
		if (previous === undefined) {
			this.#sendNotification("textDocument/didOpen", {
				textDocument: { uri, languageId, version: 1, text },
			});
			this.#documentVersions.set(uri, 1);
		} else {
			const version = (this.#documentVersions.get(uri) ?? 1) + 1;
			this.#sendNotification("textDocument/didChange", {
				textDocument: { uri, version },
				contentChanges: [{ text }],
			});
			this.#documentVersions.set(uri, version);
		}
		this.#documentTexts.set(uri, text);
		if (signal?.aborted) throw new LspAbortError();
	}

	async definition(
		uri: string,
		line: number,
		character: number,
		signal?: AbortSignal,
	): Promise<readonly LspLocation[]> {
		await this.start();
		const result = await this.#request(
			"textDocument/definition",
			{ textDocument: { uri }, position: { line, character } },
			signal,
		);
		return parseLocations(result);
	}

	async references(
		uri: string,
		line: number,
		character: number,
		includeDeclaration: boolean,
		signal?: AbortSignal,
	): Promise<readonly LspLocation[]> {
		await this.start();
		const result = await this.#request(
			"textDocument/references",
			{
				textDocument: { uri },
				position: { line, character },
				context: { includeDeclaration },
			},
			signal,
		);
		return parseLocations(result);
	}

	async rename(
		uri: string,
		line: number,
		character: number,
		newName: string,
		signal?: AbortSignal,
	): Promise<LspWorkspaceEdit> {
		await this.start();
		const result = await this.#request(
			"textDocument/rename",
			{ textDocument: { uri }, position: { line, character }, newName },
			signal,
		);
		return parseWorkspaceEdit(result);
	}

	async diagnostics(uri: string, signal?: AbortSignal): Promise<readonly LspDiagnostic[]> {
		await this.start();
		if (isRecord(this.#capabilities["diagnosticProvider"])) {
			const result = await this.#request("textDocument/diagnostic", { textDocument: { uri } }, signal);
			return parseDiagnostics(result);
		}
		const currentVersion = this.#documentVersions.get(uri) ?? 0;
		if (this.#diagnosticVersions.get(uri) === currentVersion) return this.#diagnostics.get(uri) ?? [];
		const waiters = this.#diagnosticWaiters.get(uri) ?? new Set();
		this.#diagnosticWaiters.set(uri, waiters);
		let notified: (() => void) | undefined;
		const waiter = new Promise<void>((resolve) => {
			notified = resolve;
			waiters.add(resolve);
		});
		const timer = setTimeout(() => notified?.(), this.#options.requestTimeoutMs);
		timer.unref();
		try {
			await Promise.race([
				waiter,
				new Promise<void>((resolve) => signal?.addEventListener("abort", () => resolve(), { once: true })),
			]);
		} finally {
			clearTimeout(timer);
			if (notified) waiters.delete(notified);
		}
		return this.#diagnostics.get(uri) ?? [];
	}

	async close(): Promise<void> {
		if (this.#closed) return;
		this.#closed = true;
		const child = this.#child;
		if (!child) return;
		if (child.exitCode === null) {
			try {
				await this.#request("shutdown", null, undefined, 500);
			} catch {
				// 关闭阶段不再告警：server 异常退出属于正常收尾路径。
			}
			this.#sendNotification("exit", null);
		}
		this.#terminate(child);
		this.#rejectAll(new Error("LSP client closed"));
		await new Promise<void>((resolve) => {
			if (child.exitCode !== null || child.signalCode !== null) {
				resolve();
				return;
			}
			const timer = setTimeout(resolve, 1_000);
			timer.unref();
			child.once("close", () => {
				clearTimeout(timer);
				resolve();
			});
		});
		this.#child = undefined;
	}

	async #initialize(): Promise<void> {
		const server = this.#options.server;
		const spawnProcess = this.#options.spawnProcess ?? crossSpawn;
		const child = spawnProcess(server.command, [...server.args], {
			cwd: this.#options.projectRoot,
			...(this.#options.env ? { env: this.#options.env } : {}),
			stdio: ["pipe", "pipe", "pipe"],
			...(process.platform === "win32" ? {} : { detached: true }),
			windowsHide: true,
		});
		this.#child = child;
		child.stdout?.on("data", (chunk: Buffer | string) => {
			try {
				this.#reader.push(chunk, (message) => this.#onMessage(message));
			} catch (error) {
				this.#options.onWarning?.(`LSP ${server.id} protocol error: ${errorText(error)}`);
			}
		});
		child.stderr?.on("data", (chunk: Buffer | string) => {
			const text = chunk.toString();
			this.#options.onWarning?.(`LSP ${server.id}: ${text.slice(0, 300).trim()}`);
		});
		child.once("error", (error) => this.#rejectAll(error));
		child.once("close", () => this.#rejectAll(new Error(`LSP ${server.id} exited`)));
		const result = await this.#request(
			"initialize",
			{
				processId: process.pid,
				rootUri: this.#options.projectRoot,
				capabilities: {},
				workspaceFolders: [],
				...(server.initializationOptions === undefined ? {} : { initializationOptions: server.initializationOptions }),
			},
			undefined,
		);
		if (isRecord(result) && isRecord(result["capabilities"])) {
			this.#capabilities = result["capabilities"] as Record<string, unknown>;
		}
		this.#sendNotification("initialized", {});
	}

	#request(method: string, params: unknown, signal?: AbortSignal, timeoutMs?: number): Promise<unknown> {
		const id = this.#nextId++;
		return new Promise<unknown>((resolve, reject) => {
			const finish = (): void => {
				const pending = this.#pending.get(id);
				clearTimeout(pending?.timer);
				pending?.signal?.removeEventListener("abort", pending.abort ?? (() => undefined));
				this.#pending.delete(id);
			};
			const timer = setTimeout(() => {
				finish();
				reject(new Error(`LSP ${method} timed out`));
			}, timeoutMs ?? this.#options.requestTimeoutMs);
			timer.unref();
			const abort = () => {
				finish();
				reject(new LspAbortError());
			};
			this.#pending.set(id, {
				timer,
				resolve: (value) => {
					finish();
					resolve(value);
				},
				reject: (error) => {
					finish();
					reject(error);
				},
				...(signal ? { signal, abort } : {}),
			});
			if (signal?.aborted) {
				abort();
				return;
			}
			signal?.addEventListener("abort", abort, { once: true });
			try {
				this.#write({ jsonrpc: "2.0", id, method, params });
			} catch (error) {
				finish();
				reject(error);
			}
		});
	}

	#sendNotification(method: string, params: unknown): void {
		this.#write({ jsonrpc: "2.0", method, params });
	}

	#write(message: unknown): void {
		const stdin = this.#child?.stdin;
		if (!stdin || stdin.destroyed) throw new Error("LSP server is not running");
		stdin.write(serializeLspMessage(message));
	}

	#onMessage(message: unknown): void {
		if (!isRecord(message)) return;
		const id = message["id"];
		if (typeof id === "number" && ("result" in message || "error" in message)) {
			const pending = this.#pending.get(id);
			if (!pending) return;
			this.#pending.delete(id);
			if (isRecord(message["error"])) {
				const detail = String(message["error"]["message"] ?? "LSP request failed");
				pending.reject(new Error(detail));
			} else {
				pending.resolve(message["result"]);
			}
			return;
		}
		if (message["method"] !== "textDocument/publishDiagnostics" || !isRecord(message["params"])) return;
		const params = message["params"];
		if (typeof params["uri"] !== "string" || !Array.isArray(params["diagnostics"])) return;
		this.#diagnostics.set(params["uri"], parseDiagnostics(params["diagnostics"]));
		this.#diagnosticVersions.set(params["uri"], this.#documentVersions.get(params["uri"]) ?? 0);
		const waiters = this.#diagnosticWaiters.get(params["uri"]);
		if (!waiters) return;
		for (const waiter of [...waiters]) waiter();
		this.#diagnosticWaiters.delete(params["uri"]);
	}

	#rejectAll(error: unknown): void {
		for (const pending of this.#pending.values()) {
			clearTimeout(pending.timer);
			pending.signal?.removeEventListener("abort", pending.abort ?? (() => undefined));
			pending.reject(error);
		}
		this.#pending.clear();
	}

	#terminate(child: ChildProcess): void {
		const pid = child.pid;
		if (process.platform === "win32" && pid !== undefined) {
			nodeSpawn("taskkill", ["/pid", String(pid), "/T", "/F"], { stdio: "ignore", windowsHide: true }).on(
				"error",
				() => undefined,
			);
			return;
		}
		if (pid !== undefined) {
			try {
				process.kill(-pid, "SIGTERM");
				return;
			} catch {
				// 进程组不存在时退回单进程终止
			}
		}
		try {
			child.kill("SIGTERM");
		} catch {
			// 进程已退出
		}
	}
}

function errorText(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}
