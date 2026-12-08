import { appendFile, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { EventStore } from "../src/session/event-store.ts";

const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function makeStore(): Promise<{ store: EventStore; path: string; warnings: string[] }> {
	const root = await mkdtemp(join(tmpdir(), "moros-events-"));
	roots.push(root);
	const path = join(root, "stream.jsonl");
	const warnings: string[] = [];
	return { store: new EventStore(path, { onRecoveryWarning: (message) => warnings.push(message) }), path, warnings };
}

describe("事件流落盘", () => {
	it("追加后可立即读到，flushDurable 幂等且不改变内容", async () => {
		const { store, path } = await makeStore();
		await store.append({ type: "user.input", payload: { text: "第一条" } });
		await store.append({ type: "user.input", payload: { text: "第二条" } });
		await store.flushDurable();
		await store.flushDurable();

		const lines = (await readFile(path, "utf8")).trim().split("\n");
		expect(lines).toHaveLength(2);
		expect(JSON.parse(lines[1] ?? "").payload.text).toBe("第二条");
	});

	it("崩溃留下的半截尾行在下次加载时被截掉并告警", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-events-"));
		roots.push(root);
		const path = join(root, "stream.jsonl");
		const complete = JSON.stringify({
			type: "user.input",
			seq: 1,
			ts: new Date().toISOString(),
			payload: { text: "完整事件" },
		});
		// 第二条只写了一半：模拟写入过程中断电
		await writeFile(path, `${complete}\n{"type":"user.input","seq":2,"ts":"2026-`);

		const warnings: string[] = [];
		const store = new EventStore(path, { onRecoveryWarning: (message) => warnings.push(message) });
		const events = await store.read();

		expect(events).toHaveLength(1);
		expect(warnings.some((message) => message.includes("incomplete trailing event bytes"))).toBe(true);
		// 截断后的文件仍是合法 JSONL，可以继续追加
		const appended = await store.append({ type: "user.input", payload: { text: "崩溃后继续" } });
		expect(appended.seq).toBe(2);
		expect((await readFile(path, "utf8")).trim().split("\n")).toHaveLength(2);
	});

	it("seq 不连续的事件流在加载时报错，而不是悄悄错位", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-events-"));
		roots.push(root);
		const path = join(root, "stream.jsonl");
		const line = (seq: number): string =>
			JSON.stringify({ type: "user.input", seq, ts: new Date().toISOString(), payload: { text: `第 ${seq} 条` } });
		await writeFile(path, `${line(1)}\n${line(3)}\n`);

		const store = new EventStore(path);
		await expect(store.read()).rejects.toThrow(/expected 2, received 3/);
	});

	it("关闭写句柄后仍可继续追加，seq 保持连续", async () => {
		const { store, path } = await makeStore();
		await store.append({ type: "user.input", payload: { text: "第一条" } });
		await store.close();
		const second = await store.append({ type: "user.input", payload: { text: "第二条" } });
		await store.close();

		expect(second.seq).toBe(2);
		expect((await readFile(path, "utf8")).trim().split("\n")).toHaveLength(2);
	});

	it("句柄空闲超时后自动关闭，之后追加会重新打开", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-events-"));
		roots.push(root);
		const path = join(root, "stream.jsonl");
		const store = new EventStore(path, { handleIdleMs: 20 });

		await store.append({ type: "user.input", payload: { text: "第一条" } });
		await new Promise((resolve) => setTimeout(resolve, 60));
		const second = await store.append({ type: "user.input", payload: { text: "第二条" } });
		await store.close();

		expect(second.seq).toBe(2);
	});

	it("句柄打开期间遇到残行，reload 会先关句柄再截断", async () => {
		const { store, path } = await makeStore();
		await store.append({ type: "user.input", payload: { text: "第一条" } });
		// 模拟另一个写入者/崩溃留下的半截行
		await appendFile(path, '{"type":"user.input","seq":2');

		const events = await store.reload();
		expect(events).toHaveLength(1);
		const appended = await store.append({ type: "user.input", payload: { text: "截断后继续" } });
		await store.close();
		expect(appended.seq).toBe(2);
	});
});
