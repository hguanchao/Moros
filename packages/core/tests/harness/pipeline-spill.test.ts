import { mkdir, mkdtemp, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { z } from "zod";

import { ToolPipeline } from "@moros/core/harness/pipeline.ts";
import type { ToolDefinition } from "@moros/core/harness/types.ts";
import { EventStore } from "@moros/core/session/event-store.ts";
import { SnapshotStore } from "@moros/core/session/snapshot-store.ts";
import { SPILL_READBACK_MAX_BYTES } from "@moros/core/tools/output-collector.ts";

let root = "";
let spill = "";
let events: EventStore;

/** 固定返回 120 KB 的只读工具：足以超过测试里的 1 KB 阈值，用来观察落盘行为。 */
const bigRead: ToolDefinition = {
	name: "bigread",
	description: "Test read tool",
	schema: z.object({ path: z.string().min(1) }),
	resource: "read",
	paths: (args) => [(args as { path: string }).path],
	execute: async () => ({ content: "x".repeat(120_000) }),
};

beforeEach(async () => {
	root = await mkdtemp(join(tmpdir(), "moros-spill-"));
	spill = join(root, "spill");
	await mkdir(spill, { recursive: true });
	events = new EventStore(join(root, "events.jsonl"));
});

afterEach(async () => {
	await rm(root, { recursive: true, force: true });
});

function createPipeline(): ToolPipeline {
	return new ToolPipeline({
		sessionId: "test-session",
		projectRoot: root,
		mode: "creator",
		approval: "yolo",
		events,
		snapshots: new SnapshotStore(join(root, "snapshots")),
		tools: [bigRead],
		spillThreshold: 1024,
		spillDirectory: spill,
	});
}

describe("管线落盘与回读豁免", () => {
	it("普通文件的结果超限时落盘，事件里带 spillPath", async () => {
		const file = join(root, "big.txt");
		await writeFile(file, "seed");

		const result = await createPipeline().run("bigread", { path: file }, "turn-1");

		expect(result.content).toContain("Full output saved to");
		const spilled = (await events.read()).find((event) => event.type === "tool.result");
		expect(spilled?.payload).toMatchObject({ tool: "bigread" });
		expect(spilled?.payload).toHaveProperty("spillPath");
	});

	it("读取 spill 目录里的结果时不二次落盘，按回读上限收口", async () => {
		const file = join(spill, "old-web-fetch.log");
		await writeFile(file, "seed");

		const result = await createPipeline().run("bigread", { path: file }, "turn-2");

		expect(result.content).not.toContain("Full output saved to");
		expect(result.content).toContain("Output truncated at the configured safety limit.");
		expect(Buffer.byteLength(result.content, "utf8")).toBeLessThanOrEqual(SPILL_READBACK_MAX_BYTES + 200);
		// 回读本身不再产生新的 spill 文件
		expect(await readdir(spill)).toEqual(["old-web-fetch.log"]);
	});
});
