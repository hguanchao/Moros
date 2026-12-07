import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "../src/core.ts";
import { SnapshotStore } from "../src/session/snapshot-store.ts";

const roots: string[] = [];
const cores: Core[] = [];

afterEach(async () => {
	await Promise.all(cores.splice(0).map((core) => core.dispose()));
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function fixture(fetchImpl?: typeof fetch): Promise<{
	core: Core;
	homeDir: string;
	projectRoot: string;
	workspaceRoot: string;
}> {
	const root = await mkdtemp(join(tmpdir(), "moros-session-workspace-"));
	roots.push(root);
	const homeDir = join(root, "home");
	const projectRoot = join(root, "project");
	const workspaceRoot = join(root, "workspace");
	await mkdir(homeDir);
	await mkdir(projectRoot);
	await mkdir(workspaceRoot);
	const core = new Core({ homeDir, ...(fetchImpl === undefined ? {} : { fetch: fetchImpl }) });
	cores.push(core);
	return { core, homeDir, projectRoot, workspaceRoot };
}

function sse(delta: Record<string, unknown>, finishReason = "stop"): Response {
	const events = [{ choices: [{ delta }] }, { choices: [{ delta: {}, finish_reason: finishReason }] }];
	return new Response(`${events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join("")}data: [DONE]\n\n`, {
		headers: { "content-type": "text/event-stream" },
	});
}

/** 写入测试用的供应商与模型配置；approval=yolo 让文件工具直接执行。 */
async function writeProviderFixture(homeDir: string): Promise<void> {
	const configDir = join(homeDir, ".moros");
	await mkdir(configDir, { recursive: true });
	await writeFile(
		join(configDir, "config.toml"),
		[
			'provider = "fake"',
			'model = "primary"',
			'approval = "yolo"',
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
					models: [{ id: "primary", maxTokens: 1_000, contextWindow: 8_000, reasoning: false, input: ["text"] }],
				},
			},
		}),
	);
}

describe("会话独立工作目录", () => {
	it("workspaceRoot 随 session.created 落盘并可重开读回；projectRoot 保持配置根", async () => {
		const { core, projectRoot, workspaceRoot } = await fixture();
		const session = await core.createSession(projectRoot, { title: "task", workspaceRoot });
		expect(session.meta).toMatchObject({ projectRoot, workspaceRoot });

		const events = await session.events.read();
		expect(events[0]).toMatchObject({ type: "session.created", payload: { projectRoot, workspaceRoot } });

		const reopened = await core.openSession(session.meta.id);
		expect(reopened.meta.projectRoot).toBe(projectRoot);
		expect(reopened.meta.workspaceRoot).toBe(workspaceRoot);
	});

	it("回滚按 workspaceRoot 解析文件路径，不碰 projectRoot", async () => {
		const { core, homeDir, projectRoot, workspaceRoot } = await fixture();
		const session = await core.createSession(projectRoot, { workspaceRoot });
		await writeFile(join(workspaceRoot, "a.txt"), "after");
		await writeFile(join(projectRoot, "keep.txt"), "untouched");
		const store = new SnapshotStore(join(homeDir, ".moros", "snapshots"));
		const before = await store.put(Buffer.from("before"));
		const after = await store.put(Buffer.from("after"));
		await store.appendRecord(session.meta.id, {
			id: "snapshot-1",
			phase: "after",
			seq: 2,
			files: [{ path: "a.txt", op: "modify", before, after }],
		});

		await core.rollbackStep(session);

		expect(await readFile(join(workspaceRoot, "a.txt"), "utf8")).toBe("before");
		expect(await readFile(join(projectRoot, "keep.txt"), "utf8")).toBe("untouched");
	});

	it("默认导出文件落在 workspaceRoot", async () => {
		const { core, projectRoot, workspaceRoot } = await fixture();
		const session = await core.createSession(projectRoot, { workspaceRoot });

		const result = await core.exportSession(session);

		expect(result.path.startsWith(workspaceRoot + sep)).toBe(true);
	});

	it("分叉沿用源会话的 workspaceRoot", async () => {
		const { core, projectRoot, workspaceRoot } = await fixture();
		const source = await core.createSession(projectRoot, { workspaceRoot });

		const forked = await core.forkSession(source);

		expect(forked.session.meta.projectRoot).toBe(projectRoot);
		expect(forked.session.meta.workspaceRoot).toBe(workspaceRoot);
	});

	it("运行时的工具写入落在 workspaceRoot，而不是 projectRoot", async () => {
		let calls = 0;
		const { core, homeDir, projectRoot, workspaceRoot } = await fixture(async () => {
			calls += 1;
			return calls === 1
				? sse(
						{
							tool_calls: [
								{
									index: 0,
									id: "write-1",
									function: {
										name: "write",
										arguments: JSON.stringify({ path: "made.txt", content: "hello" }),
									},
								},
							],
						},
						"tool_calls",
					)
				: sse({ content: "done" });
		});
		await writeProviderFixture(homeDir);
		const session = await core.createSession(projectRoot, { workspaceRoot });

		await core.runSession(session, "write a file");

		expect(await readFile(join(workspaceRoot, "made.txt"), "utf8")).toBe("hello");
		await expect(readFile(join(projectRoot, "made.txt"))).rejects.toMatchObject({ code: "ENOENT" });
	});

	it("未指定 workspaceRoot 的会话保持旧行为：文件根等于 projectRoot", async () => {
		const { core, projectRoot } = await fixture();
		const session = await core.createSession(projectRoot);
		expect(session.meta.workspaceRoot).toBeUndefined();

		const result = await core.exportSession(session);

		expect(result.path.startsWith(projectRoot + sep)).toBe(true);
	});
});
