import { mkdir, mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "../src/core.ts";

const roots: string[] = [];
const cores: Core[] = [];

afterEach(async () => {
	await Promise.all(cores.splice(0).map((core) => core.dispose()));
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function makeCore(): Promise<{ core: Core; projectRoot: string }> {
	const root = await mkdtemp(join(tmpdir(), "moros-lease-"));
	roots.push(root);
	const homeDir = join(root, "home");
	const projectRoot = join(root, "project");
	await mkdir(homeDir);
	await mkdir(projectRoot);
	const core = new Core({ homeDir });
	cores.push(core);
	return { core, projectRoot };
}

describe("会话租约释放", () => {
	it("释放后锁文件被删除，重复释放无副作用", async () => {
		const { core, projectRoot } = await makeCore();
		const session = await core.createSession(projectRoot);
		await core.acquireSessionLease(session);
		await core.releaseSessionLease(session.meta.id);
		expect(await readdir(session.directory)).not.toContain("session.lock");
		// 未持有时再释放：不抛错，也不应阻塞
		await core.releaseSessionLease(session.meta.id);
		expect(core.hasSessionLease(session.meta.id)).toBe(false);
	});

	it("释放进行中立即重新抢租约不会撞上自己留下的锁", async () => {
		const { core, projectRoot } = await makeCore();
		const session = await core.createSession(projectRoot);
		await core.acquireSessionLease(session);
		// 故意不 await：释放已经删掉内存条目、但锁文件还在磁盘上，这个窗口里再抢会撞到自己的锁
		const releasing = core.releaseSessionLease(session.meta.id);
		await expect(core.acquireSessionLease(session)).resolves.toBeUndefined();
		await releasing;
		await core.releaseSessionLease(session.meta.id);
		expect(await readdir(session.directory)).not.toContain("session.lock");
	});
});
