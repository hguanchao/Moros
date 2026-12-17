import { describe, expect, it, vi } from "vitest";

import { createPolicy } from "../src/harness/policy.ts";
import type { ToolContext } from "../src/harness/types.ts";
import {
	createSubagentTaskTools,
	SubagentTaskManager,
	type SubagentRunResult,
} from "../src/tools/builtins/subagent-task.ts";

const context: ToolContext = {
	sessionId: "session-1",
	projectRoot: process.cwd(),
	policy: createPolicy("creator"),
};

function result(content: string, ok = true): SubagentRunResult {
	return { content, ok, isError: !ok, steps: 1, totalTokens: 10, durationMs: 5, paused: false };
}

describe("异步子代理", () => {
	it("启动立即返回 ID，完成事件只触发一次，日志可按偏移续读", async () => {
		let release!: (result: SubagentRunResult) => void;
		const run = vi.fn(
			() =>
				new Promise<SubagentRunResult>((resolve) => {
					release = resolve;
				}),
		);
		const onStarted = vi.fn();
		const onFinished = vi.fn();
		const manager = new SubagentTaskManager({ run, onStarted, onFinished });
		const id = await manager.start("brief", context, { role: "researcher", teamId: "team-1" });
		expect(onStarted).toHaveBeenCalledWith(expect.objectContaining({ id, role: "researcher", teamId: "team-1" }));
		expect(onFinished).not.toHaveBeenCalled();
		manager.appendLog("session-1", id, "hello");
		expect(manager.logs("session-1", id, 0)).toEqual({ text: "hello\n", nextOffset: 6, truncated: false });
		release(result("done"));
		await vi.waitFor(() => expect(onFinished).toHaveBeenCalledTimes(1));
		expect(onFinished).toHaveBeenCalledWith(expect.objectContaining({ id, status: "exited" }));
		expect(manager.list("session-1")).toEqual([{ id, status: "exited", role: "researcher", teamId: "team-1" }]);
		await manager.dispose();
	});

	it("停止会中止运行并保留 stopped 状态；工具面可查询", async () => {
		let signal: AbortSignal | undefined;
		const run = vi.fn(async ({ signal: active }: { signal: AbortSignal }) => {
			signal = active;
			return await new Promise<SubagentRunResult>((resolve) => {
				active.addEventListener("abort", () => resolve(result("cancelled", false)));
			});
		});
		const onFinished = vi.fn();
		const manager = new SubagentTaskManager({ run, onFinished });
		const tools = createSubagentTaskTools({ manager });
		const id = await manager.start("brief", context);
		expect(tools.map((tool) => tool.name)).toEqual([
			"subagent_start",
			"subagent_list",
			"subagent_logs",
			"subagent_stop",
		]);
		await manager.stop("session-1", id);
		expect(signal?.aborted).toBe(true);
		expect(onFinished).toHaveBeenCalledWith(expect.objectContaining({ status: "stopped" }));
		expect(manager.list("session-1")[0]?.status).toBe("stopped");
		await manager.dispose();
	});
});
