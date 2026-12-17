import { type ChildProcess, type spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";

import { afterEach, describe, expect, it, vi } from "vitest";
import { z } from "zod";

import { HookManager, type HookManagerOptions } from "../src/harness/hooks.ts";
import { ToolPipeline } from "../src/harness/pipeline.ts";
import { EventStore } from "../src/session/event-store.ts";
import { SnapshotStore } from "../src/session/snapshot-store.ts";

const roots: string[] = [];

afterEach(async () => {
	vi.useRealTimers();
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

interface HookOutput {
	readonly code?: number;
	readonly stdout?: string;
	readonly stderr?: string;
}

async function fixture(
	outputs: Readonly<Record<string, HookOutput>>,
	userHooks: unknown,
	projectHooks: unknown,
	options: Partial<HookManagerOptions> = {},
) {
	const root = await mkdtemp(join(tmpdir(), "moros-hooks-"));
	roots.push(root);
	const homeDir = join(root, "home");
	const projectRoot = join(root, "project");
	await mkdir(join(homeDir, ".moros"), { recursive: true });
	await mkdir(join(projectRoot, ".moros"), { recursive: true });
	await writeFile(join(homeDir, ".moros", "hooks.json"), JSON.stringify(userHooks));
	await writeFile(join(projectRoot, ".moros", "hooks.json"), JSON.stringify(projectHooks));
	const warnings: string[] = [];
	const commands: string[] = [];
	const spawnProcess = vi.fn((command: string) => {
		commands.push(command);
		const child = Object.assign(new EventEmitter(), {
			stdin: new PassThrough(),
			stdout: new PassThrough(),
			stderr: new PassThrough(),
		}) as unknown as ChildProcess;
		const output = outputs[command] ?? {};
		setImmediate(() => {
			if (output.stdout) child.stdout!.emit("data", Buffer.from(output.stdout));
			if (output.stderr) child.stderr!.emit("data", Buffer.from(output.stderr));
			child.emit("close", output.code ?? 0);
		});
		return child;
	}) as unknown as typeof spawn;
	const manager = new HookManager({
		homeDir,
		onWarning: (message) => warnings.push(message),
		spawnProcess,
		...options,
	});
	return { manager, projectRoot, warnings, commands };
}

describe("Hooks", () => {
	it("按用户级与项目级合并并按 matcher 执行，退出码 2 阻断工具", async () => {
		const { manager, projectRoot, commands } = await fixture(
			{
				"user-deny": {
					code: 2,
					stderr: "blocked by policy",
				},
				"project-allow": {
					stdout: JSON.stringify({ additionalContext: "run lint after edit" }),
				},
			},
			{ hooks: { PreToolUse: [{ command: "user-deny", matcher: "bash" }] } },
			{ hooks: { PreToolUse: [{ command: "project-allow", matcher: "edit" }] } },
		);
		const base = {
			sessionId: "session-1",
			projectRoot,
			cwd: projectRoot,
			timestamp: "2026-01-01T00:00:00.000Z",
		} as const;
		const denied = await manager.run("PreToolUse", { ...base, event: "PreToolUse", tool: "bash", toolInput: {} });
		expect(denied.denied).toBe(true);
		expect(denied.reason).toBe("blocked by policy");
		expect(commands).toEqual(["user-deny"]);

		const allowed = await manager.run("PreToolUse", { ...base, event: "PreToolUse", tool: "edit", toolInput: {} });
		expect(allowed.denied).toBe(false);
		expect(allowed.additionalContext).toBe("run lint after edit");
		expect(commands).toEqual(["user-deny", "project-allow"]);
	});

	it("提示词钩子可提供附加上下文，无效配置只告警不中断", async () => {
		const { manager, projectRoot, warnings } = await fixture(
			{
				"prompt-context": { stdout: "Always answer in Chinese" },
			},
			{ hooks: { UserPromptSubmit: [{ command: "prompt-context" }] } },
			{ hooks: { PreToolUse: "invalid" } },
		);
		const outcome = await manager.run("UserPromptSubmit", {
			event: "UserPromptSubmit",
			sessionId: "session-1",
			projectRoot,
			cwd: projectRoot,
			timestamp: "2026-01-01T00:00:00.000Z",
			prompt: "hello",
		});
		expect(outcome.additionalContext).toBe("Always answer in Chinese");
		expect(warnings.some((message) => message.includes("Invalid hooks config"))).toBe(true);
	});

	it("未信任工作区不加载项目级 hooks", async () => {
		const { manager, projectRoot, commands } = await fixture(
			{ "user-hook": {}, "project-hook": {} },
			{ hooks: { SessionStart: [{ command: "user-hook" }] } },
			{ hooks: { SessionStart: [{ command: "project-hook" }] } },
			{ isTrusted: async () => false },
		);
		const outcome = await manager.run("SessionStart", {
			event: "SessionStart",
			sessionId: "session-1",
			projectRoot,
			cwd: projectRoot,
			timestamp: "2026-01-01T00:00:00.000Z",
		});
		expect(outcome.denied).toBe(false);
		expect(commands).toEqual(["user-hook"]);
	});

	it("PreToolUse hook 阻断时管线不执行工具", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-hook-pipeline-"));
		roots.push(root);
		const events = new EventStore(join(root, "events.jsonl"));
		const snapshots = new SnapshotStore(root);
		const execute = vi.fn(async () => ({ content: "tool ran" }));
		const pipeline = new ToolPipeline({
			sessionId: "session-1",
			projectRoot: root,
			mode: "creator",
			approval: "yolo",
			events,
			snapshots,
			tools: [
				{
					name: "probe",
					description: "probe",
					schema: z.object({}),
					resource: "read",
					execute,
				},
			],
			hooks: {
				run: async (event) =>
					event === "PreToolUse"
						? {
								decisions: [{ decision: "deny", reason: "no probes" }],
								additionalContext: "",
								denied: true,
								reason: "no probes",
							}
						: { decisions: [], additionalContext: "", denied: false },
			},
		});
		try {
			const result = await pipeline.run("probe", {}, "corr-1");
			expect(result.isError).toBe(true);
			expect(result.content).toContain("no probes");
			expect(execute).not.toHaveBeenCalled();
		} finally {
			await events.close();
		}
	});
});
