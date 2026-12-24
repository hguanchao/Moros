import type { ReasoningEffort } from "../llm/types.ts";
import type { ModelInputType, ProviderConfig } from "./schema.ts";
/** 供应商 `/models` 接口返回的模型条目；能力字段取决于上游是否提供。 */
export interface DiscoveredModel {
	readonly id: string;
	readonly name?: string;
	/** 上下文窗口（context_window / context_length）。 */
	readonly contextWindow?: number;
	/** 最大生成 Token（max_output_tokens）：写入模型表单的 maxTokens，控制单次生成上限。 */
	readonly maxTokens?: number;
	readonly input?: readonly ModelInputType[];
	/** 上游是否声明支持推理。 */
	readonly reasoning?: boolean;
	readonly reasoningEfforts?: readonly Exclude<ReasoningEffort, "off">[];
}
/** 读取供应商可用模型的请求；API Key 支持 `${ENV}` 与 `!command` 表达式。 */
export interface DiscoverProviderModelsInput {
	readonly api: ProviderConfig["api"];
	readonly baseUrl: string;
	readonly apiKey: string;
	readonly timeoutMs?: number;
}
/** UI 发起的模型发现请求：可直接提供密钥，或复用已保存供应商的密钥。 */
export interface DiscoverModelsRequest {
	readonly api: ProviderConfig["api"];
	readonly baseUrl: string;
	readonly apiKey?: string;
	readonly providerName?: string;
	readonly timeoutMs?: number;
}
export interface DiscoverProviderModelsOptions {
	readonly fetch?: typeof fetch;
	readonly env?: NodeJS.ProcessEnv;
	readonly signal?: AbortSignal;
}
/**
 * UI 发起的模型连通性测试请求；使用当前表单中的供应商配置直接向模型发一条最小请求。
 * apiKey 可直接提供，或通过 providerName 复用已保存供应商的密钥。
 */
export interface TestModelRequest {
	readonly api: ProviderConfig["api"];
	readonly baseUrl: string;
	readonly modelId: string;
	readonly apiKey?: string;
	readonly providerName?: string;
	readonly timeoutMs?: number;
	readonly httpProxy?: string;
}
/** 模型测试结果；ok=false 时 error 携带面向用户的简短原因。 */
export interface TestModelResult {
	readonly ok: boolean;
	/** 请求耗时（毫秒）。 */
	readonly durationMs: number;
	/** 供应商回包的正文预览（截断到合理长度），仅成功时有值。 */
	readonly text?: string;
	/** 失败原因；对外已脱敏，不含堆栈与密钥。 */
	readonly error?: string;
}
/**
 * 从供应商的 `/models` 接口读取模型列表；只发 GET，不修改任何配置。
 * @param input 供应商 API 类型、Base URL、密钥表达式，可选超时时间。
 * @param options 可注入的 fetch、环境变量与取消信号，便于测试与代理场景扩展。
 * @returns 去重后的模型条目，保留供应商返回顺序。
 * @throws Base URL 非法、密钥缺失/解析失败、请求失败或响应不是模型列表时。
 */
export declare function discoverProviderModels(
	input: DiscoverProviderModelsInput,
	options?: DiscoverProviderModelsOptions,
): Promise<readonly DiscoveredModel[]>;
