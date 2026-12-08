import { mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

const mock = vi.hoisted(() => ({ remainingFailures: 0 }));

// 模拟 Windows 上目标文件被其他句柄占用时的 rename 失败（EPERM），验证退避重试。
vi.mock("node:fs/promises", async (importOriginal) => {
	const actual = await importOriginal<typeof import("node:fs/promises")>();
	return {
		...actual,
		rename: async (from: string, to: string): Promise<void> => {
			if (mock.remainingFailures > 0) {
				mock.remainingFailures -= 1;
				const error = new Error("EPERM: operation not permitted") as NodeJS.ErrnoException;
				error.code = "EPERM";
				throw error;
			}
			await actual.rename(from, to);
		},
	};
});

const { atomicWriteFile } = await import("../src/atomic-file.ts");

const roots: string[] = [];

afterEach(async () => {
	mock.remainingFailures = 0;
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function makeDir(): Promise<string> {
	const root = await mkdtemp(join(tmpdir(), "moros-atomic-"));
	roots.push(root);
	return root;
}

describe("原子写文件", () => {
	it("目标被短暂占用时重试后写入成功", async () => {
		const dir = await makeDir();
		const target = join(dir, "session.state.json");
		await atomicWriteFile(target, "first\n");
		mock.remainingFailures = 2;
		await atomicWriteFile(target, "second\n");
		expect(await readFile(target, "utf8")).toBe("second\n");
		// 成功的替换不应留下临时文件
		expect((await readdir(dir)).filter((name) => name.endsWith(".tmp"))).toHaveLength(0);
	});

	it("持续失败时抛错并清理临时文件", async () => {
		const dir = await makeDir();
		const target = join(dir, "session.state.json");
		mock.remainingFailures = 99;
		await expect(atomicWriteFile(target, "content\n")).rejects.toMatchObject({ code: "EPERM" });
		expect(await readdir(dir)).toHaveLength(0);
	});
});
