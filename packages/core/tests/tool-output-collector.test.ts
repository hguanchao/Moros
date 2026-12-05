import { readFile, rm, mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { OutputCollector } from "@moros/core/tools/output-collector.ts";

let directory = "";

beforeEach(async () => {
	directory = await mkdtemp(join(tmpdir(), "moros-collector-"));
});

afterEach(async () => {
	await rm(directory, { recursive: true, force: true });
});

/** 逐行拼接，便于断言头尾预览各覆盖到哪一段。 */
function lines(count: number, width = 40): string {
	return Array.from({ length: count }, (_, index) => `line-${index + 1} ${"x".repeat(width)}`).join("\n");
}

describe("OutputCollector", () => {
	it("未超阈值时原样返回，不落盘", async () => {
		const collector = new OutputCollector({ threshold: 4096, directory, name: "1-bash" });
		await collector.write("hello\nworld\n");
		const collected = await collector.finish();

		expect(collected.text).toBe("hello\nworld\n");
		expect(collected.spillPath).toBeUndefined();
		expect(collected.truncated).toBe(false);
	});

	it("超阈值时落盘，并给出规模、头尾预览与续读方式", async () => {
		const body = lines(200);
		const collector = new OutputCollector({ threshold: 1024, directory, name: "7-web_fetch" });
		await collector.write(body);
		const collected = await collector.finish();

		expect(collected.spillPath).toBeDefined();
		const bytes = Buffer.byteLength(body, "utf8");
		expect(collected.text).toContain(`(200 lines, ${bytes} bytes)`);
		expect(collected.text).toContain("line-1 ");
		// 尾部预览必须覆盖到最后一行的结论/报错区，而不是只给开头
		expect(collected.text).toContain("line-200 ");
		// 中段不进预览，只留在文件里
		expect(collected.text).not.toContain("line-100 ");
		expect(collected.text).toContain("read");

		const saved = await readFile(collected.spillPath!, "utf8");
		expect(saved).toBe(body);
	});

	it("没有结尾换行时行数不多算一行", async () => {
		const collector = new OutputCollector({ threshold: 1, directory, name: "2-read" });
		await collector.write("a\nb\nc");
		const collected = await collector.finish();

		expect(collected.text).toContain("(3 lines, 5 bytes)");
	});

	it("关闭落盘时按字节封顶并显式告知被截断", async () => {
		const collector = new OutputCollector({ threshold: 0, directory, maxBytes: 2048, name: "3-read" });
		await collector.write("y".repeat(8192));
		const collected = await collector.finish();

		expect(collected.spillPath).toBeUndefined();
		expect(collected.truncated).toBe(true);
		expect(collected.text).toContain("Output truncated");
		expect(Buffer.byteLength(collected.text, "utf8")).toBeLessThan(2200);
	});
});
