import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { EventStore } from "../src/session/event-store.ts";
import { SnapshotStore } from "../src/session/snapshot-store.ts";
import {
	createSandboxProvider,
	isSandboxDenied,
	SandboxUnavailableError,
	sandboxEnvironment,
} from "../src/harness/system-sandbox.ts";
import { ToolPipeline } from "../src/harness/pipeline.ts";

const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

describe("进程级沙箱", () => {
	it("清洗敏感环境变量并标记沙箱进程", () => {
		const env = sandboxEnvironment(
			{ OPENAI_API_KEY: "secret", DB_PASSWORD: "pw", AUTH_TOKEN: "t", KEEP_ME: "yes" },
			{ roots: ["/tmp/project"], cwd: "/tmp/project" },
		);
		expect(env).toMatchObject({ KEEP_ME: "yes", MOROS_SANDBOX: "1", PWD: "/tmp/project" });
		expect(env.OPENAI_API_KEY).toBeUndefined();
		expect(env.DB_PASSWORD).toBeUndefined();
		expect(env.AUTH_TOKEN).toBeUndefined();
	});
});

describe("沙箱策略与 provider", () => {
	it("按模式包装 argv 并区分拒绝与 runner 失败", async () => {
		const provider = createSandboxProvider("process");
		const policy = { mode: "workspace-write" as const, workspaceRoot: "/tmp/project", sessionId: "session-1" };
		const confined = await provider.confine(["bash", "-lc", "pwd"], policy);
		expect(confined.argv).toEqual(["bash", "-lc", "pwd"]);
		expect(confined.enforcement).toBe("partial");
		expect(isSandboxDenied("touch: Operation not permitted", confined)).toBe(true);
		expect(isSandboxDenied("exit=1", confined)).toBe(false);
		const full = await provider.confine(["bash"], { ...policy, mode: "full-access" });
		expect(full.enforcement).toBe("none");
	});

	it("不可用的系统后端 fail closed", async () => {
		if (process.platform === "darwin") return;
		const provider = createSandboxProvider("sandbox-exec");
		await expect(
			provider.confine(["bash"], { mode: "workspace-write", workspaceRoot: "/tmp/project" }),
		).rejects.toBeInstanceOf(SandboxUnavailableError);
	});
});

describe("回滚增强", () => {
	it("dry-run 不改文件；冲突检测阻止半恢复；正常回滚追加 checkpoint 事件", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-rollback-"));
		roots.push(root);
		const events = new EventStore(join(root, "stream.jsonl"));
		const snapshots = new SnapshotStore(join(root, "snapshots"));
		const pipeline = new ToolPipeline({
			sessionId: "session-1",
			projectRoot: root,
			mode: "creator",
			approval: "yolo",
			events,
			snapshots,
			tools: [],
		});
		const target = join(root, "file.txt");
		await writeFile(target, "before");
		const before = await snapshots.put(Buffer.from("before"));
		await writeFile(target, "after");
		const after = await snapshots.put(Buffer.from("after"));
		await events.append({
			type: "file.changed",
			payload: { path: "file.txt", op: "modify", before, after, snapshotId: "snap-1" },
		});
		await snapshots.appendRecord("session-1", {
			id: "snap-1",
			phase: "after",
			seq: 1,
			files: [{ path: "file.txt", op: "modify", before, after }],
		});

		const preview = await pipeline.restoreCheckpoint("snap-1", { dryRun: true });
		expect(preview).toEqual({ restored: 1, removed: 0 });
		expect(await readFile(target, "utf8")).toBe("after");

		await writeFile(target, "conflict");
		await expect(pipeline.restoreCheckpoint("snap-1")).rejects.toThrow("Rollback conflicts");
		expect(await readFile(target, "utf8")).toBe("conflict");

		await writeFile(target, "after");
		await pipeline.restoreCheckpoint("snap-1");
		expect(await readFile(target, "utf8")).toBe("before");
		const records = await events.read();
		expect(records.at(-1)).toMatchObject({ type: "rollback.done", payload: { scope: "checkpoint" } });
		await events.close();
	});
});
