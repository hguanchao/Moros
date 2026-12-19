import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "@moros/core/core.ts";

const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function makeRoot(prefix: string): Promise<string> {
	const root = await mkdtemp(join(tmpdir(), prefix));
	roots.push(root);
	return root;
}

/** 一段最小的 Chat Completions SSE 响应。 */
function sse(events: readonly unknown[]): Response {
	const body = `${events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join("")}data: [DONE]\n\n`;
	return new Response(
		new ReadableStream<Uint8Array>({
			start(controller) {
				controller.enqueue(new TextEncoder().encode(body));
				controller.close();
			},
		}),
		{ status: 200, headers: { "content-type": "text/event-stream" } },
	);
}

const DONE_RESPONSE = () =>
	sse([
		{ choices: [{ delta: { content: "done" } }] },
		{ choices: [{ delta: {}, finish_reason: "stop" }], usage: { prompt_tokens: 20, completion_tokens: 2 } },
	]);

interface Harness {
	readonly core: Core;
	readonly session: Awaited<ReturnType<Core["createSession"]>>;
	/** 主回合以外的请求体；默认派生标题不应产生任何额外请求。 */
	readonly sideRequests: Array<Record<string, unknown>>;
}

async function makeHarness(projectRoot: string, createOptions: { title?: string } = {}): Promise<Harness> {
	const home = await makeRoot("moros-title-home-");
	await mkdir(join(home, ".moros"), { recursive: true });
	await writeFile(
		join(home, ".moros", "config.toml"),
		['provider = "fake"', 'model = "fake-model"', 'approval = "yolo"', ""].join("\n"),
	);
	await writeFile(
		join(home, ".moros", "providers.json"),
		JSON.stringify({
			providers: {
				fake: {
					api: "chat-completions",
					baseUrl: "https://fake.test/v1",
					apiKey: "test",
					models: [
						{
							id: "fake-model",
							maxTokens: 1_000,
							reasoning: false,
							input: ["text"],
							contextWindow: 8_000,
						},
					],
				},
			},
		}),
	);

	const sideRequests: Array<Record<string, unknown>> = [];
	const fetchImpl: typeof fetch = async (_input, init) => {
		const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
		// 主回合请求均带 tools；不带 tools 的请求只可能是旁路调用
		if (!("tools" in body)) sideRequests.push(body);
		return DONE_RESPONSE();
	};

	const core = new Core({ homeDir: home, fetch: fetchImpl });
	const session = await core.createSession(projectRoot, { mode: "creator", ...createOptions });
	return { core, session, sideRequests };
}

async function titleOf(core: Core, projectRoot: string, sessionId: string): Promise<string | undefined> {
	const metas = await core.listSessions(projectRoot);
	return metas.find((item) => item.id === sessionId)?.title;
}

describe("会话标题", () => {
	it("默认取首条用户输入的首行，且不发起额外标题模型请求", async () => {
		const projectRoot = await makeRoot("moros-title-proj-");
		const { core, session, sideRequests } = await makeHarness(projectRoot);
		try {
			await core.runSession(session, "帮我写一个贪吃蛇游戏\n附带排行榜");
			expect(await titleOf(core, projectRoot, session.meta.id)).toBe("帮我写一个贪吃蛇游戏");
			expect(sideRequests).toEqual([]);
		} finally {
			await core.dispose();
		}
	});

	it("已手动改名的会话不再自动命名", async () => {
		const projectRoot = await makeRoot("moros-title-proj-");
		const { core, session } = await makeHarness(projectRoot);
		try {
			await core.renameSession(session, "手动标题");
			await core.runSession(session, "hi");
			expect(await titleOf(core, projectRoot, session.meta.id)).toBe("手动标题");
		} finally {
			await core.dispose();
		}
	});

	it("创建即命名的会话（如 Code review）保留原题", async () => {
		const projectRoot = await makeRoot("moros-title-proj-");
		const { core, session } = await makeHarness(projectRoot, { title: "Code review" });
		try {
			await core.runSession(session, "审查我的提交");
			expect(await titleOf(core, projectRoot, session.meta.id)).toBe("Code review");
		} finally {
			await core.dispose();
		}
	});
});
