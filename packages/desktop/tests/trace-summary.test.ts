import { describe, expect, it } from "vitest";

import type { TraceStep } from "../src/shared/contract.ts";
import { summarizeTraceStep } from "../src/utils/trace-summary.ts";

function step(patch: Partial<TraceStep>): TraceStep {
	return {
		id: "s-1",
		kind: "system",
		title: "Step",
		status: "ok",
		...patch,
	};
}

describe("轨迹步骤人话摘要", () => {
	it("工具步骤用动词加关键参数，不再显示裸工具名", () => {
		const summary = summarizeTraceStep(
			step({
				kind: "tool",
				title: "read",
				tool: "read",
				args: '{\n  "path": "src/index.ts"\n}',
				argsObject: { path: "src/index.ts" },
			}),
		);
		expect(summary).toContain("读取");
		expect(summary).toContain("src/index.ts");
		expect(summary).not.toBe("read");
	});

	it("失败的工具步骤带上失败标记", () => {
		const summary = summarizeTraceStep(
			step({ kind: "tool", title: "bash", tool: "bash", status: "error", argsObject: { command: "pnpm test" } }),
		);
		expect(summary).toContain("运行命令");
		expect(summary).toContain("pnpm test");
		expect(summary).toContain("失败");
	});

	it("没有原始入参时退回格式化 args 字符串", () => {
		const summary = summarizeTraceStep(step({ kind: "tool", title: "grep", tool: "grep", args: "NAVIGATION" }));
		expect(summary).toContain("搜索内容");
		expect(summary).toContain("NAVIGATION");
	});

	it("未知工具保留原名，不丢信息", () => {
		const summary = summarizeTraceStep(step({ kind: "tool", title: "mcp_custom", tool: "mcp_custom" }));
		expect(summary).toContain("mcp_custom");
	});

	it("非工具步骤保留各自标题", () => {
		expect(summarizeTraceStep(step({ kind: "llm", title: "Model mock" }))).toBe("Model mock");
		expect(summarizeTraceStep(step({ kind: "error", title: "Error · llm" }))).toBe("Error · llm");
	});
});
