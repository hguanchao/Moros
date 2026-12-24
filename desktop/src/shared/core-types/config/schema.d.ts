import { z } from "zod";
import type { McpServerConfig } from "../mcp/types.ts";
export declare const ModelInputTypeSchema: z.ZodEnum<{
	text: "text";
	image: "image";
	video: "video";
	pdf: "pdf";
}>;
export declare const ModelCapabilitySchema: z.ZodEnum<{
	"structured-output": "structured-output";
	"web-search": "web-search";
	"mid-conversation-system": "mid-conversation-system";
}>;
export declare const ModelSchema: z.ZodObject<
	{
		id: z.ZodString;
		name: z.ZodOptional<z.ZodString>;
		contextWindow: z.ZodOptional<z.ZodNumber>;
		maxTokens: z.ZodNumber;
		reasoning: z.ZodBoolean;
		reasoningEffort: z.ZodOptional<
			z.ZodEnum<{
				off: "off";
				minimal: "minimal";
				low: "low";
				medium: "medium";
				high: "high";
				xhigh: "xhigh";
				max: "max";
			}>
		>;
		reasoningEfforts: z.ZodOptional<
			z.ZodArray<
				z.ZodEnum<{
					minimal: "minimal";
					low: "low";
					medium: "medium";
					high: "high";
					xhigh: "xhigh";
					max: "max";
				}>
			>
		>;
		input: z.ZodDefault<
			z.ZodArray<
				z.ZodEnum<{
					text: "text";
					image: "image";
					video: "video";
					pdf: "pdf";
				}>
			>
		>;
		capabilities: z.ZodOptional<
			z.ZodArray<
				z.ZodEnum<{
					"structured-output": "structured-output";
					"web-search": "web-search";
					"mid-conversation-system": "mid-conversation-system";
				}>
			>
		>;
		cost: z.ZodOptional<
			z.ZodObject<
				{
					input: z.ZodNumber;
					output: z.ZodNumber;
					cacheRead: z.ZodOptional<z.ZodNumber>;
					cacheWrite: z.ZodOptional<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
	},
	z.core.$strip
>;
export declare const ProviderSchema: z.ZodObject<
	{
		api: z.ZodEnum<{
			"anthropic-messages": "anthropic-messages";
			"chat-completions": "chat-completions";
			responses: "responses";
			"google-generative-ai": "google-generative-ai";
		}>;
		baseUrl: z.ZodString;
		apiKey: z.ZodDefault<z.ZodString>;
		headers: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodString>>;
		timeoutMs: z.ZodDefault<z.ZodNumber>;
		models: z.ZodArray<
			z.ZodObject<
				{
					id: z.ZodString;
					name: z.ZodOptional<z.ZodString>;
					contextWindow: z.ZodOptional<z.ZodNumber>;
					maxTokens: z.ZodNumber;
					reasoning: z.ZodBoolean;
					reasoningEffort: z.ZodOptional<
						z.ZodEnum<{
							off: "off";
							minimal: "minimal";
							low: "low";
							medium: "medium";
							high: "high";
							xhigh: "xhigh";
							max: "max";
						}>
					>;
					reasoningEfforts: z.ZodOptional<
						z.ZodArray<
							z.ZodEnum<{
								minimal: "minimal";
								low: "low";
								medium: "medium";
								high: "high";
								xhigh: "xhigh";
								max: "max";
							}>
						>
					>;
					input: z.ZodDefault<
						z.ZodArray<
							z.ZodEnum<{
								text: "text";
								image: "image";
								video: "video";
								pdf: "pdf";
							}>
						>
					>;
					capabilities: z.ZodOptional<
						z.ZodArray<
							z.ZodEnum<{
								"structured-output": "structured-output";
								"web-search": "web-search";
								"mid-conversation-system": "mid-conversation-system";
							}>
						>
					>;
					cost: z.ZodOptional<
						z.ZodObject<
							{
								input: z.ZodNumber;
								output: z.ZodNumber;
								cacheRead: z.ZodOptional<z.ZodNumber>;
								cacheWrite: z.ZodOptional<z.ZodNumber>;
							},
							z.core.$strip
						>
					>;
				},
				z.core.$strip
			>
		>;
	},
	z.core.$strip
>;
export declare const ProvidersFileSchema: z.ZodObject<
	{
		providers: z.ZodRecord<
			z.ZodString,
			z.ZodObject<
				{
					api: z.ZodEnum<{
						"anthropic-messages": "anthropic-messages";
						"chat-completions": "chat-completions";
						responses: "responses";
						"google-generative-ai": "google-generative-ai";
					}>;
					baseUrl: z.ZodString;
					apiKey: z.ZodDefault<z.ZodString>;
					headers: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodString>>;
					timeoutMs: z.ZodDefault<z.ZodNumber>;
					models: z.ZodArray<
						z.ZodObject<
							{
								id: z.ZodString;
								name: z.ZodOptional<z.ZodString>;
								contextWindow: z.ZodOptional<z.ZodNumber>;
								maxTokens: z.ZodNumber;
								reasoning: z.ZodBoolean;
								reasoningEffort: z.ZodOptional<
									z.ZodEnum<{
										off: "off";
										minimal: "minimal";
										low: "low";
										medium: "medium";
										high: "high";
										xhigh: "xhigh";
										max: "max";
									}>
								>;
								reasoningEfforts: z.ZodOptional<
									z.ZodArray<
										z.ZodEnum<{
											minimal: "minimal";
											low: "low";
											medium: "medium";
											high: "high";
											xhigh: "xhigh";
											max: "max";
										}>
									>
								>;
								input: z.ZodDefault<
									z.ZodArray<
										z.ZodEnum<{
											text: "text";
											image: "image";
											video: "video";
											pdf: "pdf";
										}>
									>
								>;
								capabilities: z.ZodOptional<
									z.ZodArray<
										z.ZodEnum<{
											"structured-output": "structured-output";
											"web-search": "web-search";
											"mid-conversation-system": "mid-conversation-system";
										}>
									>
								>;
								cost: z.ZodOptional<
									z.ZodObject<
										{
											input: z.ZodNumber;
											output: z.ZodNumber;
											cacheRead: z.ZodOptional<z.ZodNumber>;
											cacheWrite: z.ZodOptional<z.ZodNumber>;
										},
										z.core.$strip
									>
								>;
							},
							z.core.$strip
						>
					>;
				},
				z.core.$strip
			>
		>;
	},
	z.core.$strip
>;
declare const ConfigSchema: z.ZodObject<
	{
		provider: z.ZodOptional<z.ZodString>;
		model: z.ZodOptional<z.ZodString>;
		compactModel: z.ZodOptional<z.ZodString>;
		reviewModel: z.ZodOptional<z.ZodString>;
		reasoningEffort: z.ZodDefault<
			z.ZodEnum<{
				off: "off";
				minimal: "minimal";
				low: "low";
				medium: "medium";
				high: "high";
				xhigh: "xhigh";
				max: "max";
			}>
		>;
		approval: z.ZodDefault<
			z.ZodEnum<{
				ask: "ask";
				auto: "auto";
				yolo: "yolo";
			}>
		>;
		clientIdentity: z.ZodDefault<
			z.ZodEnum<{
				default: "default";
				codex: "codex";
				"claude-code": "claude-code";
				opencode: "opencode";
				zcode: "zcode";
				antigravity: "antigravity";
			}>
		>;
		shellPath: z.ZodOptional<z.ZodString>;
		proxyMode: z.ZodDefault<
			z.ZodEnum<{
				system: "system";
				direct: "direct";
				manual: "manual";
			}>
		>;
		httpProxy: z.ZodOptional<z.ZodString>;
		limits: z.ZodDefault<
			z.ZodObject<
				{
					maxTurns: z.ZodDefault<z.ZodNumber>;
					spillThreshold: z.ZodDefault<z.ZodNumber>;
					streamIdleTimeoutSec: z.ZodDefault<z.ZodNumber>;
					reviewTimeoutSec: z.ZodDefault<z.ZodNumber>;
					maxParallelToolCalls: z.ZodDefault<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		memory: z.ZodDefault<
			z.ZodObject<
				{
					enabled: z.ZodDefault<z.ZodBoolean>;
					mode: z.ZodDefault<
						z.ZodEnum<{
							off: "off";
							incremental: "incremental";
							explicit_only: "explicit_only";
						}>
					>;
					windowMessages: z.ZodDefault<z.ZodNumber>;
					maxInjectChars: z.ZodDefault<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		lsp: z.ZodDefault<
			z.ZodObject<
				{
					enabled: z.ZodDefault<z.ZodBoolean>;
					requestTimeoutMs: z.ZodDefault<z.ZodNumber>;
					maxResults: z.ZodDefault<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		retry: z.ZodDefault<
			z.ZodObject<
				{
					maxRetries: z.ZodDefault<z.ZodNumber>;
					maxDelayMs: z.ZodDefault<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		compaction: z.ZodDefault<
			z.ZodObject<
				{
					compactAt: z.ZodDefault<z.ZodNumber>;
					keepRecent: z.ZodDefault<z.ZodNumber>;
					summaryTimeoutSec: z.ZodDefault<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		ui: z.ZodDefault<
			z.ZodObject<
				{
					theme: z.ZodDefault<
						z.ZodEnum<{
							auto: "auto";
							light: "light";
							dark: "dark";
						}>
					>;
					language: z.ZodDefault<
						z.ZodEnum<{
							auto: "auto";
							"zh-CN": "zh-CN";
							en: "en";
						}>
					>;
					notify: z.ZodDefault<
						z.ZodEnum<{
							off: "off";
							auto: "auto";
							bell: "bell";
							desktop: "desktop";
						}>
					>;
					fontSize: z.ZodDefault<z.ZodNumber>;
					workStepDetail: z.ZodDefault<
						z.ZodEnum<{
							minimal: "minimal";
							standard: "standard";
							detailed: "detailed";
							full: "full";
						}>
					>;
				},
				z.core.$strip
			>
		>;
		trusts: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodBoolean>>;
	},
	z.core.$strip
>;
export type ModelInputType = z.infer<typeof ModelInputTypeSchema>;
export type ModelCapability = z.infer<typeof ModelCapabilitySchema>;
export type ProviderConfig = z.infer<typeof ProviderSchema>;
export type ProvidersFile = z.infer<typeof ProvidersFileSchema>;
/** 应用配置；MCP server 表由 `[mcp_servers]` 单独解析，校验失败的条目只跳过自己。 */
export type AppConfig = z.infer<typeof ConfigSchema> & {
	readonly mcpServers: readonly McpServerConfig[];
};
/** 被逐条容错跳过的坏条目：path 定位到 providers.json / config.toml 里的具体位置。 */
export interface ConfigSkip {
	/** 条目路径，如 `providers.foo.models[2]` 或 config.toml 的未知键名。 */
	readonly path: string;
	/** 跳过原因（校验问题的简述）。 */
	readonly reason: string;
}
export interface ParsedProvidersFile {
	/** 通过校验的注册表（与 providers.json 同构的文件形态）。 */
	readonly providers: ProvidersFile;
	readonly skipped: readonly ConfigSkip[];
}
/**
 * 校验供应商注册表（逐条容错，ADR-15）。
 *
 * 一个坏条目只跳过它自己并记入 skipped，好条目照常进注册表——手写一个不合规条目
 * 不再把整个注册表（连同 /model 的自助修复入口）拖死。容错粒度两级：供应商骨架
 * 与其下每个模型各自独立校验；模型 ID 在供应商内唯一，冲突时保留首个、后续跳过。
 * 明确的空模型数组保留供应商；非空数组中的模型全部无效时仍跳过供应商。
 * 条目里的未知字段剥离（不记录）。
 * @param value 从 JSON 文件或其他外部来源读取的值。
 * @returns 通过校验的注册表与被跳过条目的清单。
 * @throws 顶层结构损坏（providers 字段缺失或不是对象）时抛出——文件级损坏无法定位条目。
 */
export declare function parseProvidersFile(value: unknown): ParsedProvidersFile;
/**
 * 校验合并后的 TOML 配置（未知键剥离并记录，ADR-15）。
 *
 * 顶层与四个嵌套组里的未知键不再让整个配置加载失败——手写错别字键或自定义小节
 * 只会被剥离并记入 skipped（doctor 与界面启动警告展示），其余配置照常生效。
 * 双拼写并存（如 reasoning_effort 与 reasoningEffort）仍属配置错误，由
 * normalizeConfigKeys 硬拒：歧义配置不能静默任选。
 * @param value 合并归一后的原始配置值。
 * @returns 校验后的配置与被剥离未知键的清单。
 */
export declare function parseConfig(
	value: unknown,
	mcpServers?: unknown,
): {
	config: AppConfig;
	skipped: ConfigSkip[];
};
export interface ParsedProvidersFile {
	readonly providers: ProvidersFile;
	readonly skipped: readonly ConfigSkip[];
}
export {};
