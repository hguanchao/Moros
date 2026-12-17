import { type ChildProcess, type spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";

import { afterEach, describe, expect, it, vi } from "vitest";

import { ToolPipeline } from "../src/harness/pipeline.ts";
import { createPolicy } from "../src/harness/policy.ts";
import type { ApprovalRequest } from "../src/harness/types.ts";
import { EventStore } from "../src/session/event-store.ts";
import { SnapshotStore } from "../src/session/snapshot-store.ts";
import {
	BackgroundTaskManager,
	createBackgroundTaskTools,
	type BackgroundTaskManagerOptions,
} from "../src/tools/builtins/background-task.ts";

const context = { sessionId: "first", projectRoot: process.cwd(), policy: createPolicy("creator") };
const managers: BackgroundTaskManager[] = [];

afterEach(async () => {
	vi.useRealTimers();
	await Promise.all(managers.splice(0).map((manager) => manager.dispose()));
});

function fixture(options: BackgroundTaskManagerOptions = {}) {
	const children: ChildProcess[] = [];
	const spawnProcess = vi.fn(() => {
		const child = Object.assign(new EventEmitter(), {
			stdin: new PassThrough(),
			stdout: new PassThrough(),
			stderr: new PassThrough(),
		}) as unknown as ChildProcess;
		children.push(child);
		return child;
	});
	const terminateProcess = vi.fn((child: ChildProcess) => {
		child.emit("close", null);
	});
	const manager = new BackgroundTaskManager({
		spawnProcess: spawnProcess as unknown as typeof spawn,
		terminateProcess,
		...options,
	});
	managers.push(manager);
	return { manager, children, spawnProcess, terminateProcess };
}

describe("后台 Shell", () => {
	it("会话隔离、两路 UTF-8 解码、增量偏移与标准输入", async () => {
		const { manager, children, spawnProcess } = fixture();
		const id = await manager.start("worker", context, { shellPath: "/bin/sh", platform: "linux" });
		expect(spawnProcess).toHaveBeenCalledWith(
			"/bin/sh",
			["-lc", "worker"],
			expect.objectContaining({ cwd: context.projectRoot, detached: true }),
		);
		const child = children[0]!;
		const bytes = Buffer.from("中");
		child.stdout!.emit("data", bytes.subarray(0, 1));
		child.stderr!.emit("data", Buffer.from("err"));
		child.stdout!.emit("data", bytes.subarray(1));
		expect(manager.logs("first", id, 0)).toEqual({ text: "err中", nextOffset: 6, truncated: false });
		child.stdout!.emit("data", Buffer.from("ok"));
		expect(manager.logs("first", id, 6)).toEqual({ text: "ok", nextOffset: 8, truncated: false });
		expect(manager.logs("first", id, 4)).toEqual({ text: "ok", nextOffset: 8, truncated: true });
		expect(manager.list("other")).toEqual([]);
		expect(() => manager.logs("other", id, 0)).toThrow("Unknown");
		await expect(manager.write("other", id, "x")).rejects.toThrow("Unknown");
		await expect(manager.stop("other", id)).rejects.toThrow("Unknown");
		await manager.write("first", id, "yes\n");
		expect((child.stdin as PassThrough).read().toString()).toBe("yes\n");
		child.emit("close", 4);
		await manager.stop("first", id);
		expect(manager.list("first")[0]).toMatchObject({ status: "exited", exitCode: 4 });
		await expect(manager.write("first", id, "x")).rejects.toThrow("not running");
		manager.forgetSession("first");
		expect(manager.list("first")).toEqual([]);
	});

	it("大块输出保留有效 UTF-8 尾部并按绝对字节续读", async () => {
		const { manager, children } = fixture();
		const id = await manager.start("worker", context, {});
		const bytes = Buffer.from("中文".repeat(100000));
		children[0]!.stdout!.emit("data", bytes);
		const log = manager.logs("first", id, 0);
		expect(log.truncated).toBe(true);
		expect(log.nextOffset).toBe(bytes.length);
		expect(log.text).not.toContain("�");
		expect(Buffer.byteLength(log.text)).toBeLessThanOrEqual(16384);
		expect(log.text.endsWith("中文")).toBe(true);
		children[0]!.stderr!.emit("data", Buffer.from("tail"));
		expect(manager.logs("first", id, log.nextOffset).text).toBe("tail");
	});

	it("快速退出等待开始事件写完，停止和销毁不会重复通知", async () => {
		let release!: () => void;
		const gate = new Promise<void>((resolve) => {
			release = resolve;
		});
		const onFinished = vi.fn();
		const { manager, children, terminateProcess } = fixture({ onStarted: () => gate, onFinished });
		const pending = manager.start("fast", context, {});
		await Promise.resolve();
		children[0]!.emit("close", 0);
		await Promise.resolve();
		expect(onFinished).not.toHaveBeenCalled();
		release();
		const id = await pending;
		await manager.stop("first", id);
		await manager.dispose();
		expect(onFinished).toHaveBeenCalledTimes(1);
		expect(onFinished).toHaveBeenCalledWith({ id, sessionId: "first", status: "exited", exitCode: 0 });
		expect(terminateProcess).not.toHaveBeenCalled();
	});

	it("开始事件写失败会清理已创建的进程", async () => {
		const onFinished = vi.fn();
		const { manager, terminateProcess } = fixture({
			onStarted: async () => {
				throw new Error("write failed");
			},
			onFinished,
		});
		await expect(manager.start("worker", context, {})).rejects.toThrow("write failed");
		expect(terminateProcess).toHaveBeenCalledOnce();
		expect(onFinished).not.toHaveBeenCalled();
		expect(manager.list("first")).toEqual([]);
	});

	it("超时、手动停止和销毁分别只终止一次", async () => {
		vi.useFakeTimers();
		const onFinished = vi.fn();
		const { manager, terminateProcess } = fixture({ onFinished });
		const timeout = await manager.start("timer", context, {}, 1);
		const stopped = await manager.start("stop", context, {}, 3);
		await manager.start("dispose", context, {});
		await vi.advanceTimersByTimeAsync(1000);
		await manager.stop("first", timeout);
		await manager.stop("first", stopped);
		await manager.dispose();
		await vi.advanceTimersByTimeAsync(3000);
		expect(terminateProcess).toHaveBeenCalledTimes(3);
		expect(onFinished.mock.calls.map(([task]) => task.status)).toEqual(["timeout", "stopped", "stopped"]);
		await expect(manager.start("another", context, {})).rejects.toThrow("disposed");
	});

	it("取消与并发上限在启动之前生效", async () => {
		const { manager, spawnProcess } = fixture();
		await expect(manager.start("cancel", { ...context, signal: AbortSignal.abort() }, {})).rejects.toThrow();
		for (let index = 0; index < 16; index++) await manager.start("worker", context, {});
		await expect(manager.start("extra", context, {})).rejects.toThrow("maximum");
		expect(spawnProcess).toHaveBeenCalledTimes(16);
	});

	it("执行经过策略、审批和禁用清单，命令、输入与日志不进入事件或溢出文件", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-bg-policy-"));
		const events = new EventStore(join(root, "events.jsonl"));
		const { manager, children, spawnProcess } = fixture();
		const requests: ApprovalRequest[] = [];
		const pipeline = new ToolPipeline({
			sessionId: "first",
			projectRoot: root,
			mode: "standard",
			approval: "ask",
			events,
			snapshots: new SnapshotStore(root),
			tools: createBackgroundTaskTools({ manager }),
			spillThreshold: 100,
			spillDirectory: root,
			requestApproval: async (request) => {
				requests.push(request);
				return requests.length === 1 ? "allow-session" : "deny";
			},
		});
		try {
			expect((await pipeline.run("background_start", { command: "private-command" }, "a")).isError).toBe(true);
			pipeline.setPolicy("creator", "ask");
			await pipeline.run("background_start", { command: "private-command" }, "b");
			await pipeline.run("background_start", { command: "other-command" }, "c");
			expect(spawnProcess).toHaveBeenCalledOnce();
			const taskId = manager.list("first")[0]!.id;
			await pipeline.run("background_send", { taskId, input: "private-input" }, "d");
			expect(requests.map((request) => request.tool)).toEqual([
				"background_start",
				"background_start",
				"background_send",
			]);
			expect(requests[0]?.args).toEqual({ command: "private-command" });
			expect(requests[2]?.risk).toBe("high");
			pipeline.setPolicy("creator", "yolo");
			const blocked = "shutdown-test-placeholder";
			expect((await pipeline.run("background_send", { taskId, input: blocked }, "e")).content).toContain("denylist");
			expect((await pipeline.run("background_start", { command: blocked }, "f")).content).toContain("denylist");
			expect((children[0]!.stdin as PassThrough).read()).toBeNull();
			const output = "private-output".repeat(100);
			children[0]!.stdout!.emit("data", Buffer.from(output));
			expect((await pipeline.run("background_logs", { taskId }, "g")).content).toContain(output);
			expect(await readdir(root)).toEqual(["events.jsonl"]);
			expect(JSON.stringify(await events.read())).not.toMatch(/private-|other-command|shutdown-test-placeholder/);
		} finally {
			await events.close();
			await rm(root, { recursive: true, force: true });
		}
	});
});
