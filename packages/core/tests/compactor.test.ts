import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { ContextCompactor } from "@moros/core/compaction/compactor.ts";
import type { CanonicalMessage } from "@moros/core/llm/types.ts";
import { EventStore } from "@moros/core/session/event-store.ts";

const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

describe("ContextCompactor", () => {
	it("返回与结果消息一一对应的 seq，摘要使用被压缩区间的末条事件", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-compactor-"));
		roots.push(root);
		const events = new EventStore(join(root, "stream.jsonl"));
		const compactor = new ContextCompactor(
			{ compactAt: 0.5, keepRecent: 0.5, summaryTimeoutSec: 0 },
			{ summarize: async () => "summary" },
			events,
		);
		const messages: CanonicalMessage[] = [
			{ role: "user", content: "a".repeat(100) },
			{ role: "assistant", content: "b".repeat(100) },
		];

		const result = await compactor.compact(messages, 10, undefined, [1, 2], { force: true });

		expect(result.compacted).toBe(true);
		expect(result.messages).toHaveLength(2);
		expect(result.seqs).toEqual([1, 2]);
	});

	it("摘要失败时标记 degraded，调用方不能当成正常压缩", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-compactor-"));
		roots.push(root);
		const events = new EventStore(join(root, "stream.jsonl"));
		const compactor = new ContextCompactor(
			{ compactAt: 0.5, keepRecent: 0.5, summaryTimeoutSec: 0 },
			{
				summarize: async () => {
					throw new Error("summary failed");
				},
			},
			events,
		);
		const messages: CanonicalMessage[] = [
			{ role: "user", content: "a".repeat(100) },
			{ role: "assistant", content: "b".repeat(100) },
		];

		const result = await compactor.compact(messages, 10, undefined, [1, 2], { force: true });

		expect(result.compacted).toBe(true);
		expect(result.degraded).toBe(true);
	});
});
