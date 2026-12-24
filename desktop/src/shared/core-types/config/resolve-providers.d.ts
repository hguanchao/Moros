import type { AppConfig, ModelInputType, ProviderConfig, ProvidersFile } from "./schema.ts";
export interface ResolvedProvider {
	readonly name: string;
	readonly api: ProviderConfig["api"];
	readonly baseUrl: string;
	readonly apiKey: string;
	readonly headers: Readonly<Record<string, string>>;
	readonly timeoutMs: number;
	readonly modelId: string;
	readonly maxTokens: number;
	readonly contextWindow: number;
	readonly reasoning: boolean;
	readonly input: readonly ModelInputType[];
}
export interface ProviderResolutionOptions {
	readonly env?: NodeJS.ProcessEnv;
	readonly signal?: AbortSignal;
	readonly runCommand?: (command: string, signal?: AbortSignal) => Promise<string>;
}
/**
 * 将激活配置解析为可供 LLM 客户端直接使用的供应商与模型设置。
 * @param config 三层合并并校验后的应用配置。
 * @param providers 供应商注册表。
 * @param options 环境变量、取消信号及可替换的密钥命令执行器。
 * @returns 解析后的供应商配置；未指定供应商/模型时返回 undefined。
 */
export declare function resolveActiveProvider(
	config: AppConfig,
	providers: ProvidersFile,
	options?: ProviderResolutionOptions,
): Promise<ResolvedProvider | undefined>;
export declare function isLocalEndpoint(baseUrl: string): boolean;
/** 按协议选择默认环境变量；Google 优先使用 GEMINI_API_KEY，并兼容 GOOGLE_API_KEY。 */
export declare function fallbackApiKey(api: ProviderConfig["api"], env: NodeJS.ProcessEnv): string | undefined;
