import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { EventStore } from "../src/session/event-store.ts";
import { projectDirName } from "../src/session/project-dir.ts";
import { SessionManager } from "../src/session/session-manager.ts";

const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function makeRoot(): Promise<string> {
	const root = await mkdtemp(join(tmpdir(), "moros-list-"));
	roots.push(root);
	return root;
}

describe("会话列表", () => {
	it("并发读取后仍按最后活动时间升序，且不丢会话", async () => {
		const root = await makeRoot();
		const projectRoot = join(root, "project");
		await mkdir(projectRoot, { recursive: true });
		const manager = new SessionManager(root);

		const created: string[] = [];
		for (let index = 0; index < 12; index += 1) {
			const session = await manager.create(projectRoot, { title: `会话 ${index}` });
			await session.append({ type: "user.input", payload: { text: `任务 ${index}` } });
			created.push(session.meta.id);
		}

		const metas = await manager.list(projectRoot);
		expect(metas).toHaveLength(created.length);
		expect(new Set(metas.map((meta) => meta.id))).toEqual(new Set(created));
		const timestamps = metas.map((meta) => meta.updatedAt);
		expect(timestamps).toEqual([...timestamps].sort());
	});

	it("损坏的会话目录被跳过并告警，其余会话照常列出", async () => {
		const root = await makeRoot();
		const projectRoot = join(root, "project");
		await mkdir(projectRoot, { recursive: true });
		const warnings: string[] = [];
		const manager = new SessionManager(root, { onRecoveryWarning: (message) => warnings.push(message) });

		const good = await manager.create(projectRoot, { title: "正常会话" });
		// 首行不是 session.created：目录存在但事件流损坏
		const projectDirectory = join(root, "sessions", projectDirName(projectRoot));
		const broken = join(projectDirectory, "01mbroken000000000000000000");
		await mkdir(broken, { recursive: true });
		await writeFile(
			join(broken, "stream.jsonl"),
			`${JSON.stringify({ type: "user.input", seq: 1, ts: new Date().toISOString(), payload: { text: "x" } })}\n`,
		);

		const metas = await manager.list(projectRoot);
		expect(metas.map((meta) => meta.id)).toEqual([good.meta.id]);
		expect(warnings.some((message) => message.includes("not session.created"))).toBe(true);
	});
});

describe("事件流分页与快照", () => {
	it("readPage 取指定 seq 之前最近的 limit 条，按 seq 升序", async () => {
		const root = await makeRoot();
		const store = new EventStore(join(root, "stream.jsonl"));
		for (let index = 0; index < 10; index += 1) {
			await store.append({ type: "user.input", payload: { text: `第 ${index} 条` } });
		}

		const tail = await store.readPage({ limit: 3 });
		expect(tail.map((event) => event.seq)).toEqual([8, 9, 10]);

		const before = await store.readPage({ beforeSeq: 9, limit: 4 });
		expect(before.map((event) => event.seq)).toEqual([5, 6, 7, 8]);

		// 越界与非法 limit 都被夹到合法范围
		expect(await store.readPage({ beforeSeq: 1 })).toEqual([]);
		expect((await store.readPage({ limit: 0 })).map((event) => event.seq)).toEqual([10]);
		expect(await store.readPage({ limit: 10_000 })).toHaveLength(10);
	});

	it("snapshot 不拷贝（随追加增长），read 返回稳定副本", async () => {
		const root = await makeRoot();
		const store = new EventStore(join(root, "stream.jsonl"));
		await store.append({ type: "user.input", payload: { text: "第一条" } });

		const snapshot = await store.snapshot();
		const copy = await store.read();
		await store.append({ type: "user.input", payload: { text: "第二条" } });

		expect(snapshot).toHaveLength(2);
		expect(copy).toHaveLength(1);
	});
});
