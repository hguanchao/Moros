import type { Mode, PipelineOptions, PipelineResult } from "./types.ts";
export interface RollbackPlan {
	readonly files: readonly string[];
	readonly restored: number;
	readonly removed: number;
}
/** 所有工具调用唯一入口，按固定次序完成校验、授权、快照、执行与审计。 */
export declare class ToolPipeline {
	#private;
	constructor(options: PipelineOptions);
	/** 为后续调用替换策略配置；已经通过审批或正在执行的调用不变更。 */
	setPolicy(mode: Mode, approval: "ask" | "auto" | "yolo"): void;
	/** 运行已注册工具；调用、结果与管控事件统一追加到会话事件流。 */
	run(name: string, rawArgs: unknown, corr: string, signal?: AbortSignal, toolCallId?: string): Promise<PipelineResult>;
	/** 回滚最近一次文件变更，并追加反向快照以支持再次回滚。 */
	rollbackStep(options?: { readonly dryRun?: boolean }): Promise<RollbackPlan>;
	/**
	 * 恢复到指定快照记录（checkpoint）：把该记录里文件的 before 状态写回。
	 * @param id 快照记录 id。
	 * @returns 恢复与删除的文件数。
	 * @throws 记录不存在时抛出错误。
	 */
	restoreCheckpoint(
		id: string,
		options?: {
			readonly dryRun?: boolean;
		},
	): Promise<{
		restored: number;
		removed: number;
	}>;
	/** 按首次快照状态恢复本会话全部已改文件。 */
	rollbackTask(options?: { readonly dryRun?: boolean }): Promise<RollbackPlan>;
}
