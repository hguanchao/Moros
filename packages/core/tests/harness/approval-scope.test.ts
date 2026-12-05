import { describe, expect, it } from "vitest";

import { approvalScope } from "../../src/harness/approval-scope.ts";

describe("会话级放行的作用域", () => {
	it("展示标签截断，但缓存键保留完整命令前缀", () => {
		const head = `long-command ${"x".repeat(60)}`;
		const left = approvalScope("bash", { command: `${head}-a` });
		const right = approvalScope("bash", { command: `${head}-b` });

		expect(left.label).toBe(right.label);
		expect(left.label.endsWith("…")).toBe(true);
		expect(left.key).not.toBe(right.key);
	});

	it("非 shell 工具按工具名放行", () => {
		expect(approvalScope("write", { path: "a.txt" })).toEqual({ key: "write", label: "write" });
	});
});
