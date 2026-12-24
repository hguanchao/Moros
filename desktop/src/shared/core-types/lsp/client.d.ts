import crossSpawn from "cross-spawn";
import type { LspServerConfig } from "./config.ts";
import { type LspDiagnostic, type LspLocation, type LspWorkspaceEdit } from "./protocol.ts";
export interface LspClientOptions {
	readonly server: LspServerConfig;
	readonly projectRoot: string;
	readonly requestTimeoutMs: number;
	readonly env?: NodeJS.ProcessEnv;
	readonly spawnProcess?: typeof crossSpawn;
	readonly onWarning?: (message: string) => void;
}
export declare class LspAbortError extends Error {
	constructor();
}
/** 单个 language server 的 stdio 客户端：按需启动、JSON-RPC 请求、诊断通知与关闭清理。 */
export declare class LspClient {
	#private;
	constructor(options: LspClientOptions);
	get isRunning(): boolean;
	/** 首次使用时启动 server 并完成 initialize/initialized 握手。 */
	start(): Promise<void>;
	syncDocument(uri: string, languageId: string, text: string, signal?: AbortSignal): Promise<void>;
	definition(uri: string, line: number, character: number, signal?: AbortSignal): Promise<readonly LspLocation[]>;
	references(
		uri: string,
		line: number,
		character: number,
		includeDeclaration: boolean,
		signal?: AbortSignal,
	): Promise<readonly LspLocation[]>;
	rename(
		uri: string,
		line: number,
		character: number,
		newName: string,
		signal?: AbortSignal,
	): Promise<LspWorkspaceEdit>;
	diagnostics(uri: string, signal?: AbortSignal): Promise<readonly LspDiagnostic[]>;
	close(): Promise<void>;
}
