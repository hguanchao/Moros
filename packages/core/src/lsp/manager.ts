import { resolve } from "node:path";

import { LspClient, type LspClientOptions } from "./client.ts";
import {
	languageIdForFile,
	loadLspConfig,
	type LspConfigFile,
	type LspConfigOptions,
	type LspServerConfig,
} from "./config.ts";

export interface LspManagerOptions extends Omit<LspConfigOptions, "projectRoot"> {
	readonly projectRoot: string;
	readonly requestTimeoutMs: number;
	readonly maxResults: number;
	readonly env?: NodeJS.ProcessEnv;
	readonly spawnProcess?: LspClientOptions["spawnProcess"];
	readonly clientFactory?: (options: LspClientOptions) => LspClient;
}

export interface LspDocumentContext {
	readonly client: LspClient;
	readonly server: LspServerConfig;
	readonly languageId: string;
}

/** 每个项目一份 LSP 连接集合；配置按需加载，server 首次使用时启动。 */
export class LspManager {
	readonly #options: LspManagerOptions;
	readonly #clients = new Map<string, LspClient>();
	#config: Promise<LspConfigFile> | undefined;
	#closed = false;

	constructor(options: LspManagerOptions) {
		this.#options = options;
	}

	get maxResults(): number {
		return this.#options.maxResults;
	}

	async forFile(filePath: string): Promise<LspDocumentContext> {
		if (this.#closed) throw new Error("LSP manager is closed");
		const config = await this.#configPromise();
		if (!config.enabled) throw new Error("LSP is disabled");
		const absolute = resolve(filePath);
		const languageId = languageIdForFile(absolute) ?? extensionLanguageId(absolute);
		if (!languageId) throw new Error(`No LSP language mapping for ${absolute}`);
		const lower = absolute.toLowerCase();
		const server = config.servers.find(
			(candidate) =>
				candidate.languageIds.includes(languageId) ||
				candidate.extensions.some((extension) => lower.endsWith(extension.toLowerCase())),
		);
		if (!server) throw new Error(`No LSP server configured for ${languageId}`);
		let client = this.#clients.get(server.id);
		if (!client) {
			const options: LspClientOptions = {
				server,
				projectRoot: this.#options.projectRoot,
				requestTimeoutMs: this.#options.requestTimeoutMs,
				...(this.#options.env ? { env: this.#options.env } : {}),
				...(this.#options.onWarning ? { onWarning: this.#options.onWarning } : {}),
				...(this.#options.spawnProcess ? { spawnProcess: this.#options.spawnProcess } : {}),
			};
			client = this.#options.clientFactory ? this.#options.clientFactory(options) : new LspClient(options);
			this.#clients.set(server.id, client);
		}
		return { client, server, languageId };
	}

	async close(): Promise<void> {
		this.#closed = true;
		await Promise.allSettled([...this.#clients.values()].map((client) => client.close()));
		this.#clients.clear();
	}

	#configPromise(): Promise<LspConfigFile> {
		this.#config ??= loadLspConfig({
			homeDir: this.#options.homeDir,
			projectRoot: this.#options.projectRoot,
			...(this.#options.isTrusted ? { isTrusted: this.#options.isTrusted } : {}),
			...(this.#options.readFile ? { readFile: this.#options.readFile } : {}),
			...(this.#options.onWarning ? { onWarning: this.#options.onWarning } : {}),
		});
		return this.#config;
	}
}

function extensionLanguageId(filePath: string): string | undefined {
	const dot = filePath.lastIndexOf(".");
	return dot < 0 ? undefined : filePath.slice(dot).toLowerCase();
}
