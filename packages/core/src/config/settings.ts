import { readFile } from "node:fs/promises";
import { join } from "node:path";

import { z } from "zod";

import { atomicWriteFile } from "../atomic-file.ts";
import { isMissingPath } from "../fs-error.ts";
import { loadConfig } from "./loader.ts";
import {
	ModelSchema,
	parseProvidersFile,
	ProviderSchema,
	type AppConfig,
	type ConfigSkip,
	type ProviderConfig,
} from "./schema.ts";
import { updateGlobalConfig, updateGlobalSettings } from "./writer.ts";
import { isRecord } from "../guards.ts";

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

const optionalNullableUrl = z
	.string()
	.url()
	.refine((value) => ["http:", "https:"].includes(new URL(value).protocol), "Must be HTTP or HTTPS")
	.nullable();

/** 设置页允许写入的全局配置补丁。 */
export const SettingsPatchSchema = z
	.object({
		provider: z.string().min(1).optional(),
		model: z.string().min(1).optional(),
		reasoningEffort: z.enum(["off", "minimal", "low", "medium", "high", "xhigh", "max"]).optional(),
		approval: z.enum(["ask", "auto", "yolo"]).optional(),
		clientIdentity: z.enum(["default", "codex", "claude-code", "opencode", "zcode", "antigravity"]).optional(),
		shellPath: z.string().nullable().optional(),
		proxyMode: z.enum(["system", "direct", "manual"]).optional(),
		httpProxy: optionalNullableUrl.optional(),
		limits: z
			.object({
				maxTurns: z.number().int().nonnegative().optional(),
				spillThreshold: z.number().int().nonnegative().optional(),
				streamIdleTimeoutSec: z.number().nonnegative().optional(),
				maxParallelToolCalls: z.number().int().min(1).max(32).optional(),
			})
			.optional(),
		retry: z
			.object({
				maxRetries: z.number().int().nonnegative().optional(),
				maxDelayMs: z.number().int().nonnegative().optional(),
			})
			.optional(),
		memory: z
			.object({
				enabled: z.boolean().optional(),
				mode: z.enum(["incremental", "explicit_only", "off"]).optional(),
				windowMessages: z.number().int().min(1).max(500).optional(),
				maxInjectChars: z.number().int().min(512).max(25_000).optional(),
			})
			.optional(),
		sandbox: z
			.object({
				enabled: z.boolean().optional(),
				mode: z.enum(["read-only", "workspace-write", "full-access"]).optional(),
				runner: z.enum(["process", "bwrap", "sandbox-exec"]).optional(),
			})
			.optional(),
		compaction: z
			.object({
				compactAt: z.number().min(0).max(1).optional(),
				keepRecent: z.number().min(0).max(1).optional(),
				summaryTimeoutSec: z.number().nonnegative().optional(),
			})
			.optional(),
		ui: z
			.object({
				theme: z.enum(["auto", "light", "dark"]).optional(),
				language: z.enum(["auto", "zh-CN", "en"]).optional(),
				llmTitle: z.boolean().optional(),
				notify: z.enum(["auto", "bell", "desktop", "off"]).optional(),
				fontSize: z.number().int().min(12).max(20).optional(),
				workStepDetail: z.enum(["minimal", "standard", "detailed", "full"]).optional(),
				collapseTiming: z.enum(["never", "immediately", "afterToolCall", "afterAnswer"]).optional(),
				collapsedReplies: z.enum(["all", "last", "key", "none"]).optional(),
				codeWorkspace: z.boolean().optional(),
				codeThemeLight: z.enum(["github-light", "one-light"]).optional(),
				codeThemeDark: z.enum(["github-dark", "one-dark"]).optional(),
				codeLineNumbers: z.boolean().optional(),
				codeWrap: z.boolean().optional(),
				codeFontSize: z.number().int().min(11).max(18).optional(),
			})
			.optional(),
	})
	.strict();

export type SettingsPatch = z.infer<typeof SettingsPatchSchema>;

const ProviderDraftSchema = ProviderSchema.partial()
	.extend({ apiKey: z.string().optional(), models: z.array(ModelSchema).optional() })
	.strict();

/** 供应商新增/编辑补丁；`***` 表示保留原密钥。 */
export type ProviderDraft = z.infer<typeof ProviderDraftSchema>;

function configPath(homeDir: string): string {
	return join(homeDir, ".moros", "config.toml");
}

function providersPath(homeDir: string): string {
	return join(homeDir, ".moros", "providers.json");
}

/** 读取设置快照；密钥脱敏，明文只显示 `***`。 */
export async function readSettings(homeDir: string): Promise<SettingsSnapshot> {
	const loaded = await loadConfig({ homeDir });
	const providers = Object.entries(loaded.providers.providers).map(([name, provider]): ProviderView => {
		const { apiKey, headers, ...rest } = provider;
		return {
			name,
			...rest,
			apiKey: describeSecret(apiKey),
			...(headers ? { headers: maskHeaders(headers) } : {}),
		};
	});
	return {
		config: loaded.config,
		providers,
		skipped: loaded.skipped,
		configPath: configPath(homeDir),
		providersPath: providersPath(homeDir),
	};
}

/**
 * 写回全局配置补丁。
 * @throws 补丁不合法或配置文件损坏时抛出错误。
 */
export async function writeSettings(homeDir: string, patch: SettingsPatch): Promise<SettingsSnapshot> {
	const parsed = SettingsPatchSchema.parse(patch);
	await updateGlobalSettings(parsed, { homeDir });
	return readSettings(homeDir);
}

/** 读取原始密钥表达式（可能是 `${ENV}` 或 `!command`，不解析成真实值）。 */
export async function revealProviderSecret(homeDir: string, name: string): Promise<string> {
	const raw = await readProvidersJson(homeDir);
	const provider = raw.providers[name];
	if (!provider) throw new Error(`Unknown provider: ${name}`);
	return provider.apiKey ?? "";
}

/**
 * 新增或更新供应商；未提供的字段沿用原值，apiKey 为 `***` 时保留原密钥。
 * @throws 合并后条目未通过校验时抛出错误，文件不会被改写。
 */
export async function upsertProvider(homeDir: string, name: string, draft: ProviderDraft): Promise<SettingsSnapshot> {
	if (name.trim().length === 0) throw new Error("Provider name must not be empty");
	const parsed = ProviderDraftSchema.parse(draft);
	const raw = await readProvidersJson(homeDir);
	const existing = raw.providers[name];
	const { apiKey: draftKey, ...rest } = stripUndefined(parsed);
	const merged = {
		...(existing ?? {}),
		...rest,
		...(draftKey === undefined || draftKey === "***" ? {} : { apiKey: draftKey }),
	};
	if (merged.apiKey === undefined) merged.apiKey = "";
	delete merged.models;
	const models = parsed.models ?? existing?.models ?? [];
	merged.models = models;
	const candidate = { providers: { ...raw.providers, [name]: merged } };
	const validated = parseProvidersFile(candidate);
	if (!validated.providers.providers[name]) {
		const reason = validated.skipped.find((skip) => skip.path === `providers.${name}`)?.reason ?? "invalid provider";
		throw new Error(`Invalid provider ${name}: ${reason}`);
	}
	await writeProvidersJson(homeDir, candidate);
	await clearInvalidDefaultSelection(homeDir);
	return readSettings(homeDir);
}

/**
 * 重命名供应商；保留原配置的全部字段（含密钥与 headers）。
 * 新名须非空且不与已有供应商冲突；未找到旧名时抛错。
 */
export async function renameProvider(homeDir: string, from: string, to: string): Promise<SettingsSnapshot> {
	const nextName = to.trim();
	if (nextName.length === 0) throw new Error("Provider name must not be empty");
	const raw = await readProvidersJson(homeDir);
	const provider = raw.providers[from];
	if (!provider) throw new Error(`Unknown provider: ${from}`);
	if (from !== nextName && raw.providers[nextName]) throw new Error(`Provider ${nextName} already exists`);
	const providers = { ...raw.providers };
	delete providers[from];
	providers[nextName] = provider;
	const candidate = { providers };
	const validated = parseProvidersFile(candidate);
	if (!validated.providers.providers[nextName]) {
		const reason =
			validated.skipped.find((skip) => skip.path === `providers.${nextName}`)?.reason ?? "invalid provider";
		throw new Error(`Invalid provider ${nextName}: ${reason}`);
	}
	await writeProvidersJson(homeDir, candidate);
	// 若该供应商是当前激活项，同步更新 config.toml 的 provider 引用，避免指向旧名。
	if (from !== nextName) {
		const active = (await loadConfig({ homeDir })).config.provider;
		if (active === from) await updateGlobalConfig({ provider: nextName }, { homeDir });
	}
	await clearInvalidDefaultSelection(homeDir);
	return readSettings(homeDir);
}

/** 删除供应商；不存在时抛错。 */
export async function deleteProvider(homeDir: string, name: string): Promise<SettingsSnapshot> {
	const raw = await readProvidersJson(homeDir);
	if (!raw.providers[name]) throw new Error(`Unknown provider: ${name}`);
	const providers = { ...raw.providers };
	delete providers[name];
	await writeProvidersJson(homeDir, { providers });
	await clearInvalidDefaultSelection(homeDir);
	return readSettings(homeDir);
}

/**
 * 供应商注册表变更后清理失效的默认模型引用：config.toml 指向已删除的供应商/模型时，
 * 视图会显示幽灵模型、发送时直接报错；清空后回到「未选择」，由用户重新选择。
 */
async function clearInvalidDefaultSelection(homeDir: string): Promise<void> {
	const loaded = await loadConfig({ homeDir });
	const { provider, model } = loaded.config;
	if (provider === undefined && model === undefined) return;
	const registered =
		provider !== undefined &&
		model !== undefined &&
		loaded.providers.providers[provider]?.models.some((candidate) => candidate.id === model) === true;
	if (!registered) await updateGlobalSettings({ provider: null, model: null }, { homeDir });
}

interface RawProviders {
	providers: Record<string, Partial<ProviderConfig> & { models?: ProviderConfig["models"] }>;
}

/** 读取原始 providers.json；缺失时返回空表，损坏时抛错。 */
async function readProvidersJson(homeDir: string): Promise<RawProviders> {
	const path = providersPath(homeDir);
	try {
		const value: unknown = JSON.parse(await readFile(path, "utf8"));
		if (!isRecord(value) || !isRecord(value.providers)) return { providers: {} };
		return value as unknown as RawProviders;
	} catch (error) {
		if (isMissingPath(error)) return { providers: {} };
		throw new Error(`Cannot read provider registry ${path}`, { cause: error });
	}
}

async function writeProvidersJson(homeDir: string, value: unknown): Promise<void> {
	await atomicWriteFile(providersPath(homeDir), `${JSON.stringify(value, null, 2)}\n`);
}

function describeSecret(value: string): SecretView {
	if (value.length === 0) return { display: "", source: "empty" };
	if (/^\$\{[A-Za-z_][A-Za-z0-9_]*\}$/.test(value)) return { display: value, source: "env" };
	if (value.startsWith("!")) return { display: value, source: "command" };
	return { display: "***", source: "literal" };
}

function maskHeaders(headers: Readonly<Record<string, string>>): Record<string, string> {
	return Object.fromEntries(
		Object.entries(headers).map(([key, value]) => [
			key,
			/api.?key|authorization|cookie|secret|token|password/i.test(key) ? "***" : value,
		]),
	);
}

function stripUndefined<T extends Record<string, unknown>>(value: T): Partial<T> {
	return Object.fromEntries(Object.entries(value).filter(([, child]) => child !== undefined)) as Partial<T>;
}
