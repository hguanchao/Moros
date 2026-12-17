import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "../src/core.ts";
import { MemoryStore } from "../src/memory.ts";

const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

function sse(content: string): Response {
	const events = [
		{ choices: [{ delta: { content } }] },
		{ choices: [{ delta: {}, finish_reason: "stop" }], usage: { prompt_tokens: 10, completion_tokens: 5 } },
	];
	const body = `${events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join("")}data: [DONE]\n\n`;
	return new Response(body, { headers: { "content-type": "text/event-stream" } });
}

async function fixture(memoryConfig = 'mode = "incremental"\nwindowMessages = 1') {
	const root = await mkdtemp(join(tmpdir(), "moros-memory-core-"));
	roots.push(root);
	const homeDir = join(root, "home");
	const projectRoot = join(root, "project");
	await mkdir(join(homeDir, ".moros"), { recursive: true });
	await mkdir(projectRoot);
	await writeFile(
		join(homeDir, ".moros", "config.toml"),
		[
			'provider = "fake"',
			'model = "fake-model"',
			'approval = "yolo"',
			"llm_title = false",
			"[memory]",
			memoryConfig,
			"",
		].join("\n"),
	);
	await writeFile(
		join(homeDir, ".moros", "providers.json"),
		JSON.stringify({
			providers: {
				fake: {
					api: "chat-completions",
					baseUrl: "https://fake.test/v1",
					apiKey: "test",
					models: [{ id: "fake-model", maxTokens: 1_000, contextWindow: 8_000, reasoning: false, input: ["text"] }],
				},
			},
		}),
	);
	return { homeDir, projectRoot };
}

describe("Core 长期记忆", () => {
	it("把记忆索引注入 system prompt，并提供五个记忆工具", async () => {
		const { homeDir, projectRoot } = await fixture('mode = "explicit_only"');
		const store = new MemoryStore(homeDir);
		await store.write(projectRoot, { type: "user", title: "包管理器", summary: "偏好 pnpm", body: "不要使用 npm。" });
		const requests: Record<string, unknown>[] = [];
		const core = new Core({
			homeDir,
			fetch: async (_url, init) => {
				const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
				requests.push(body);
				return sse("done");
			},
		});
		try {
			const session = await core.createSession(projectRoot);
			await core.runSession(session, "继续");
			const messages = requests[0]?.["messages"] as Array<{ role: string; content: string }>;
			expect(messages[0]?.content).toContain("Memory Index");
			expect(messages[0]?.content).toContain("包管理器");
			const tools = requests[0]?.["tools"] as Array<{ function: { name: string } }>;
			expect(tools.map((tool) => tool.function.name)).toEqual(
				expect.arrayContaining(["read_memory", "search_memory", "remember", "update_memory", "forget_memory"]),
			);
		} finally {
			await core.dispose();
		}
	});

	it("显式请求记忆时在回合后后台提取并落盘", async () => {
		const { homeDir, projectRoot } = await fixture();
		const stores = new MemoryStore(homeDir);
		const warnings: string[] = [];
		const core = new Core({
			homeDir,
			onWarning: (message) => warnings.push(message),
			fetch: async (_url, init) => {
				const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
				if ("tools" in body) return sse("done");
				return sse(
					JSON.stringify([{ type: "user", title: "饮品偏好", summary: "喜欢红茶", body: "用户偏爱伯爵红茶。" }]),
				);
			},
		});
		try {
			const session = await core.createSession(projectRoot);
			await core.runSession(session, "记住我喜欢伯爵红茶");
		} finally {
			await core.dispose();
		}
		const entries = await stores.list(projectRoot);
		expect(warnings).toEqual([]);
		expect(entries.some((entry) => entry.title === "饮品偏好")).toBe(true);
		expect(await stores.getLastSeq(projectRoot)).toBeGreaterThan(0);
	});
});
