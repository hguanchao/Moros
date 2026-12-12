import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { qualifyWorkspacePath, resolveSandboxPath, unqualifyWorkspacePath } from "../src/harness/path-sandbox.ts";
import { SessionManager } from "../src/session/session-manager.ts";
import { listDirectory, readTextFile } from "../src/workspace/files.ts";

const temporary: string[] = [];

afterEach(async () => {
	await Promise.all(temporary.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function workspaceFixture(): Promise<{ home: string; primary: string; secondary: string }> {
	const root = await mkdtemp(join(tmpdir(), "moros-multi-root-"));
	temporary.push(root);
	const home = join(root, "home");
	const primary = join(root, "primary");
	const secondary = join(root, "secondary");
	await mkdir(home);
	await mkdir(primary);
	await mkdir(secondary);
	return { home, primary, secondary };
}

describe("多根工作区", () => {
	it("会话持久化全部根，分叉继承，旧事件回退到单根", async () => {
		const { home, primary, secondary } = await workspaceFixture();
		const manager = new SessionManager(home);
		const session = await manager.create(primary, { roots: [primary, secondary] });
		expect(session.meta.roots).toEqual([primary, secondary]);
		const events = await session.events.read();
		expect(events[0]).toMatchObject({ type: "session.created", payload: { roots: [primary, secondary] } });
		const reopened = await manager.open(session.meta.id);
		expect(reopened.meta.roots).toEqual([primary, secondary]);
		const forked = await manager.fork(session);
		expect(forked.session.meta.roots).toEqual([primary, secondary]);

		const legacy = await manager.create(primary, { id: "legacy-session" });
		expect(legacy.meta.roots).toBeUndefined();
		expect((await manager.open(legacy.meta.id)).meta.roots).toBeUndefined();
	});

	it("拒绝主根不在首位的 roots", async () => {
		const { home, primary, secondary } = await workspaceFixture();
		const manager = new SessionManager(home);
		await expect(manager.create(primary, { roots: [secondary, primary] })).rejects.toThrow(/first workspace root/);
	});

	it("路径沙箱可解析任一附加根，变更路径按根区分", async () => {
		const { primary, secondary } = await workspaceFixture();
		const roots = [primary, secondary];
		const file = join(secondary, "shared.txt");
		await writeFile(file, "secondary");
		await writeFile(join(primary, "shared.txt"), "primary");

		await expect(resolveSandboxPath(roots, file)).resolves.toBe(file);
		const qualified = qualifyWorkspacePath(roots, file);
		expect(qualified).toBe("root:2/shared.txt");
		expect(unqualifyWorkspacePath(roots, qualified)).toBe(file);
		expect(qualifyWorkspacePath(roots, join(primary, "shared.txt"))).toBe("root:1/shared.txt");
		expect((await readTextFile(roots, qualified)).text).toBe("secondary");
		expect((await listDirectory(roots, "root:2/")).map((entry) => entry.path)).toContain("root:2/shared.txt");
		expect(await readFile(await resolveSandboxPath(roots, "root:1/shared.txt"), "utf8")).toBe("primary");
	});
});
