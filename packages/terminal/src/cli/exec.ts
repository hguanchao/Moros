import { resolve } from "node:path";

import { Core, type EventRecord, type Session } from "@moros/core";

import type { ExecArguments } from "./arguments.ts";

export interface ExecDependencies {
	readonly core: Core;
	readonly output: (text: string) => void;
	readonly warnOutput: (text: string) => void;
	readonly readStdin?: () => Promise<string>;
	readonly signal?: AbortSignal;
}

/** 非交互执行：进度写 stderr，最终答复写 stdout，退出码区分中止与运行错误。 */
export async function runExec(args: ExecArguments, deps: ExecDependencies): Promise<number> {
	const { core, output, warnOutput, signal } = deps;
	const prompt = await resolvePrompt(args.prompt, deps.readStdin);
	const projectRoot = resolve(process.cwd());
	let session: Session;
	if (args.sessionId !== undefined) {
		session = await core.openSession(args.sessionId);
	} else if (args.lastSession === true) {
		const latest = await core.latestSessionId(projectRoot);
		if (latest === undefined) throw new Error("No session to resume in this project");
		session = await core.openSession(latest);
	} else {
		session = await core.createSession(projectRoot, { mode: "creator" });
	}
	const sessionId = session.meta.id;
	await core.acquireSessionLease(session);
	if (args.approval !== undefined) core.setSessionApproval(session, args.approval);
	if (args.sandbox !== undefined) {
		core.setSessionSandbox(session, {
			enabled: args.sandbox !== "off",
			mode: args.sandbox === "off" ? "full-access" : args.sandbox,
		});
	}
	const unsubscribe = core.subscribeEvents(session, (event) => {
		const progress = formatProgress(event);
		if (progress.length > 0) warnOutput(`${progress}\n`);
	});
	let startDenied = false;
	try {
		const startHook = await core.runHooks("SessionStart", {
			sessionId,
			projectRoot: session.meta.projectRoot,
			prompt,
		});
		if (startHook.denied) {
			startDenied = true;
			warnOutput(`SessionStart hook blocked the run: ${startHook.reason ?? "blocked"}\n`);
			return 1;
		}
		const result = await core.runSession(session, prompt, {
			...(signal ? { signal } : {}),
			onWarning: (message) => warnOutput(`Warning: ${message}\n`),
		});
		const text = lastAssistantText(result.messages);
		if (text.length > 0 || args.format === "json") output(formatOutput(args.format, sessionId, text, result));
		if (signal?.aborted) return 130;
		return result.error === undefined ? 0 : 1;
	} finally {
		await core
			.runHooks("SessionEnd", {
				sessionId,
				projectRoot: session.meta.projectRoot,
				...(startDenied ? { reason: "hook-blocked" } : {}),
			})
			.catch(() => undefined);
		unsubscribe();
		await core.releaseSessionLease(sessionId).catch((error: unknown) => {
			warnOutput(`Warning: could not release session lease: ${errorText(error)}\n`);
		});
	}
}

async function resolvePrompt(prompt: string | undefined, readStdin?: () => Promise<string>): Promise<string> {
	if (prompt !== undefined && prompt.trim().length > 0) return prompt;
	if (process.stdin.isTTY) throw new Error("No prompt provided; pass a prompt or pipe it to stdin");
	const input = readStdin ? await readStdin() : await readAllStdin();
	const text = input.trim();
	if (text.length === 0) throw new Error("No prompt provided; pass a prompt or pipe it to stdin");
	return text;
}

async function readAllStdin(): Promise<string> {
	let text = "";
	for await (const chunk of process.stdin) text += chunk.toString();
	return text;
}

function formatProgress(event: EventRecord): string {
	switch (event.type) {
		case "tool.call":
			return `tool: ${recordString(event.payload, "tool") ?? "unknown"}`;
		case "tool.result":
			return `tool done: ${recordString(event.payload, "tool") ?? "unknown"} (${event.payload.isError ? "error" : "ok"})`;
		case "approval.denied":
			return `approval denied: ${recordString(event.payload, "tool") ?? "tool"}`;
		case "limit.blocked":
			return `blocked: ${recordString(event.payload, "message") ?? recordString(event.payload, "kind") ?? "policy"}`;
		case "error":
			return `error: ${recordString(event.payload, "message") ?? "unknown"}`;
		case "background-task.finished":
			return `background task ${recordString(event.payload, "taskId") ?? ""}: ${recordString(event.payload, "status") ?? "finished"}`;
		case "subagent.finished":
			return `subagent finished: ${recordString(event.payload, "taskId") ?? "unknown"}`;
		default:
			return "";
	}
}

function errorText(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

function record(value: unknown): value is Record<string, unknown> {
	return typeof value === "object" && value !== null && !Array.isArray(value);
}

function recordValue(value: unknown, key: string): unknown {
	if (!record(value)) return undefined;
	return value[key];
}

function recordString(value: unknown, key: string): string | undefined {
	const entry = recordValue(value, key);
	return typeof entry === "string" ? entry : undefined;
}

function lastAssistantText(messages: readonly { readonly role: string; readonly content: unknown }[]): string {
	for (let index = messages.length - 1; index >= 0; index -= 1) {
		const message = messages[index];
		if (message?.role === "assistant") return typeof message.content === "string" ? message.content : "";
	}
	return "";
}

function formatOutput(
	format: ExecArguments["format"],
	sessionId: string,
	text: string,
	result: Awaited<ReturnType<Core["runSession"]>>,
): string {
	if (format === "text") return `${text}\n`;
	return `${JSON.stringify({
		sessionId,
		text,
		turns: result.turns,
		paused: result.paused,
		...(result.error ? { error: result.error } : {}),
	})}\n`;
}
