import { z } from "zod";
import { type AppConfig, type ConfigSkip, type ProviderConfig } from "./schema.ts";
/** 密钥来源：空、环境变量、`!command` 或明文。 */
export type SecretSource = "empty" | "env" | "command" | "literal";
export interface SecretView {
	/** 展示文本：环境变量/命令显示表达式，明文只显示掩码。 */
	readonly display: string;
	readonly source: SecretSource;
}
/** 设置页可见的供应商；不含明文密钥。 */
export interface ProviderView {
	readonly name: string;
	readonly api: ProviderConfig["api"];
	readonly baseUrl: string;
	readonly timeoutMs: number;
	readonly apiKey: SecretView;
	readonly headers?: Readonly<Record<string, string>>;
	readonly models: ProviderConfig["models"];
}
export interface SettingsSnapshot {
	readonly config: AppConfig;
	readonly providers: readonly ProviderView[];
	readonly skipped: readonly ConfigSkip[];
	readonly configPath: string;
	readonly providersPath: string;
}
/** 设置页允许写入的全局配置补丁。 */
export declare const SettingsPatchSchema: z.ZodObject<
	{
		provider: z.ZodOptional<z.ZodString>;
		model: z.ZodOptional<z.ZodString>;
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
		approval: z.ZodOptional<
			z.ZodEnum<{
				ask: "ask";
				auto: "auto";
				yolo: "yolo";
			}>
		>;
		clientIdentity: z.ZodOptional<
			z.ZodEnum<{
				default: "default";
				codex: "codex";
				"claude-code": "claude-code";
				opencode: "opencode";
				zcode: "zcode";
				antigravity: "antigravity";
			}>
		>;
		shellPath: z.ZodOptional<z.ZodNullable<z.ZodString>>;
		proxyMode: z.ZodOptional<
			z.ZodEnum<{
				system: "system";
				direct: "direct";
				manual: "manual";
			}>
		>;
		httpProxy: z.ZodOptional<z.ZodNullable<z.ZodString>>;
		limits: z.ZodOptional<
			z.ZodObject<
				{
					maxTurns: z.ZodOptional<z.ZodNumber>;
					spillThreshold: z.ZodOptional<z.ZodNumber>;
					streamIdleTimeoutSec: z.ZodOptional<z.ZodNumber>;
					maxParallelToolCalls: z.ZodOptional<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		retry: z.ZodOptional<
			z.ZodObject<
				{
					maxRetries: z.ZodOptional<z.ZodNumber>;
					maxDelayMs: z.ZodOptional<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		memory: z.ZodOptional<
			z.ZodObject<
				{
					enabled: z.ZodOptional<z.ZodBoolean>;
					mode: z.ZodOptional<
						z.ZodEnum<{
							off: "off";
							incremental: "incremental";
							explicit_only: "explicit_only";
						}>
					>;
					windowMessages: z.ZodOptional<z.ZodNumber>;
					maxInjectChars: z.ZodOptional<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		lsp: z.ZodOptional<
			z.ZodObject<
				{
					enabled: z.ZodOptional<z.ZodBoolean>;
					requestTimeoutMs: z.ZodOptional<z.ZodNumber>;
					maxResults: z.ZodOptional<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		compaction: z.ZodOptional<
			z.ZodObject<
				{
					compactAt: z.ZodOptional<z.ZodNumber>;
					keepRecent: z.ZodOptional<z.ZodNumber>;
					summaryTimeoutSec: z.ZodOptional<z.ZodNumber>;
				},
				z.core.$strip
			>
		>;
		ui: z.ZodOptional<
			z.ZodObject<
				{
					theme: z.ZodOptional<
						z.ZodEnum<{
							auto: "auto";
							light: "light";
							dark: "dark";
						}>
					>;
					language: z.ZodOptional<
						z.ZodEnum<{
							auto: "auto";
							"zh-CN": "zh-CN";
							en: "en";
						}>
					>;
					notify: z.ZodOptional<
						z.ZodEnum<{
							off: "off";
							auto: "auto";
							bell: "bell";
							desktop: "desktop";
						}>
					>;
					fontSize: z.ZodOptional<z.ZodNumber>;
					workStepDetail: z.ZodOptional<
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
	},
	z.core.$strict
>;
export type SettingsPatch = z.infer<typeof SettingsPatchSchema>;
declare const ProviderDraftSchema: z.ZodObject<
	{
		api: z.ZodOptional<
			z.ZodEnum<{
				"anthropic-messages": "anthropic-messages";
				"chat-completions": "chat-completions";
				responses: "responses";
				"google-generative-ai": "google-generative-ai";
			}>
		>;
		baseUrl: z.ZodOptional<z.ZodString>;
		headers: z.ZodOptional<z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodString>>>;
		timeoutMs: z.ZodOptional<z.ZodDefault<z.ZodNumber>>;
		apiKey: z.ZodOptional<z.ZodString>;
		models: z.ZodOptional<
			z.ZodArray<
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
			>
		>;
	},
	z.core.$strict
>;
/** 供应商新增/编辑补丁；`***` 表示保留原密钥。 */
export type ProviderDraft = z.infer<typeof ProviderDraftSchema>;
/** 读取设置快照；密钥脱敏，明文只显示 `***`。 */
export declare function readSettings(homeDir: string): Promise<SettingsSnapshot>;
/**
 * 写回全局配置补丁。
 * @throws 补丁不合法或配置文件损坏时抛出错误。
 */
export declare function writeSettings(homeDir: string, patch: SettingsPatch): Promise<SettingsSnapshot>;
/** 读取原始密钥表达式（可能是 `${ENV}` 或 `!command`，不解析成真实值）。 */
export declare function revealProviderSecret(homeDir: string, name: string): Promise<string>;
/**
 * 新增或更新供应商；未提供的字段沿用原值，apiKey 为 `***` 时保留原密钥。
 * @throws 合并后条目未通过校验时抛出错误，文件不会被改写。
 */
export declare function upsertProvider(homeDir: string, name: string, draft: ProviderDraft): Promise<SettingsSnapshot>;
/**
 * 重命名供应商；保留原配置的全部字段（含密钥与 headers）。
 * 新名须非空且不与已有供应商冲突；未找到旧名时抛错。
 */
export declare function renameProvider(homeDir: string, from: string, to: string): Promise<SettingsSnapshot>;
/** 删除供应商；不存在时抛错。 */
export declare function deleteProvider(homeDir: string, name: string): Promise<SettingsSnapshot>;
export {};
