import type { ModelCatalog, ModelMetadata } from "./fill.ts";
export { applyModelMetadata } from "./fill.ts";
export type { MetadataFillable, ModelCatalog, ModelMetadata, ReasoningEffortLevel } from "./fill.ts";
/**
 * 把 models.dev `api.json` 解析为按模型 ID 索引的紧凑查找表。
 *
 * 同一模型 ID 可能出现在多个供应商下，逐字段合并，先出现且非空的字段优先，
 * 避免某个供应商的缺失值覆盖另一个供应商已有的值。
 */
export declare function parseCatalog(payload: unknown): ModelCatalog;
/** 在线刷新选项；依赖可注入以便测试与自定义数据源。 */
export interface RefreshCatalogOptions {
	readonly fetch?: typeof fetch;
	readonly now?: () => number;
	readonly cachePath?: string;
	readonly sourceUrl?: string;
	readonly timeoutMs?: number;
}
/**
 * 从 models.dev 拉取最新目录，解析后写入本地缓存。
 * @returns 是否成功刷新并写入缓存。
 */
export declare function refreshModelCatalog(options?: RefreshCatalogOptions): Promise<boolean>;
/** 查询选项；catalog 可覆盖内置快照，用于测试或自定义数据源。 */
export interface LookupCatalogOptions extends RefreshCatalogOptions {
	readonly catalog?: ModelCatalog;
	/** 缓存有效期，默认 24 小时。 */
	readonly cacheTtlMs?: number;
}
/**
 * 按模型 ID 查询元数据。
 *
 * 优先读新鲜磁盘缓存中的值；未命中或缓存过期时退回内置快照，并在后台触发一次
 * 在线刷新（不阻塞本次结果，失败静默）。注入 `catalog` 可完全绕过内置快照与缓存。
 *
 * @returns 命中的元数据，未命中返回 null。
 */
export declare function lookupModelMetadata(id: string, options?: LookupCatalogOptions): Promise<ModelMetadata | null>;
