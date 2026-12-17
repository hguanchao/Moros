import { randomUUID } from "node:crypto";

import { z } from "zod";

import type { ToolContext, ToolDefinition, ToolResult } from "../../harness/types.ts";
import { utf8BoundaryStart } from "../tool-utils.ts";

const MAX_LOG_BYTES = 16 * 1024;
const MAX_ACTIVE_TASKS = 8;
const MAX_RETAINED_TASKS = 50;

const TASK_ID_SCHEMA = z.object({ taskId: z.string().uuid() });
const START_SCHEMA = z.object({
	task: z.string().min(1).describe("Complete, self-contained instructions for the background subagent."),
	role: z.string().min(1).max(80).optional().describe("Optional role label shown in the team and progress events."),
});
const LOGS_SCHEMA = TASK_ID_SCHEMA.extend({ offset: z.number().int().nonnegative().default(0) });

export type SubagentTaskStatus = "running" | "exited" | "stopped" | "error";

export interface SubagentRunResult extends ToolResult {
	readonly steps: number;
	readonly totalTokens: number;
	readonly durationMs: number;
	readonly ok: boolean;
	readonly paused: boolean;
}

interface SubagentTask {
	readonly id: string;
	readonly sessionId: string;
	readonly task: string;
	readonly role?: string;
	readonly teamId?: string;
	readonly controller: AbortController;
	readonly startedAt: number;
	status: SubagentTaskStatus;
	output: Buffer;
	outputEnd: number;
	settled: boolean;
	closed: Promise<void>;
}

export interface SubagentTaskManagerOptions {
	readonly run: (input: {
		readonly id: string;
		readonly sessionId: string;
		readonly task: string;
		readonly role?: string;
		readonly teamId?: string;
		readonly signal: AbortSignal;
		readonly log: (text: string) => void;
	}) => Promise<SubagentRunResult>;
	readonly onStarted?: (task: {
		readonly id: string;
		readonly sessionId: string;
		readonly task: string;
		readonly role?: string;
		readonly teamId?: string;
	}) => Promise<void> | void;
	readonly onFinished?: (task: {
		readonly id: string;
		readonly sessionId: string;
		readonly role?: string;
		readonly teamId?: string;
		readonly status: Exclude<SubagentTaskStatus, "running">;
		readonly result: SubagentRunResult;
	}) => Promise<void> | void;
	readonly onWarning?: (message: string) => void;
}

export class SubagentTaskManager {
	readonly #tasks = new Map<string, SubagentTask>();
	readonly #options: SubagentTaskManagerOptions;
	#disposed = false;

	constructor(options: SubagentTaskManagerOptions) {
		this.#options = options;
	}

	async start(
		task: string,
		context: ToolContext,
		options: { readonly role?: string; readonly teamId?: string } = {},
	): Promise<string> {
		if (this.#disposed) throw new Error("Subagent task manager is disposed");
		if ([...this.#tasks.values()].filter((task) => !task.settled).length >= MAX_ACTIVE_TASKS) {
			throw new Error(`Too many background subagents are running (maximum ${MAX_ACTIVE_TASKS})`);
		}
		context.signal?.throwIfAborted();
		const id = randomUUID();
		const controller = new AbortController();
		let close!: () => void;
		const record: SubagentTask = {
			id,
			sessionId: context.sessionId,
			task,
			...(options.role === undefined ? {} : { role: options.role }),
			...(options.teamId === undefined ? {} : { teamId: options.teamId }),
			controller,
			startedAt: Date.now(),
			status: "running",
			output: Buffer.alloc(MAX_LOG_BYTES),
			outputEnd: 0,
			settled: false,
			closed: new Promise<void>((resolve) => {
				close = resolve;
			}),
		};
		if (context.signal) {
			if (context.signal.aborted) controller.abort(context.signal.reason);
			else context.signal.addEventListener("abort", () => controller.abort(context.signal?.reason), { once: true });
		}
		this.#tasks.set(id, record);
		const started = Promise.resolve().then(() =>
			this.#options.onStarted?.({
				id,
				sessionId: context.sessionId,
				task,
				...(options.role === undefined ? {} : { role: options.role }),
				...(options.teamId === undefined ? {} : { teamId: options.teamId }),
			}),
		);
		void started
			.then(async () => {
				if (record.status === "running") {
					return await this.#options.run({
						id,
						sessionId: context.sessionId,
						task,
						...(options.role === undefined ? {} : { role: options.role }),
						...(options.teamId === undefined ? {} : { teamId: options.teamId }),
						signal: controller.signal,
						log: (text) => this.appendLog(context.sessionId, id, text),
					});
				}
				return undefined;
			})
			.then(async (result) => {
				const status = record.status === "stopped" ? "stopped" : result?.ok === false ? "error" : "exited";
				record.status = status;
				const finished: SubagentRunResult = result ?? {
					content: "Subagent was stopped.",
					steps: 0,
					totalTokens: 0,
					durationMs: Date.now() - record.startedAt,
					ok: false,
					paused: false,
				};
				this.appendLog(context.sessionId, id, finished.content);
				await this.#options.onFinished?.({
					id,
					sessionId: context.sessionId,
					status,
					result: finished,
					...(options.role === undefined ? {} : { role: options.role }),
					...(options.teamId === undefined ? {} : { teamId: options.teamId }),
				});
			})
			.catch(async (error: unknown) => {
				const status = record.status === "stopped" ? "stopped" : "error";
				record.status = status;
				const message = error instanceof Error ? error.message : String(error);
				this.appendLog(context.sessionId, id, `Subagent failed: ${message}`);
				const result: SubagentRunResult = {
					content: `Subagent failed: ${message}`,
					isError: true,
					steps: 0,
					totalTokens: 0,
					durationMs: Date.now() - record.startedAt,
					ok: false,
					paused: false,
				};
				await this.#options.onFinished?.({
					id,
					sessionId: context.sessionId,
					status,
					result,
					...(options.role === undefined ? {} : { role: options.role }),
					...(options.teamId === undefined ? {} : { teamId: options.teamId }),
				});
			})
			.catch((error: unknown) => {
				this.#options.onWarning?.(`Background subagent notification failed: ${String(error)}`);
			})
			.finally(() => {
				record.settled = true;
				this.#prune(context.sessionId);
				close();
			});
		try {
			await started;
		} catch (error) {
			controller.abort();
			await record.closed;
			this.#tasks.delete(id);
			throw error;
		}
		return id;
	}

	appendLog(sessionId: string, id: string, text: string): void {
		const task = this.#require(sessionId, id);
		if (!text) return;
		const chunk = Buffer.from(`${text}\n`, "utf8");
		task.outputEnd += chunk.length;
		const tail = chunk.subarray(-MAX_LOG_BYTES);
		const index = (task.outputEnd - tail.length) % MAX_LOG_BYTES;
		const written = tail.copy(task.output, index);
		if (written < tail.length) tail.copy(task.output, 0, written);
	}

	list(sessionId: string): readonly { id: string; status: SubagentTaskStatus; role?: string; teamId?: string }[] {
		return [...this.#tasks.values()]
			.filter((task) => task.sessionId === sessionId)
			.map((task) => ({
				id: task.id,
				status: task.status,
				...(task.role === undefined ? {} : { role: task.role }),
				...(task.teamId === undefined ? {} : { teamId: task.teamId }),
			}));
	}

	logs(sessionId: string, id: string, offset: number): { text: string; nextOffset: number; truncated: boolean } {
		const task = this.#require(sessionId, id);
		const end = task.outputEnd;
		const start = Math.min(end, Math.max(offset, end - MAX_LOG_BYTES));
		const index = start % MAX_LOG_BYTES;
		const length = end - start;
		const bytes =
			index + length <= MAX_LOG_BYTES
				? task.output.subarray(index, index + length)
				: Buffer.concat([task.output.subarray(index), task.output.subarray(0, index + length - MAX_LOG_BYTES)]);
		const boundary = utf8BoundaryStart(bytes, 0);
		return { text: bytes.toString("utf8", boundary), nextOffset: end, truncated: start + boundary > offset };
	}

	async stop(sessionId: string, id: string): Promise<void> {
		const task = this.#require(sessionId, id);
		if (task.status === "running") {
			task.status = "stopped";
			task.controller.abort("user");
		}
		await task.closed;
	}

	hasRunning(sessionId: string): boolean {
		return [...this.#tasks.values()].some((task) => task.sessionId === sessionId && !task.settled);
	}

	forgetSession(sessionId: string): void {
		for (const task of this.#tasks.values()) {
			if (task.sessionId === sessionId && task.settled) this.#tasks.delete(task.id);
		}
	}

	async dispose(): Promise<void> {
		if (this.#disposed) return;
		this.#disposed = true;
		for (const task of this.#tasks.values()) {
			if (task.status === "running") {
				task.status = "stopped";
				task.controller.abort("session");
			}
		}
		await Promise.all([...this.#tasks.values()].map((task) => task.closed));
		this.#tasks.clear();
	}

	#prune(sessionId: string): void {
		const settled = [...this.#tasks.values()].filter((task) => task.sessionId === sessionId && task.settled);
		for (const task of settled.slice(0, Math.max(0, settled.length - MAX_RETAINED_TASKS))) {
			this.#tasks.delete(task.id);
		}
	}

	#require(sessionId: string, id: string): SubagentTask {
		const task = this.#tasks.get(id);
		if (!task || task.sessionId !== sessionId) throw new Error(`Unknown background subagent: ${id}`);
		return task;
	}
}

export function createSubagentTaskTools(options: { readonly manager: SubagentTaskManager }): readonly ToolDefinition[] {
	const { manager } = options;
	return [
		{
			name: "subagent_start",
			description:
				"Start a self-contained subagent in the background and return its task ID immediately. Use subagent_list, subagent_logs, and subagent_stop to manage it.",
			schema: START_SCHEMA,
			resource: "read",
			execute: async (args, context) => {
				const { task, role } = START_SCHEMA.parse(args);
				const id = await manager.start(task, context, role === undefined ? {} : { role });
				return { content: `Background subagent ${id} started.` };
			},
		},
		{
			name: "subagent_list",
			description: "List background subagents belonging to this session.",
			schema: z.object({}),
			resource: "read",
			execute: async (_args, context) => ({
				content:
					manager
						.list(context.sessionId)
						.map((task) => `${task.id} ${task.status}${task.role ? ` ${task.role}` : ""}`)
						.join("\n") || "No background subagents.",
			}),
		},
		{
			name: "subagent_logs",
			description: "Read buffered progress and output from a background subagent.",
			schema: LOGS_SCHEMA,
			resource: "read",
			execute: async (args, context) => {
				const { taskId, offset } = LOGS_SCHEMA.parse(args);
				const result = manager.logs(context.sessionId, taskId, offset);
				return {
					content: `nextOffset=${result.nextOffset}${result.truncated ? " output-truncated" : ""}\n${result.text}`,
				};
			},
		},
		{
			name: "subagent_stop",
			description: "Stop a running background subagent by ID.",
			schema: TASK_ID_SCHEMA,
			resource: "read",
			execute: async (args, context) => {
				const { taskId } = TASK_ID_SCHEMA.parse(args);
				await manager.stop(context.sessionId, taskId);
				return { content: `Background subagent ${taskId} stopped.` };
			},
		},
	];
}
