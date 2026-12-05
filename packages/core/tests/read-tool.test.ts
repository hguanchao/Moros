import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { createPolicy } from "@moros/core/harness/policy.ts";
import type { ToolContext } from "@moros/core/harness/types.ts";
import { createReadTool } from "@moros/core/tools/builtins/read.ts";
import { READ_RESULT_MAX_BYTES } from "@moros/core/tools/output-collector.ts";

let root = "";
let context: ToolContext;

beforeEach(async () => {
	root = await mkdtemp(join(tmpdir(), "moros-read-"));
	context = { sessionId: "test-session", projectRoot: root, policy: createPolicy("creator", false) };
});

afterEach(async () => {
	await rm(root, { recursive: true, force: true });
});

async function read(args: Record<string, unknown>): Promise<string> {
	const tool = createReadTool();
	// 走一次 schema 解析，补上 offset/limit 默认值；管线里也是先 parse 再 execute
	const result = await tool.execute(tool.schema.parse(args), context);
	return result.content;
}

describe("read 工具的单次输出预算", () => {
	it("小文件按行号原样返回", async () => {
		const file = join(root, "small.txt");
		await writeFile(file, "alpha\nbeta\n");

		expect(await read({ path: file })).toBe("1\talpha\n2\tbeta");
	});

	it("limit 内仍按 16 KiB 提前收口，并给出行数续读提示", async () => {
		const file = join(root, "big.log");
		const body = Array.from({ length: 3000 }, (_, index) => `line-${index + 1} ${"z".repeat(50)}`).join("\n");
		await writeFile(file, body);

		const content = await read({ path: file });
		const shown = /\[Showing lines 1-(\d+) of 3000\. Use offset=\d+ to continue\.\]/.exec(content);

		expect(shown).not.toBeNull();
		const end = Number(shown?.[1]);
		expect(end).toBeGreaterThan(100);
		expect(end).toBeLessThan(1000);
		expect(Buffer.byteLength(content, "utf8")).toBeLessThanOrEqual(READ_RESULT_MAX_BYTES + 200);
	});

	it("单行就超预算时截断该行，仍能继续按 offset 读下一行", async () => {
		const file = join(root, "one-line.json");
		await writeFile(file, `${"x".repeat(40_000)}\nsecond\n`);

		const content = await read({ path: file });

		expect(Buffer.byteLength(content, "utf8")).toBeLessThanOrEqual(READ_RESULT_MAX_BYTES + 200);
		expect(content).toContain("...");
		expect(content).toContain("[Showing lines 1-1 of 2. Use offset=1 to continue.]");
	});
});
