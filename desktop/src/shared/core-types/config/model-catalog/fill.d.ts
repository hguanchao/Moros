import type { ReasoningEffort } from "../../llm/types.ts";
import type { ModelInputType } from "../schema.ts";
/** models.dev 可回填到本地模型表单的推理档位（不含 off）。 */
export type ReasoningEffortLevel = Exclude<ReasoningEffort, "off">;
/**
 * 单个模型可从 models.dev 回填的元数据；字段缺省表示数据源未提供。
 * 该类型供浏览器与 Node 两侧共用，请勿引入任何 Node 依赖。
 */
export interface ModelMetadata {
	readonly name?: string;
	/** 上下文窗口 = models.dev `limit.context`。 */
	readonly contextWindow?: number;
	/** 最大生成 Token = models.dev `limit.output`。 */
	readonly maxTokens?: number;
	readonly input?: readonly ModelInputType[];
	readonly reasoningEfforts?: readonly ReasoningEffortLevel[];
}
/** 紧凑查找表：模型 ID → 元数据。 */
export type ModelCatalog = Readonly<Record<string, ModelMetadata>>;
/** 可被元数据回填的表单字段子集；fill 时逐字段比对默认值。 */
export interface MetadataFillable {
	name: string;
	contextWindow: string;
	maxTokens: string;
	input: ModelInputType[];
	reasoningEfforts: ReasoningEffortLevel[];
}
/**
 * 把元数据填入表单，仅当字段仍等于默认值（即用户未修改）时才覆盖。
 * 返回新对象，不修改入参。
 */
export declare function applyModelMetadata<T extends MetadataFillable>(
	current: T,
	defaults: T,
	metadata: ModelMetadata,
): T;
