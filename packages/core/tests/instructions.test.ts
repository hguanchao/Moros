import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "../src/core.ts";
import {
	MAX_INSTRUCTION_BYTES,
	UserInstructionsConflictError,
	loadWorkspaceInstructions,
	readUserInstructions,
	writeUserInstructions,
} from "../src/instructions.ts";

const directories: string[] = [];

async function homeDirectory(): Promise<string> {
	const directory = await mkdtemp(join(tmpdir(), "moros-instructions-"));
	directories.push(directory);
	return directory;
}

afterEach(async () => {
	await Promise.all(directories.splice(0).map((directory) => rm(directory, { recursive: true, force: true })));
});

describe("user-level instructions", () => {
	it("reads a missing file as an empty editable value and saves it atomically", async () => {
		const homeDir = await homeDirectory();
		const initial = await readUserInstructions(homeDir);
		expect(initial).toEqual({ content: "", revision: null, oversized: false, maxBytes: MAX_INSTRUCTION_BYTES });

		const saved = await writeUserInstructions(homeDir, "Use concise answers.\n", initial.revision);
		expect(saved).toMatchObject({ content: "Use concise answers.\n", oversized: false });
		expect(saved.revision).toMatch(/^[a-f0-9]{64}$/);
		expect(await readFile(join(homeDir, ".moros", "AGENTS.md"), "utf8")).toBe("Use concise answers.\n");
		expect(await readUserInstructions(homeDir)).toEqual(saved);
	});

	it("rejects oversized saves by UTF-8 byte count and preserves the previous file", async () => {
		const homeDir = await homeDirectory();
		const initial = await readUserInstructions(homeDir);
		const exact = "中".repeat(Math.floor(MAX_INSTRUCTION_BYTES / 3));
		const remainder = "x".repeat(MAX_INSTRUCTION_BYTES - Buffer.byteLength(exact, "utf8"));
		const saved = await writeUserInstructions(homeDir, exact + remainder, initial.revision);
		expect(Buffer.byteLength(saved.content, "utf8")).toBe(MAX_INSTRUCTION_BYTES);
		await expect(writeUserInstructions(homeDir, `${saved.content}x`, saved.revision)).rejects.toThrow("32 KiB");
		expect(await readFile(join(homeDir, ".moros", "AGENTS.md"), "utf8")).toBe(saved.content);
	});

	it("detects an external edit instead of overwriting it", async () => {
		const homeDir = await homeDirectory();
		const original = await writeUserInstructions(homeDir, "original", null);
		await writeFile(join(homeDir, ".moros", "AGENTS.md"), "external edit", "utf8");

		await expect(writeUserInstructions(homeDir, "my draft", original.revision)).rejects.toBeInstanceOf(
			UserInstructionsConflictError,
		);
		expect(await readFile(join(homeDir, ".moros", "AGENTS.md"), "utf8")).toBe("external edit");
	});

	it("does not load an oversized file into the editor or truncate it on read", async () => {
		const homeDir = await homeDirectory();
		const path = join(homeDir, ".moros", "AGENTS.md");
		await mkdir(join(homeDir, ".moros"), { recursive: true });
		const content = "x".repeat(MAX_INSTRUCTION_BYTES + 1);
		await writeFile(path, content, "utf8");

		expect(await readUserInstructions(homeDir)).toMatchObject({ content: "", oversized: true });
		expect(await readFile(path, "utf8")).toBe(content);
	});

	it("truncates runtime instructions at a valid UTF-8 boundary", async () => {
		const homeDir = await homeDirectory();
		const path = join(homeDir, ".moros", "AGENTS.md");
		await mkdir(join(homeDir, ".moros"), { recursive: true });
		const content = `${"a".repeat(MAX_INSTRUCTION_BYTES - 1)}中尾部`;
		await writeFile(path, content, "utf8");

		const loaded = await loadWorkspaceInstructions({
			homeDir,
			projectRoot: homeDir,
			includeProject: false,
		});
		expect(loaded.user?.truncated).toBe(true);
		expect(loaded.user?.content).toBe("a".repeat(MAX_INSTRUCTION_BYTES - 1));
		expect(loaded.user?.content).not.toContain("\uFFFD");
	});

	it("rejects non-files and invalid UTF-8 without exposing their contents", async () => {
		const directoryHome = await homeDirectory();
		await mkdir(join(directoryHome, ".moros", "AGENTS.md"), { recursive: true });
		await expect(readUserInstructions(directoryHome)).rejects.toThrow("不是普通文件");

		const invalidHome = await homeDirectory();
		await mkdir(join(invalidHome, ".moros"), { recursive: true });
		await writeFile(join(invalidHome, ".moros", "AGENTS.md"), Buffer.from([0xff]));
		await expect(readUserInstructions(invalidHome)).rejects.toThrow("有效的 UTF-8");
	});

	it("serializes concurrent saves on one Core and keeps the first revision authoritative", async () => {
		const homeDir = await homeDirectory();
		const core = new Core({ homeDir });
		try {
			const initial = await core.getUserInstructions();
			const [first, second] = await Promise.allSettled([
				core.saveUserInstructions("first", initial.revision),
				core.saveUserInstructions("second", initial.revision),
			]);
			// 同一版本被两个保存同时提交：串行执行后第二个必然发现版本已被第一个改写
			expect(first.status).toBe("fulfilled");
			expect(second.status).toBe("rejected");
			if (second.status === "rejected") expect(second.reason).toBeInstanceOf(UserInstructionsConflictError);
			expect(await readFile(join(homeDir, ".moros", "AGENTS.md"), "utf8")).toBe("first");
		} finally {
			await core.dispose();
		}
	});

	it("preserves BOM and CRLF bytes when saving unchanged content", async () => {
		const homeDir = await homeDirectory();
		await mkdir(join(homeDir, ".moros"), { recursive: true });
		const original = Buffer.from("\uFEFFline one\r\nline two\r\n", "utf8");
		await writeFile(join(homeDir, ".moros", "AGENTS.md"), original);

		const snapshot = await readUserInstructions(homeDir);
		expect(snapshot.content).toBe("\uFEFFline one\r\nline two\r\n");
		const saved = await writeUserInstructions(homeDir, snapshot.content, snapshot.revision);
		expect(saved.revision).toBe(snapshot.revision);
		expect(await readFile(join(homeDir, ".moros", "AGENTS.md"))).toEqual(original);
	});
});
