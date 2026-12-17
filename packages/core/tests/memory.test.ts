import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { createPolicy } from "../src/harness/policy.ts";
import type { ToolContext } from "../src/harness/types.ts";
import { MemoryStore } from "../src/memory.ts";
import { createMemoryTools } from "../src/tools/builtins/memory.ts";

const roots: string[] = [];
const projectRoot = join(tmpdir(), "moros-memory-project");

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function fixture(): Promise<MemoryStore> {
	const home = await mkdtemp(join(tmpdir(), "moros-memory-"));
	roots.push(home);
	return new MemoryStore(home);
}

const context: ToolContext = {
	sessionId: "session-1",
	projectRoot,
	policy: createPolicy("creator"),
};

describe("长期记忆", () => {
	it("写入、更新、搜索、软删除和索引保持一致", async () => {
		const store = await fixture();
		const entry = await store.write(projectRoot, {
			type: "user",
			title: "包管理器",
			summary: "偏好 pnpm",
			body: "始终使用 pnpm，不要使用 npm。",
		});
		expect(entry.id).toBe("包管理器");
		expect((await store.list(projectRoot))[0]?.summary).toBe("偏好 pnpm");
		expect((await store.search(projectRoot, "pnpm"))[0]?.id).toBe(entry.id);
		expect(await store.getLastSeq(projectRoot)).toBe(0);
		await store.setLastSeq(projectRoot, 7);
		expect(await store.getLastSeq(projectRoot)).toBe(7);

		await store.update(projectRoot, entry.id, { summary: "仅用 pnpm", body: "测试通过。" });
		const updated = await store.read(projectRoot, entry.id);
		expect(updated.summary).toBe("仅用 pnpm");
		expect(updated.history).toHaveLength(1);

		await store.forget(projectRoot, entry.id);
		expect(await store.list(projectRoot)).toEqual([]);
		const index = await readFile(join(store.directory(projectRoot), "MEMORY.md"), "utf8");
		expect(index).not.toContain(entry.id);
	});

	it("工具按读写资源分类并过滤敏感内容", async () => {
		const store = await fixture();
		const tools = createMemoryTools({ store, projectRoot });
		expect(tools.map((tool) => [tool.name, tool.resource])).toEqual([
			["read_memory", "read"],
			["search_memory", "read"],
			["remember", "write"],
			["update_memory", "write"],
			["forget_memory", "write"],
		]);
		const remember = tools[2]!;
		await remember.execute(
			{
				type: "project",
				title: "部署细节",
				summary: "API_KEY=secret123",
				body: "token=abcdefghijklmnop",
			},
			context,
		);
		const entry = (await store.list(projectRoot))[0]!;
		expect(entry.summary).toBe("API_KEY=***");
		expect(entry.body).toBe("token=***");
	});
});
