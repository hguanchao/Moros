import type { ToolContext, ToolDefinition, ToolResult } from "../../harness/types.ts";
export type SubagentTaskStatus = "running" | "exited" | "stopped" | "error";
export interface SubagentRunResult extends ToolResult {
	readonly steps: number;
	readonly totalTokens: number;
	readonly durationMs: number;
	readonly ok: boolean;
	readonly paused: boolean;
}
export interface SubagentTaskManagerOptions {
	readonly run: (input: {
		readonly id: string;
		readonly sessionId: string;
		readonly task: string;
		readonly signal: AbortSignal;
		readonly log: (text: string) => void;
	}) => Promise<SubagentRunResult>;
	readonly onStarted?: (task: {
		readonly id: string;
		readonly sessionId: string;
		readonly task: string;
	}) => Promise<void> | void;
	readonly onFinished?: (task: {
		readonly id: string;
		readonly sessionId: string;
		readonly status: Exclude<SubagentTaskStatus, "running">;
		readonly result: SubagentRunResult;
	}) => Promise<void> | void;
	readonly onWarning?: (message: string) => void;
}
export declare class SubagentTaskManager {
	#private;
	constructor(options: SubagentTaskManagerOptions);
	start(task: string, context: ToolContext): Promise<string>;
	appendLog(sessionId: string, id: string, text: string): void;
	list(sessionId: string): readonly {
		id: string;
		status: SubagentTaskStatus;
	}[];
	logs(
		sessionId: string,
		id: string,
		offset: number,
	): {
		text: string;
		nextOffset: number;
		truncated: boolean;
	};
	stop(sessionId: string, id: string): Promise<void>;
	hasRunning(sessionId: string): boolean;
	forgetSession(sessionId: string): void;
	dispose(): Promise<void>;
}
export declare function createSubagentTaskTools(options: {
	readonly manager: SubagentTaskManager;
}): readonly ToolDefinition[];
