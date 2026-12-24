import { LspClient, type LspClientOptions } from "./client.ts";
import { type LspConfigOptions, type LspServerConfig } from "./config.ts";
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
export declare class LspManager {
	#private;
	constructor(options: LspManagerOptions);
	get maxResults(): number;
	forFile(filePath: string): Promise<LspDocumentContext>;
	close(): Promise<void>;
}
