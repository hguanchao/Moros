import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { afterEach, describe, expect, it, vi } from "vitest";

import { EventStore } from "../src/session/event-store.ts";
import { SnapshotStore } from "../src/session/snapshot-store.ts";
import { ToolPipeline } from "../src/harness/pipeline.ts";
import { LspClient } from "../src/lsp/client.ts";
import { loadLspConfig } from "../src/lsp/config.ts";
import { LspManager } from "../src/lsp/manager.ts";
import { toLspUri } from "../src/lsp/protocol.ts";
import { createLspTools } from "../src/tools/builtins/lsp.ts";

const roots: string[] = [];
const fixtureServer = fileURLToPath(new URL("./fixtures/lsp-stdio-server.mjs", import.meta.url));

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function fixture(options: { readonly trusted?: boolean; readonly defaults?: boolean } = {}) {
	const root = await mkdtemp(join(tmpdir(), "moros-lsp-"));
	roots.push(root);
	const homeDir = join(root, "home");
	const projectRoot = join(root, "project");
	await mkdir(join(homeDir, ".moros"), { recursive: true });
	await mkdir(join(projectRoot, ".moros"), { recursive: true });
	await writeFile(join(projectRoot, "main.ts"), "const value = 1;\nvalue;\n", "utf8");
	await writeFile(
		join(homeDir, ".moros", "lsp.json"),
		JSON.stringify({
			defaults: options.defaults ?? false,
			servers: [
				{
					id: "user",
					languageIds: ["typescript"],
					extensions: [".ts"],
					command: process.execPath,
					args: [fixtureServer],
				},
			],
		}),
	);
	await writeFile(
		join(projectRoot, ".moros", "lsp.json"),
		JSON.stringify({
			defaults: false,
			servers: [
				{
					id: "project",
					languageIds: ["typescript"],
					extensions: [".ts"],
					command: "missing-project-server",
					args: [],
				},
			],
		}),
	);
	return { root, homeDir, projectRoot, file: join(projectRoot, "main.ts") };
}

describe("LSP 代码智能", () => {
	it("通过 Content-Length 帧完成定义、引用、诊断与重命名请求", async () => {
		const { homeDir, projectRoot, file } = await fixture();
		const config = await loadLspConfig({ homeDir, projectRoot, isTrusted: async () => true });
		const server = config.servers.find((entry) => entry.id === "user");
		if (!server) throw new Error("Missing fixture server");
		const client = new LspClient({ server, projectRoot, requestTimeoutMs: 1_000 });
		try {
			const uri = toLspUri(file);
			await client.syncDocument(uri, "typescript", "const value = 1;\nvalue;\n");
			const definitions = await client.definition(uri, 0, 6);
			expect(definitions).toMatchObject([{ uri, range: { start: { line: 1, character: 2 } } }]);
			expect(await client.references(uri, 0, 6, true)).toHaveLength(2);
			expect((await client.diagnostics(uri))[0]?.message).toBe("sample diagnostic");
			expect(await client.rename(uri, 0, 6, "renamed")).toMatchObject({ changes: { [uri]: [{ newText: "renamed" }] } });
		} finally {
			await client.close();
		}
	});

	it("未信任工作区忽略项目级 server 配置，工具查询走用户级 server", async () => {
		const { homeDir, projectRoot, file } = await fixture();
		const calls: string[] = [];
		const fakeClient = {
			syncDocument: vi.fn(async () => undefined),
			definition: vi.fn(async () => [
				{
					uri: toLspUri(file),
					range: { start: { line: 1, character: 2 }, end: { line: 1, character: 8 } },
				},
			]),
			references: vi.fn(async () => []),
			diagnostics: vi.fn(async () => []),
			rename: vi.fn(async () => ({})),
			close: vi.fn(async () => undefined),
		};
		const manager = new LspManager({
			homeDir,
			projectRoot,
			requestTimeoutMs: 1_000,
			maxResults: 10,
			isTrusted: async () => false,
			clientFactory: (options) => {
				calls.push(options.server.id);
				return fakeClient as unknown as LspClient;
			},
		});
		const events = new EventStore(join(projectRoot, "events.jsonl"));
		const pipeline = new ToolPipeline({
			sessionId: "session-1",
			projectRoot,
			mode: "creator",
			approval: "yolo",
			events,
			snapshots: new SnapshotStore(join(projectRoot, "snapshots")),
			tools: createLspTools(manager),
		});
		try {
			const result = await pipeline.run("lsp_definition", { path: "main.ts", line: 1, character: 1 }, "corr-1");
			expect(result.isError).not.toBe(true);
			expect(result.content).toContain("main.ts:2:3");
			expect(calls).toEqual(["user"]);
			expect(fakeClient.syncDocument).toHaveBeenCalledWith(
				toLspUri(file),
				"typescript",
				"const value = 1;\nvalue;\n",
				undefined,
			);
		} finally {
			await events.close();
			await manager.close();
		}
	});
});
