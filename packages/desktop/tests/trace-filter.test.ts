import { describe, expect, it } from "vitest";

import type { TraceStep } from "../src/shared/contract.ts";
import { matchesFilter, matchesQuery } from "../src/views/TracePage.tsx";

type StepPatch = Partial<Omit<TraceStep, "tool">> & { tool?: string | undefined };

function step(patch: StepPatch): TraceStep {
	const { tool, ...rest } = patch;
	return {
		id: "s-1",
		kind: "tool",
		title: "bash",
		tool: "bash",
		status: "ok",
		argsObject: { command: "pnpm test" },
		...rest,
		...(tool === undefined ? {} : { tool }),
	};
}

describe("轨迹类型过滤", () => {
	it("命令 / 文件 / 搜索按工具名归类", () => {
		expect(matchesFilter(step({ tool: "bash" }), "command")).toBe(true);
		expect(matchesFilter(step({ tool: "read" }), "file")).toBe(true);
		expect(matchesFilter(step({ tool: "grep" }), "search")).toBe(true);
		expect(matchesFilter(step({ tool: "read" }), "command")).toBe(false);
	});

	it("失败只看状态，思考看 llm，编排看 subagent/approval", () => {
		expect(matchesFilter(step({ status: "error" }), "failed")).toBe(true);
		expect(matchesFilter(step({ kind: "llm", tool: undefined }), "thinking")).toBe(true);
		expect(matchesFilter(step({ kind: "subagent", tool: undefined }), "orchestration")).toBe(true);
	});

	it("all 总是命中", () => {
		expect(matchesFilter(step({ kind: "system" }), "all")).toBe(true);
	});
});

describe("轨迹搜索", () => {
	it("大小写不敏感地匹配参数与结果", () => {
		expect(matchesQuery(step({ args: "NAVIGATION_OK" }), "navigation")).toBe(true);
		expect(matchesQuery(step({ result: "Build Failed" }), "failed")).toBe(true);
	});

	it("空搜索词命中全部", () => {
		expect(matchesQuery(step({}), "")).toBe(true);
	});

	it("不相关词不命中", () => {
		expect(matchesQuery(step({ args: "pnpm test" }), "zzz-not-there")).toBe(false);
	});
});
