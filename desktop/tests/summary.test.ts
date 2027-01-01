import { describe, expect, it } from "vitest";

import type { EventRecord } from "@moros/core";
import {
	deriveSummaryArtifacts,
	deriveSummaryChanges,
	deriveSummaryFiles,
	deriveSummaryPlans,
	deriveSummarySources,
	deriveToolSources,
	flattenTraceSteps,
	latestPlanPreviewFromEvents,
	makeTraceTarget,
	parseTraceTarget,
} from "../src/utils/summary.ts";

function event(seq: number, type: string, payload: unknown): EventRecord {
	return { seq, ts: `2026-12-30T00:00:0${seq}.000Z`, type, payload } as unknown as EventRecord;
}

describe("摘要数据聚合", () => {
	it("计划按提交顺序聚合多版本，并通过 tool_call_id 关联批准文档", () => {
		const events = [
			event(1, "tool.call", {
				tool: "plan",
				args: { plan: "# 第一阶段\n\n1. 搭建场景\n2. 接入地形" },
				toolCallId: "plan-a",
			}),
			event(2, "plan.approved", { toolCallId: "plan-a", path: ".moros/plans/plan-1.md" }),
			event(3, "tool.call", {
				tool: "plan",
				args: { plan: "# 第二阶段\n\n1. 增加作物\n2. 增加天气" },
				toolCallId: "plan-b",
			}),
		];
		const plans = deriveSummaryPlans(events);
		expect(plans).toHaveLength(2);
		expect(plans[0]).toMatchObject({
			toolCallId: "plan-a",
			ordinal: 1,
			title: "第一阶段",
			path: ".moros/plans/plan-1.md",
		});
		expect(plans[0]?.steps.map((step) => step.text)).toEqual(["搭建场景", "接入地形"]);
		expect(plans[1]).toMatchObject({ toolCallId: "plan-b", ordinal: 2, title: "第二阶段" });
		expect(plans[1]?.path).toBeUndefined();
		expect(latestPlanPreviewFromEvents(events)).toEqual({
			text: "# 第二阶段\n\n1. 增加作物\n2. 增加天气",
		});
	});

	it("变更/产物/文件按路径去重保留最近一次，并忽略目录嵌套差异", () => {
		const events = [
			event(1, "tool.call", { tool: "read", args: { path: "src/a.ts" }, toolCallId: "read-a" }),
			event(2, "file.changed", { path: "src/a.ts", op: "create", before: null, after: "a", snapshotId: "s1" }),
			event(3, "tool.call", { tool: "write", args: { path: "src/b.ts" }, toolCallId: "write-b" }),
			event(4, "file.changed", { path: "src/a.ts", op: "modify", before: "a", after: "aa", snapshotId: "s2" }),
			event(5, "file.changed", { path: "src/b.ts", op: "delete", before: "b", after: null, snapshotId: "s3" }),
			event(6, "plan.approved", { toolCallId: "plan-a", path: ".moros/plans/plan-2.md" }),
		];
		expect(deriveSummaryChanges(events)).toEqual([
			{
				seq: 5,
				path: "src/b.ts",
				op: "delete",
				ts: "2026-12-30T00:00:05.000Z",
			},
			{
				seq: 4,
				path: "src/a.ts",
				op: "modify",
				ts: "2026-12-30T00:00:04.000Z",
			},
		]);
		expect(deriveSummaryArtifacts(events)).toEqual([{ path: "src/a.ts", seq: 2 }]);
		expect(deriveSummaryFiles(events).map((item) => item.path)).toEqual([
			".moros/plans/plan-2.md",
			"src/b.ts",
			"src/a.ts",
		]);
	});

	it("来源聚合网页搜索、网页抓取并解析搜索结果的标题/URL/摘要", () => {
		const events = [
			event(1, "tool.call", { tool: "web_search", args: { query: "three.js" }, toolCallId: "search-1" }),
			event(2, "tool.result", {
				tool: "web_search",
				toolCallId: "search-1",
				result:
					"1. Three.js Docs\n   https://threejs.org/docs/\n   Manual and reference.\n\n2. Three.js Wiki\n   https://example.com/wiki\n   Community wiki.",
				isError: false,
			}),
			event(3, "tool.call", { tool: "web_fetch", args: { url: "https://example.com/page" }, toolCallId: "fetch-1" }),
			event(4, "tool.result", {
				tool: "web_fetch",
				toolCallId: "fetch-1",
				result: "UNTRUSTED WEB CONTENT\n\nPage body",
				isError: false,
			}),
			event(5, "user.input", {
				text: "看看这张图",
				images: [
					{
						attachmentId: "img-1",
						mediaType: "image/png",
						width: 100,
						height: 80,
						bytes: 10,
						sourceUrl: "https://example.com/img.png",
					},
				],
			}),
		];
		const sources = deriveSummarySources(events);
		expect(sources.map((source) => source.url)).toEqual([
			"https://example.com/img.png",
			"https://example.com/page",
			"https://example.com/wiki",
			"https://threejs.org/docs/",
		]);
		expect(sources.find((source) => source.url === "https://threejs.org/docs/")).toMatchObject({
			kind: "web",
			title: "Three.js Docs",
			detail: "Manual and reference.",
		});
		expect(sources.find((source) => source.url === "https://example.com/page")?.detail).toContain("Page body");
	});

	it("轨迹目标编码可往返解析，步骤按最新在前展开", () => {
		const target = makeTraceTarget("turn-1", "tool-2");
		expect(parseTraceTarget(target)).toEqual({ turnId: "turn-1", stepId: "tool-2" });
		expect(parseTraceTarget("bad")).toBeUndefined();
		const turns = [
			{ id: "turn-1", index: 1, prompt: "a", steps: [{ id: "s1", kind: "system", title: "one", status: "ok" }] },
			{ id: "turn-2", index: 2, prompt: "b", steps: [{ id: "s2", kind: "system", title: "two", status: "ok" }] },
		] as const;
		expect(flattenTraceSteps(turns).map((item) => item.step.id)).toEqual(["s2", "s1"]);
	});
});

describe("回答引用来源（Citation Pill）", () => {
	it("从本轮 web_search / web_fetch 工具块提取来源，按 URL 去重且最新在前", () => {
		const sources = deriveToolSources([
			{
				callId: "s1",
				name: "web_search",
				args: { query: "moros harness" },
				result: "1. Moros 文档\nhttps://example.com/a\n简介 A\n\n2. Moros 发布\nhttps://example.com/b\n简介 B",
			},
			{ callId: "f1", name: "web_fetch", args: { url: "https://example.com/a" }, result: "页面正文" },
			{
				callId: "s2",
				name: "web_search",
				args: { query: "moros ui" },
				result: "1. 另一篇\nhttps://example.com/c\n简介 C",
			},
			{ callId: "t1", name: "read_file", args: { path: "src/App.tsx" }, result: "…" },
		]);
		expect(sources.map((source) => source.url)).toEqual([
			"https://example.com/c",
			"https://example.com/a",
			"https://example.com/b",
		]);
		expect(sources[1]).toMatchObject({ id: "fetch:f1", kind: "web" });
		expect(sources[0]?.title).toBe("另一篇");
	});

	it("没有检索工具时返回空列表", () => {
		expect(deriveToolSources([{ callId: "r1", name: "read_file", args: {} }])).toEqual([]);
	});
});
