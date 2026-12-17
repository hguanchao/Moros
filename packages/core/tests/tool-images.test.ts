import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";
import { z } from "zod";

import { ToolPipeline } from "../src/harness/pipeline.ts";
import type { ToolDefinition } from "../src/harness/types.ts";
import { replayMessages } from "../src/loop/message-replay.ts";
import { AttachmentStore } from "../src/session/attachment-store.ts";
import { EventStore } from "../src/session/event-store.ts";
import { SnapshotStore } from "../src/session/snapshot-store.ts";

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

const imageTool: ToolDefinition = {
	name: "image_tool",
	description: "Return an image",
	schema: z.object({}),
	resource: "read",
	execute: async () => ({ content: "ok", images: [{ mediaType: "image/png", data: PNG, width: 1, height: 1 }] }),
};

describe("多模态工具结果", () => {
	it("图片写入附件目录，事件只含元数据，回放恢复为模型可见图片", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-tool-image-"));
		roots.push(root);
		const attachments = new AttachmentStore();
		const events = new EventStore(join(root, "stream.jsonl"));
		const pipeline = new ToolPipeline({
			sessionId: "session-1",
			projectRoot: root,
			mode: "creator",
			approval: "yolo",
			events,
			snapshots: new SnapshotStore(join(root, "snapshots")),
			attachments,
			sessionDirectory: root,
			tools: [imageTool],
		});

		await events.append({
			type: "llm.response",
			corr: "corr-1",
			payload: {
				text: "",
				toolCalls: [{ id: "call-1", name: "image_tool", arguments: {} }],
				usage: { inputTokens: 1, outputTokens: 1 },
				stopReason: "tool_use",
			},
		});
		const result = await pipeline.run("image_tool", {}, "corr-1", undefined, "call-1");
		const records = await events.read();
		const image = records.find((event) => event.type === "tool.result")?.payload.images?.[0];
		expect(image).toMatchObject({ mediaType: "image/png", width: 1, height: 1, bytes: 70 });
		expect(result.storedImages).toHaveLength(1);
		expect(await readFile(join(root, "attachments", image!.attachmentId))).toHaveLength(image!.bytes);
		expect(JSON.stringify(records)).not.toContain(PNG);

		const replayed = await replayMessages(records, async () => PNG);
		expect(replayed.messages.at(-1)).toMatchObject({
			role: "user",
			content: [{ type: "text" }, { type: "image", mediaType: "image/png", data: PNG }],
		});
		await events.close();
	});
});
