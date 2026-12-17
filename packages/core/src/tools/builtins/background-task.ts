import { randomUUID } from "node:crypto";
import { spawn, type ChildProcess } from "node:child_process";
import { StringDecoder } from "node:string_decoder";

import { z } from "zod";

import {
	createSandboxProvider,
	isSandboxDenied,
	sandboxEnvironment,
	terminateProcessTree,
	type SandboxMode,
	type SandboxProvider,
} from "../../harness/system-sandbox.ts";
import type { ToolContext, ToolDefinition } from "../../harness/types.ts";
import { createShellArguments } from "./bash.ts";
import { asToolArguments, utf8BoundaryStart } from "../tool-utils.ts";

const START_SCHEMA = z.object({
	command: z.string().min(1).describe("Command to run in the background from the workspace root."),
	timeout: z.number().positive().max(86_400).optional().describe("Optional timeout in seconds."),
});
const TASK_ID_SCHEMA = z.object({ taskId: z.string().uuid() });
const LOGS_SCHEMA = TASK_ID_SCHEMA.extend({ offset: z.number().int().nonnegative().default(0) });
const INPUT_SCHEMA = TASK_ID_SCHEMA.extend({ input: z.string().max(64 * 1024) });
const MAX_LOG_BYTES = 16 * 1024;
const MAX_ACTIVE_TASKS = 16;
const MAX_RETAINED_TASKS = 100;

export type BackgroundTaskStatus = "running" | "exited" | "stopped" | "timeout";

interface BackgroundTask {
	readonly id: string;
	readonly sessionId: string;
	readonly child: ChildProcess;
	readonly platform: NodeJS.Platform;
	readonly startedAt: number;
	output: Buffer;
	outputEnd: number;
	status: BackgroundTaskStatus;
	exitCode?: number;
	timer?: NodeJS.Timeout;
	settled: boolean;
	closed: Promise<void>;
}

export interface BackgroundTaskManagerOptions {
	readonly now?: () => number;
	readonly spawnProcess?: typeof spawn;
	readonly terminateProcess?: (child: ChildProcess, platform: NodeJS.Platform) => void;
	readonly onStarted?: (task: { readonly id: string; readonly sessionId: string }) => Promise<void> | void;
	readonly onFinished?: (task: {
		readonly id: string;
		readonly sessionId: string;
		readonly status: Exclude<BackgroundTaskStatus, "running">;
		readonly exitCode: number;
	}) => Promise<void> | void;
	readonly onWarning?: (message: string) => void;
}

export interface BackgroundTaskOptions {
	readonly manager: BackgroundTaskManager;
	readonly shellPath?: string;
	readonly platform?: NodeJS.Platform;
	readonly env?: NodeJS.ProcessEnv;
	readonly sandboxProvider?: SandboxProvider;
	readonly sandboxMode?: SandboxMode;
	readonly additionalWritableRoots?: readonly string[];
}

export class BackgroundTaskManager {
	readonly #tasks = new Map<string, BackgroundTask>();
	readonly #now: () => number;
	readonly #spawnProcess: typeof spawn;
	readonly #terminateProcess: (child: ChildProcess, platform: NodeJS.Platform) => void;
	readonly #options: BackgroundTaskManagerOptions;
	#disposed = false;

	constructor(options: BackgroundTaskManagerOptions = {}) {
		this.#options = options;
		this.#now = options.now ?? Date.now;
		this.#spawnProcess = options.spawnProcess ?? spawn;
		this.#terminateProcess = options.terminateProcess ?? terminateProcessTree;
	}

	async start(
		command: string,
		context: ToolContext,
		options: Omit<BackgroundTaskOptions, "manager">,
		timeoutSec?: number,
	): Promise<string> {
		if (this.#disposed) throw new Error("Background task manager is disposed");
		if ([...this.#tasks.values()].filter((task) => !task.settled).length >= MAX_ACTIVE_TASKS) {
			throw new Error(`Too many background tasks are running (maximum ${MAX_ACTIVE_TASKS})`);
		}
		context.signal?.throwIfAborted();
		const platform = options.platform ?? process.platform;
		const roots = context.roots ?? [context.projectRoot];
		const env = sandboxEnvironment(options.env, { roots, cwd: context.projectRoot });
		const shellPath =
			options.shellPath ?? env.MOROS_SHELL ?? (platform === "win32" ? "powershell.exe" : (env.SHELL ?? "/bin/sh"));
		const provider = options.sandboxProvider ?? createSandboxProvider("process");
		const confined = await provider.confine(
			[shellPath, ...createShellArguments(shellPath, command, platform)],
			{
				mode: options.sandboxMode ?? "workspace-write",
				workspaceRoot: context.projectRoot,
				...(options.additionalWritableRoots?.length
					? { additionalWritableRoots: options.additionalWritableRoots }
					: {}),
				sessionId: context.sessionId,
			},
			context.signal,
		);
		const [program, ...programArgs] = confined.argv;
		if (program === undefined) throw new Error("Sandbox returned an empty argv");
		const child = this.#spawnProcess(program, programArgs, {
			cwd: context.projectRoot,
			env,
			stdio: ["pipe", "pipe", "pipe"],
			windowsHide: true,
			detached: platform !== "win32",
		});
		const id = randomUUID();
		const stdoutDecoder = new StringDecoder("utf8");
		const stderrDecoder = new StringDecoder("utf8");
		let closeTask!: () => void;
		const task: BackgroundTask = {
			id,
			sessionId: context.sessionId,
			child,
			platform,
			startedAt: this.#now(),
			output: Buffer.alloc(MAX_LOG_BYTES),
			outputEnd: 0,
			status: "running",
			settled: false,
			closed: new Promise<void>((resolve) => {
				closeTask = resolve;
			}),
		};
		this.#tasks.set(id, task);
		child.stdout?.on("data", (chunk: Buffer) => this.#append(task, stdoutDecoder.write(chunk)));
		child.stderr?.on("data", (chunk: Buffer) => this.#append(task, stderrDecoder.write(chunk)));
		child.stdin?.on("error", () => undefined);
		child.once("error", (error) => this.#append(task, `${error.message}\n`));
		// A fast child may close while the started event is still being persisted.
		const started = Promise.resolve().then(() => this.#options.onStarted?.({ id, sessionId: context.sessionId }));
		child.once("close", (code) => {
			this.#append(task, stdoutDecoder.end());
			this.#append(task, stderrDecoder.end());
			const status = task.status === "running" ? "exited" : task.status;
			const exitCode = code ?? 1;
			if (
				status === "exited" &&
				exitCode !== 0 &&
				isSandboxDenied(this.logs(context.sessionId, id, 0).text, confined)
			) {
				this.#append(task, "\nsandbox-denied");
			}
			task.status = status;
			task.exitCode = exitCode;
			if (task.timer) clearTimeout(task.timer);
			void started
				.then(() =>
					this.#options.onFinished?.({
						id,
						sessionId: task.sessionId,
						status,
						exitCode,
					}),
				)
				.catch((error: unknown) => {
					this.#options.onWarning?.(`Background task notification failed: ${String(error)}`);
				})
				.finally(() => {
					task.settled = true;
					this.#prune(task.sessionId);
					closeTask();
				});
		});
		if (timeoutSec !== undefined) {
			task.timer = setTimeout(() => {
				if (task.status !== "running") return;
				task.status = "timeout";
				this.#terminateProcess(child, platform);
			}, timeoutSec * 1000);
		}
		try {
			await started;
		} catch (error) {
			if (task.status === "running") {
				task.status = "stopped";
				this.#terminateProcess(child, platform);
			}
			await task.closed;
			this.#tasks.delete(id);
			throw error;
		}
		return id;
	}

	list(sessionId: string): readonly Pick<BackgroundTask, "id" | "status" | "exitCode" | "startedAt">[] {
		return [...this.#tasks.values()]
			.filter((task) => task.sessionId === sessionId)
			.map(({ id, status, exitCode, startedAt }) => ({
				id,
				status,
				startedAt,
				...(exitCode === undefined ? {} : { exitCode }),
			}));
	}

	forgetSession(sessionId: string): void {
		for (const task of this.#tasks.values()) {
			if (task.sessionId === sessionId && task.settled) this.#tasks.delete(task.id);
		}
	}

	hasRunning(sessionId: string): boolean {
		return [...this.#tasks.values()].some((task) => task.sessionId === sessionId && !task.settled);
	}

	logs(sessionId: string, taskId: string, offset: number): { text: string; nextOffset: number; truncated: boolean } {
		const task = this.#require(sessionId, taskId);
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

	async write(sessionId: string, taskId: string, input: string): Promise<void> {
		const task = this.#require(sessionId, taskId);
		if (task.status !== "running") throw new Error(`Background task ${taskId} is not running`);
		if (!task.child.stdin?.writable) throw new Error(`Background task ${taskId} does not accept input`);
		await new Promise<void>((resolve, reject) => {
			task.child.stdin!.write(input, (error) => (error ? reject(error) : resolve()));
		});
	}

	async stop(sessionId: string, taskId: string): Promise<void> {
		const task = this.#require(sessionId, taskId);
		if (task.status === "running") {
			task.status = "stopped";
			if (task.timer) clearTimeout(task.timer);
			this.#terminateProcess(task.child, task.platform);
		}
		await task.closed;
	}

	async dispose(): Promise<void> {
		if (this.#disposed) return;
		this.#disposed = true;
		for (const task of this.#tasks.values()) {
			if (task.status !== "running") continue;
			task.status = "stopped";
			if (task.timer) clearTimeout(task.timer);
			this.#terminateProcess(task.child, task.platform);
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

	#append(task: BackgroundTask, text: string): void {
		if (!text) return;
		const chunk = Buffer.from(text, "utf8");
		task.outputEnd += chunk.length;
		// 只暴露最后一页，按绝对字节偏移环写，避免高频小块输出反复复制历史。
		const tail = chunk.subarray(-MAX_LOG_BYTES);
		const index = (task.outputEnd - tail.length) % MAX_LOG_BYTES;
		const written = tail.copy(task.output, index);
		if (written < tail.length) tail.copy(task.output, 0, written);
	}

	#require(sessionId: string, taskId: string): BackgroundTask {
		const task = this.#tasks.get(taskId);
		if (!task || task.sessionId !== sessionId) throw new Error(`Unknown background task: ${taskId}`);
		return task;
	}
}

export function createBackgroundTaskTools(options: BackgroundTaskOptions): readonly ToolDefinition[] {
	const { manager, ...shellOptions } = options;
	return [
		{
			name: "background_start",
			description:
				"Start a long-running shell command in the background and return its task ID immediately. Use the same shell syntax as the shell tool. Completion is reported automatically, including on the next turn if this turn ends first. Use background_logs for output and background_stop to terminate it.",
			schema: START_SCHEMA,
			resource: "shell",
			command: (args) => asToolArguments(args).command as string,
			execute: async (args, context) => {
				const { command, timeout } = START_SCHEMA.parse(args);
				const taskId = await manager.start(command, context, shellOptions, timeout);
				return { content: `Background task ${taskId} started.` };
			},
		},
		{
			name: "background_list",
			description: "List background shell tasks belonging to this session, including their running or exit status.",
			schema: z.object({}),
			resource: "read",
			execute: async (_args, context) => ({
				content:
					manager
						.list(context.sessionId)
						.map((task) => `${task.id} ${task.status}${task.exitCode === undefined ? "" : ` exit=${task.exitCode}`}`)
						.join("\n") || "No background tasks.",
			}),
		},
		{
			name: "background_logs",
			description:
				"Read buffered output from a background task. Pass nextOffset from the previous result to read only new output.",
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
			name: "background_send",
			description:
				"Send text to a running background task's standard input. Input can execute commands or confirm destructive actions and requires high-risk approval.",
			schema: INPUT_SCHEMA,
			resource: "shell",
			risk: { level: "high", rule: "background-stdin" },
			command: (args) => asToolArguments(args).input as string,
			execute: async (args, context) => {
				const { taskId, input } = INPUT_SCHEMA.parse(args);
				await manager.write(context.sessionId, taskId, input);
				return { content: `Input sent to background task ${taskId}.` };
			},
		},
		{
			name: "background_stop",
			description: "Stop a running background task by ID and terminate its process tree.",
			schema: TASK_ID_SCHEMA,
			resource: "shell",
			risk: { level: "high", rule: "background-stop" },
			execute: async (args, context) => {
				const { taskId } = TASK_ID_SCHEMA.parse(args);
				await manager.stop(context.sessionId, taskId);
				return { content: `Background task ${taskId} stopped.` };
			},
		},
	];
}
