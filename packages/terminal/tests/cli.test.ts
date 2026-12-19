import { describe, expect, it, vi } from "vitest";

import { Core, type Session } from "@moros/core";

import { parseCliArguments } from "../src/cli/arguments.ts";
import { runCli } from "../src/cli/index.ts";

function createFakeCore() {
	const session = {
		meta: { id: "session-1", projectRoot: process.cwd() },
	} as unknown as Session;
	const runSession = vi.fn(async () => ({
		messages: [{ role: "assistant", content: "最终答复" }],
		turns: 1,
		paused: false,
	}));
	const core = {
		createSession: vi.fn(async () => session),
		openSession: vi.fn(async () => session),
		latestSessionId: vi.fn(async () => "session-1"),
		acquireSessionLease: vi.fn(async () => undefined),
		releaseSessionLease: vi.fn(async () => undefined),
		setSessionApproval: vi.fn(),
		subscribeEvents: vi.fn(() => () => undefined),
		runHooks: vi.fn(async () => ({ decisions: [], additionalContext: "", denied: false })),
		runSession,
		dispose: vi.fn(async () => undefined),
	} as unknown as Core;
	return { core, session, runSession };
}

describe("CLI 参数", () => {
	it("支持 exec/-p、输出格式和运行参数", () => {
		expect(parseCliArguments(["-p", "hello"])).toMatchObject({ command: "exec", prompt: "hello", format: "text" });
		expect(parseCliArguments(["exec", "hello", "world", "--format", "json"])).toMatchObject({
			command: "exec",
			prompt: "hello world",
			format: "json",
		});
		expect(parseCliArguments(["-p", "--approval", "yolo", "hi"])).toMatchObject({
			command: "exec",
			prompt: "hi",
			approval: "yolo",
		});
		expect(() => parseCliArguments(["-p", "hi", "--sandbox", "off"])).toThrow("Unknown option");
		expect(() => parseCliArguments(["-p", "hi", "--format", "yaml"])).toThrow("Invalid format");
		expect(() => parseCliArguments(["--format", "json", "--session", "s1"])).toThrow("only be used with exec");
	});
});

describe("CLI exec", () => {
	it("stdout 只写最终答复，stderr 写进度，并触发生命周期 hooks", async () => {
		const { core, runSession } = createFakeCore();
		const stdout: string[] = [];
		const stderr: string[] = [];
		const code = await runCli(["-p", "hello", "--format", "json"], {
			core,
			stdout: (text) => stdout.push(text),
			stderr: (text) => stderr.push(text),
		});
		expect(code).toBe(0);
		expect(runSession).toHaveBeenCalledWith(
			expect.anything(),
			"hello",
			expect.objectContaining({ onWarning: expect.any(Function) }),
		);
		expect(stdout).toHaveLength(1);
		expect(JSON.parse(stdout[0]!)).toMatchObject({ sessionId: "session-1", text: "最终答复", turns: 1 });
		expect(stderr).toEqual([]);
		const hooks = (core as unknown as { runHooks: ReturnType<typeof vi.fn> }).runHooks;
		expect(hooks.mock.calls.map(([event]) => event)).toEqual(["SessionStart", "SessionEnd"]);
	});

	it("没有提示词参数时从 stdin 读取", async () => {
		const { core, runSession } = createFakeCore();
		const stdout: string[] = [];
		const code = await runCli(["-p"], {
			core,
			stdout: (text) => stdout.push(text),
			stderr: () => undefined,
			readStdin: async () => "来自 stdin",
		});
		expect(code).toBe(0);
		expect(runSession).toHaveBeenCalledWith(expect.anything(), "来自 stdin", expect.anything());
		expect(stdout.join("")).toContain("最终答复");
	});

	it("中止返回 130", async () => {
		const { core } = createFakeCore();
		const controller = new AbortController();
		controller.abort("user");
		const code = await runCli(["-p", "hello"], {
			core,
			stdout: () => undefined,
			stderr: () => undefined,
			signal: controller.signal,
		});
		expect(code).toBe(130);
	});
});
