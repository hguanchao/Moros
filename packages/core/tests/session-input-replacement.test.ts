import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

import { Core, type ConversationEventsPage, type SessionImageInput } from "@moros/core";
import { AttachmentStore } from "@moros/core/session/attachment-store.ts";

const roots: string[] = [];
const cores: Core[] = [];

const IMAGE: SessionImageInput = {
	mediaType: "image/gif",
	data: "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7",
	width: 1,
	height: 1,
};
const IMAGE_PART = { type: "image_url", image_url: { url: `data:${IMAGE.mediaType};base64,${IMAGE.data}` } };

interface WireRequest {
	readonly model: string;
	readonly reasoning_effort?: string;
	readonly messages: readonly { role: string; content: unknown }[];
}

afterEach(async () => {
	vi.restoreAllMocks();
	await Promise.all(cores.splice(0).map((core) => core.dispose()));
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

function sse(delta: Record<string, unknown>, finishReason = "stop"): Response {
	const events = [{ choices: [{ delta }] }, { choices: [{ delta: {}, finish_reason: finishReason }] }];
	return new Response(`${events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join("")}data: [DONE]\n\n`, {
		headers: { "content-type": "text/event-stream" },
	});
}

async function setup(respond: (request: WireRequest) => Response = () => sse({ content: "done" })) {
	const root = await mkdtemp(join(tmpdir(), "moros-replace-input-"));
	roots.push(root);
	const homeDir = join(root, "home");
	const projectRoot = join(root, "project");
	const configDir = join(homeDir, ".moros");
	await mkdir(configDir, { recursive: true });
	await mkdir(projectRoot);
	await writeFile(
		join(configDir, "config.toml"),
		[
			'provider = "fake"',
			'model = "primary"',
			'approval = "ask"',
			'proxy_mode = "direct"',
			"[retry]",
			"max_retries = 0",
			"[compaction]",
			"compact_at = 0",
			"keep_recent = 0",
		].join("\n"),
	);
	await writeFile(
		join(configDir, "providers.json"),
		JSON.stringify({
			providers: {
				fake: {
					api: "chat-completions",
					baseUrl: "https://fake.test/v1",
					apiKey: "test",
					models: ["primary", "alternate"].map((id) => ({
						id,
						maxTokens: 1000,
						contextWindow: 8000,
						reasoning: true,
						input: ["text", "image"],
					})),
				},
			},
		}),
	);
	const requests: WireRequest[] = [];
	function makeCore(): Core {
		const core = new Core({
			homeDir,
			requestApproval: async () => "allow",
			fetch: async (_input, init) => {
				const request = JSON.parse(String(init?.body)) as WireRequest;
				requests.push(request);
				return respond(request);
			},
		});
		cores.push(core);
		return core;
	}
	const core = makeCore();
	const session = await core.createSession(projectRoot, { title: "Input replacement" });
	return { core, session, requests, makeCore, projectRoot };
}

describe("Core input replacement", () => {
	it("projects repeated replacements before paging, without rewriting the raw stream or fork", async () => {
		const { core, session, requests } = await setup();
		const prefix = await session.append({ type: "user.input", payload: { text: "prefix" } });
		const original = await session.append({ type: "user.input", payload: { text: "original" } });
		const suffix = await session.append({ type: "user.input", payload: { text: "superseded follow-up" } });
		expect(await core.readConversationEventsPage(session, { limit: 1 })).toEqual({
			events: [suffix],
			revisionSeq: 0,
			lastSeq: suffix.seq,
		});

		await core.runSession(session, "first edit", { replacesInputSeq: original.seq });
		const first = await core.readConversationEventsPage(session);
		expect(first.events.filter((event) => event.type === "user.input").map((event) => event.payload.text)).toEqual([
			"prefix",
			"first edit",
		]);
		await core.runSession(session, "new follow-up");
		await core.runSession(session, "", { replacesInputSeq: first.revisionSeq, images: [IMAGE] });
		expect(requests.at(-1)?.messages.slice(1)).toEqual([
			{ role: "user", content: "prefix" },
			{ role: "user", content: [IMAGE_PART] },
		]);

		const raw = await core.readEvents(session);
		const revisions = raw
			.filter((event) => event.type === "user.input")
			.filter((event) => event.payload.replacesInputSeq !== undefined);
		expect(revisions.map((event) => event.payload.replacesInputSeq)).toEqual([original.seq, first.revisionSeq]);
		const latest = revisions[1]!;
		expect(latest.payload).toMatchObject({ text: "", images: [{ mediaType: IMAGE.mediaType }] });
		const newest: ConversationEventsPage = await core.readConversationEventsPage(session, { limit: 2 });
		const watermark = { revisionSeq: latest.seq, lastSeq: raw.length };
		expect(newest).toEqual({ events: raw.slice(-2), ...watermark });
		expect(await core.readConversationEventsPage(session, { beforeSeq: newest.events[0]!.seq, limit: 2 })).toEqual({
			events: [prefix, latest],
			...watermark,
		});
		// A cursor on the old branch still pages the current projection, not the raw prefix at that time.
		expect(await core.readConversationEventsPage(session, { beforeSeq: suffix.seq })).toEqual({
			events: [raw[0], prefix],
			...watermark,
		});
		expect(await core.readConversationEventsPage(session, { beforeSeq: 1 })).toEqual({ events: [], ...watermark });
		expect(await core.readEventsPage(session, { beforeSeq: suffix.seq, limit: 2 })).toEqual([prefix, original]);
		expect(raw.map((event) => event.seq)).toEqual(raw.map((_, index) => index + 1));

		const forked = await core.forkSession(session);
		expect(forked.copied).toBe(raw.length - 1);
		expect((await core.readEvents(forked.session)).slice(1)).toEqual(raw.slice(1));

		await core.runSession(session, "rewrite the prefix itself", { replacesInputSeq: prefix.seq });
		const final = await core.readConversationEventsPage(session);
		expect(final.events.filter((event) => event.type === "user.input").map((event) => event.payload.text)).toEqual([
			"rewrite the prefix itself",
		]);
		expect(final.revisionSeq).toBeGreaterThan(latest.seq);
	});

	it("rejects inactive, non-user, missing and aborted edits before committing or calling the model", async () => {
		const { core, session, requests } = await setup();
		await core.runSession(session, "image prefix", { images: [IMAGE] });
		const old = await session.append({ type: "user.input", payload: { text: "old" } });
		await core.runSession(session, "active", { replacesInputSeq: old.seq });
		const before = await core.readEvents(session);
		const current = await core.readConversationEventsPage(session);
		const onInputCommitted = vi.fn();
		requests.length = 0;

		for (const replacesInputSeq of [old.seq, current.lastSeq, current.lastSeq + 1]) {
			await expect(core.runSession(session, "invalid", { replacesInputSeq, onInputCommitted })).rejects.toThrow(
				"No active user input",
			);
		}
		const edit = { replacesInputSeq: current.revisionSeq, onInputCommitted };
		await expect(core.runSession(session, "", edit)).rejects.toThrow("Replacement input must include text or images");
		await expect(
			core.runSession(session, "already aborted", { ...edit, signal: AbortSignal.abort() }),
		).rejects.toMatchObject({
			name: "AbortError",
		});

		const abort = new AbortController();
		const loadImage = vi.spyOn(AttachmentStore.prototype, "get").mockImplementationOnce(async () => {
			abort.abort();
			return Buffer.from(IMAGE.data, "base64");
		});
		await expect(
			core.runSession(session, "aborted while loading history", { ...edit, signal: abort.signal }),
		).rejects.toMatchObject({
			name: "AbortError",
		});
		expect(loadImage).toHaveBeenCalledOnce();

		expect(onInputCommitted).not.toHaveBeenCalled();
		expect(requests).toHaveLength(0);
		expect(await core.readEvents(session)).toEqual(before);
		expect(await core.readConversationEventsPage(session)).toEqual(current);
	});

	it("rejects an edit if the retained prefix has an unfinished tool call", async () => {
		const { core, session, requests, projectRoot } = await setup();
		await session.append({ type: "user.input", payload: { text: "prefix" } });
		await session.append({
			type: "llm.response",
			payload: {
				text: "",
				toolCalls: [{ id: "unfinished", name: "write", arguments: { path: "ignored.txt", content: "do not write" } }],
				usage: { inputTokens: 1, outputTokens: 1 },
				stopReason: "tool_use",
			},
		});
		const target = await session.append({ type: "user.input", payload: { text: "original" } });
		const original = await core.readEvents(session);

		await expect(core.runSession(session, "edited", { replacesInputSeq: target.seq })).rejects.toThrow(
			"unfinished tool calls",
		);
		expect(await core.readEvents(session)).toEqual(original);
		expect(requests).toEqual([]);
		await expect(readFile(join(projectRoot, "ignored.txt"))).rejects.toMatchObject({ code: "ENOENT" });
	});

	it("reopens the effective text and images without old tools or compaction and keeps the original file effects", async () => {
		const { core, session, requests, makeCore, projectRoot } = await setup((request) =>
			request.messages.at(-1)?.content === "original with a file write"
				? sse(
						{
							tool_calls: [
								{
									index: 0,
									id: "old-write",
									function: {
										name: "write",
										arguments: JSON.stringify({ path: "kept.txt", content: "keep the file" }),
									},
								},
							],
						},
						"tool_calls",
					)
				: sse({ content: "done" }),
		);
		await core.runSession(session, "prefix");
		const prefix = (await core.readEvents(session)).filter(
			(event) => event.type === "user.input" || event.type === "llm.response",
		);
		await core.selectModel(session, "fake", "alternate");
		core.selectEffort(session, "high");
		await core.runSession(session, "original with a file write");
		const original = (await core.readEvents(session)).find(
			(event) => event.type === "user.input" && event.payload.text === "original with a file write",
		)!;
		const compaction = await session.append({
			type: "compaction.done",
			payload: { fromSeq: prefix[0]!.seq, toSeq: prefix[1]!.seq, summary: "discard this summary", summaryChars: 20 },
		});
		await session.append({
			type: "llm.response",
			payload: {
				text: "discard this pending tool",
				toolCalls: [
					{ id: "pending-write", name: "write", arguments: { path: "ignored.txt", content: "do not write" } },
				],
				usage: { inputTokens: 1, outputTokens: 1 },
				stopReason: "tool_use",
			},
		});
		const rawBefore = await core.readEvents(session);
		const requestCount = requests.length;
		const stop = new AbortController();
		const committed = vi.fn(() => {
			expect(requests).toHaveLength(requestCount);
			stop.abort();
		});
		// Abort after the commit; the last model/settings event is now on the discarded branch.
		await core.runSession(session, "edited text", {
			replacesInputSeq: original.seq,
			images: [IMAGE],
			signal: stop.signal,
			onInputCommitted: committed,
		});
		expect(committed).toHaveBeenCalledOnce();
		const rawAfter = await core.readEvents(session);
		expect(rawAfter.slice(0, rawBefore.length)).toEqual(rawBefore);
		expect(rawAfter.slice(rawBefore.length)).toEqual([
			expect.objectContaining({
				type: "user.input",
				payload: expect.objectContaining({ replacesInputSeq: original.seq }),
			}),
			// 中止也会在事件流里留痕；界面据此显示停止提示。
			expect.objectContaining({ type: "run.aborted", payload: { reason: "external" } }),
		]);
		expect(rawAfter).toContainEqual(compaction);
		expect(rawAfter.some((event) => event.type === "tool.result" && event.payload.toolCallId === "old-write")).toBe(
			true,
		);
		await core.dispose();

		const fresh = makeCore();
		const reopened = await fresh.openSession(session.meta.id);
		// 中止事件也落在会话流末尾，这里取最后一条用户输入而不是最后一条事件。
		const revised = (await fresh.readConversationEvents(reopened))
			.filter((event) => event.type === "user.input")
			.at(-1)!;
		if (revised.type !== "user.input") throw new Error("Expected revised input");
		const attachment = await fresh.readAttachment(reopened.meta.id, revised.payload.images![0]!.attachmentId);
		expect(attachment).toMatchObject({ data: IMAGE.data, mediaType: IMAGE.mediaType, width: 1, height: 1 });
		await fresh.runSession(reopened, "continue");
		expect(requests).toHaveLength(requestCount + 1);
		expect(requests.at(-1)).toMatchObject({ model: "alternate", reasoning_effort: "high" });
		expect(requests.at(-1)?.messages.slice(1)).toEqual([
			{ role: "user", content: "prefix" },
			{ role: "assistant", content: "done" },
			{ role: "user", content: [{ type: "text", text: "edited text" }, IMAGE_PART] },
			{ role: "user", content: "continue" },
		]);
		expect(await readFile(join(projectRoot, "kept.txt"), "utf8")).toBe("keep the file");
		await expect(readFile(join(projectRoot, "ignored.txt"))).rejects.toMatchObject({ code: "ENOENT" });
		expect(await fresh.changeStats(reopened.meta.id)).toMatchObject({ files: 1 });
	});

	it("serializes run and manual compact, which summarizes only effective history", async () => {
		const { core, session, requests } = await setup();
		await core.acquireSessionLease(session);
		const original = await session.append({ type: "user.input", payload: { text: "discarded" } });

		const running = core.runSession(session, "replacement", { replacesInputSeq: original.seq });
		await expect(core.compactSession(session)).rejects.toThrow("Session is busy");
		await running;

		const compacting = core.compactSession(session);
		await expect(core.runSession(session, "overlapping run")).rejects.toThrow("Session is busy");
		expect(await compacting).toMatchObject({ compacted: true, covered: 1 });
		expect(requests.at(-1)?.messages[1]).toEqual({
			role: "user",
			content: JSON.stringify([{ role: "user", content: "replacement" }]),
		});
	});
});
