import type { ModelMetadata } from "@moros/core/config/model-catalog/fill.ts";
import type { ModelInputType } from "@moros/core/config/schema.ts";
import type { ReasoningEffort } from "@moros/core/llm/types.ts";

type ReasoningEffortLevel = Exclude<ReasoningEffort, "off">;

export interface MetadataFillable {
	name: string;
	contextWindow: string;
	maxTokens: string;
	input: ModelInputType[];
	reasoningEfforts: ReasoningEffortLevel[];
}

function sameArray(a: readonly string[] | undefined, b: readonly string[] | undefined): boolean {
	if (a === b) return true;
	if (a === undefined || b === undefined || a.length !== b.length) return false;
	return a.every((value, index) => value === b[index]);
}

/** 把元数据填入表单，仅覆盖仍等于默认值的字段；返回新对象。 */
export function applyModelMetadata<T extends MetadataFillable>(current: T, defaults: T, metadata: ModelMetadata): T {
	const next: T = { ...current };
	if (current.name === defaults.name && metadata.name !== undefined) next.name = metadata.name;
	if (current.contextWindow === defaults.contextWindow && metadata.contextWindow !== undefined) {
		next.contextWindow = String(metadata.contextWindow);
	}
	if (current.maxTokens === defaults.maxTokens && metadata.maxTokens !== undefined) {
		next.maxTokens = String(metadata.maxTokens);
	}
	if (sameArray(current.input, defaults.input) && metadata.input !== undefined) {
		next.input = [...metadata.input] as T["input"];
	}
	if (sameArray(current.reasoningEfforts, defaults.reasoningEfforts) && metadata.reasoningEfforts !== undefined) {
		next.reasoningEfforts = [...metadata.reasoningEfforts] as T["reasoningEfforts"];
	}
	return next;
}
