/**
 * 供应商表单的纯数据逻辑：表单一侧的类型、默认值、与 ProviderView / 上游 /models 的互转。
 *
 * 抽出来是为了能单独测：这些函数决定「打开设置页时看到什么、保存时写回什么」，
 * 一旦把数字字符串解析错，坏的是用户配置文件，而不是界面。
 */
import type { DiscoveredModel } from "@moros/core/config/model-discovery.ts";
import type { ModelMetadata } from "@moros/core/config/model-catalog/fill.ts";
import type { ModelCapability, ModelInputType } from "@moros/core/config/schema.ts";
import type { ProviderView } from "@moros/core/config/settings.ts";
import type { ReasoningEffort } from "@moros/core/llm/types.ts";

/** 输入类型（多选）允许的取值；文本是必选项，其他可选。 */
export const MODEL_INPUT_VALUES: readonly ModelInputType[] = ["text", "image", "video", "pdf"];

/** 能力标签允许的取值，顺序即界面展示顺序。 */
export const MODEL_CAPABILITY_VALUES: readonly ModelCapability[] = [
	"structured-output",
	"web-search",
	"mid-conversation-system",
];

/** 推理档位不接受 "off"：off 在表单里等价于「不支持推理」。 */
export type ReasoningLevel = Exclude<ReasoningEffort, "off">;

export const REASONING_VALUES: readonly ReasoningLevel[] = ["minimal", "low", "medium", "high", "xhigh", "max"];

export interface ModelForm {
	id: string;
	name: string;
	maxTokens: string;
	contextWindow: string;
	input: ModelInputType[];
	capabilities: ModelCapability[];
	reasoningEfforts: ReasoningLevel[];
}

/** 模型发现列表的一行：上游字段优先，缺失项由 models.dev 快照补全后的最终值。 */
export interface DiscoveredRow {
	readonly id: string;
	readonly name: string;
	readonly contextWindow?: number;
	readonly maxTokens?: number;
	readonly reasoning: boolean;
	readonly reasoningEfforts: readonly ReasoningLevel[];
	readonly input: readonly ModelInputType[];
	/** 该模型原本已在列表中，用于打开弹窗时的默认勾选。 */
	readonly added: boolean;
	/** 来自上游 `/models`；false 表示当前列表有、上游未返回的模型（仍可勾选保留或取消移除）。 */
	readonly fromUpstream: boolean;
}

export interface ProviderForm {
	originalName?: string;
	name: string;
	api: ProviderView["api"];
	baseUrl: string;
	apiKey: string;
	timeoutMs: string;
	models: ModelForm[];
}

export interface ModelEditorState {
	readonly index?: number;
	readonly model: ModelForm;
}

/** 当前列表里有、但上游不再返回的模型：补成一行并默认勾选，保证弹窗能表达它的取舍。 */
export function currentModelRow(model: ModelForm): DiscoveredRow {
	const contextWindow = model.contextWindow.trim().length === 0 ? undefined : Number(model.contextWindow);
	const maxTokens = model.maxTokens.trim().length === 0 ? undefined : Number(model.maxTokens);
	return {
		id: model.id.trim(),
		name: model.name.trim(),
		...(contextWindow === undefined || !Number.isFinite(contextWindow) ? {} : { contextWindow }),
		...(maxTokens === undefined || !Number.isFinite(maxTokens) ? {} : { maxTokens }),
		reasoning: model.reasoningEfforts.length > 0,
		reasoningEfforts: model.reasoningEfforts,
		input: ensureInputTypes(model.input),
		added: true,
		fromUpstream: false,
	};
}

/**
 * 合并上游 `/models` 与 models.dev 快照：上游字段优先，缺失才用快照补。
 * reasoning 只要任一来源声明支持即为支持；档位与输入类型按上游优先取。
 */
export function mergeDiscoveredModel(
	model: DiscoveredModel,
	fallback: ModelMetadata | null,
): Omit<DiscoveredRow, "added" | "fromUpstream"> {
	const id = model.id.trim();
	const name = model.name?.trim() || fallback?.name?.trim() || "";
	const reasoning = model.reasoning === true || (fallback?.reasoningEfforts?.length ?? 0) > 0;
	const efforts = model.reasoningEfforts?.length ? model.reasoningEfforts : (fallback?.reasoningEfforts ?? []);
	const input = model.input?.length ? model.input : (fallback?.input ?? ["text"]);
	const contextWindow = model.contextWindow ?? fallback?.contextWindow;
	const maxTokens = model.maxTokens ?? fallback?.maxTokens;
	return {
		id,
		name,
		...(contextWindow === undefined ? {} : { contextWindow }),
		...(maxTokens === undefined ? {} : { maxTokens }),
		reasoning,
		reasoningEfforts: efforts,
		input,
	};
}

/** 过滤非法输入类型并保证 text 在首位：模型至少要能收文本。 */
export function ensureInputTypes(values: readonly string[]): ModelInputType[] {
	const selected = MODEL_INPUT_VALUES.filter((value) => values.includes(value));
	return selected.includes("text") ? selected : ["text", ...selected];
}

/** 过滤未知能力标签，并按固定顺序返回。 */
export function ensureCapabilities(values: readonly string[]): ModelCapability[] {
	return MODEL_CAPABILITY_VALUES.filter((value) => values.includes(value));
}

/** 紧凑显示上下文窗口（十进制口径）：1048576 -> 1M，131072 -> 131K；非法/缺省返回 —。 */
export function formatCompactCount(value: string): string {
	const count = Number(value);
	if (!value.trim() || !Number.isFinite(count) || count <= 0) return "—";
	if (count >= 1_000_000) {
		// 先按一位小数取整再判断：1048576 是 1.048576M，直接 toFixed 会显示成 "1.0M"。
		const millions = Math.round((count / 1_000_000) * 10) / 10;
		return `${Number.isInteger(millions) ? millions : millions.toFixed(1)}M`;
	}
	if (count >= 1_000) return `${Math.round(count / 1_000)}K`;
	return String(count);
}

export function emptyModel(): ModelForm {
	return {
		id: "",
		name: "",
		maxTokens: "8192",
		contextWindow: "",
		input: ["text"],
		capabilities: [],
		reasoningEfforts: [],
	};
}

export function isHttpUrl(value: string): boolean {
	try {
		const url = new URL(value);
		return url.protocol === "http:" || url.protocol === "https:";
	} catch {
		return false;
	}
}

export function emptyForm(): ProviderForm {
	return {
		name: "",
		api: "anthropic-messages",
		baseUrl: "",
		apiKey: "",
		timeoutMs: "120000",
		models: [],
	};
}

export function formFromProvider(provider: ProviderView, fallbackEffort: ReasoningEffort): ProviderForm {
	return {
		originalName: provider.name,
		name: provider.name,
		api: provider.api,
		baseUrl: provider.baseUrl,
		apiKey: "",
		timeoutMs: String(provider.timeoutMs),
		models: provider.models.map((model) => ({
			id: model.id,
			name: model.name ?? "",
			maxTokens: String(model.maxTokens),
			contextWindow: model.contextWindow === undefined ? "" : String(model.contextWindow),
			input: [...model.input],
			capabilities: [...(model.capabilities ?? [])],
			reasoningEfforts: model.reasoning
				? (
						model.reasoningEfforts ?? [model.reasoningEffort ?? (fallbackEffort === "off" ? "medium" : fallbackEffort)]
					).filter((effort): effort is ReasoningLevel => effort !== "off")
				: [],
		})),
	};
}
