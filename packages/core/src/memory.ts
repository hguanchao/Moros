import { randomUUID } from "node:crypto";
import { mkdir, readFile, readdir, rename } from "node:fs/promises";
import { join } from "node:path";

import { atomicWriteFile } from "./atomic-file.ts";
import { isMissingPath } from "./fs-error.ts";
import { projectDirName } from "./session/project-dir.ts";

export type MemoryType = "user" | "feedback" | "project" | "reference";

export interface MemoryEntry {
	readonly id: string;
	readonly type: MemoryType;
	readonly title: string;
	readonly summary: string;
	readonly body: string;
	readonly history: readonly string[];
	readonly related: readonly string[];
	readonly updatedAt: string;
}

export interface MemoryWriteInput {
	readonly id?: string;
	readonly type: MemoryType;
	readonly title: string;
	readonly summary: string;
	readonly body: string;
	readonly related?: readonly string[];
}

export interface MemoryUpdateInput {
	readonly type?: MemoryType;
	readonly title?: string;
	readonly summary?: string;
	readonly body?: string;
	readonly related?: readonly string[];
}

const MAX_INDEX_LINES = 200;
const MAX_INDEX_BYTES = 25 * 1024;
const MAX_TITLE_CHARS = 120;
const MAX_SUMMARY_CHARS = 240;
const MAX_BODY_CHARS = 8_192;
const MAX_HISTORY_LINES = 8;
export const MEMORY_TYPES: readonly MemoryType[] = ["user", "feedback", "project", "reference"];
const TYPES = MEMORY_TYPES;

function slugify(value: string): string {
	return (
		value
			.toLowerCase()
			.replace(/[^\p{L}\p{N}]+/gu, "-")
			.replace(/^-+|-+$/g, "")
			.slice(0, 48) || `memory-${randomUUID().slice(0, 8)}`
	);
}

function clip(value: string, max: number): string {
	return value.length <= max ? value : `${value.slice(0, max - 1)}…`;
}

/** 记忆只保存策划后的事实；凭据、完整命令和工具日志原文一律不入库。 */
export function redactForMemory(text: string): string {
	return text
		.replace(/(api[_-]?key|token|password|secret)\s*[:=]\s*\S+/gi, "$1=***")
		.replace(/sk-[A-Za-z0-9_-]{16,}/g, "***")
		.replace(/-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----/g, "***")
		.replace(/\b\d{16,19}\b/g, "***");
}

function assertType(type: MemoryType): void {
	if (!TYPES.includes(type)) throw new Error(`Invalid memory type: ${type}`);
}

function render(entry: MemoryEntry): string {
	return [
		"---",
		`id: ${entry.id}`,
		`type: ${entry.type}`,
		`summary: ${entry.summary}`,
		`updated: ${entry.updatedAt}`,
		"---",
		"",
		`# ${entry.title}`,
		"",
		"## Current",
		entry.body,
		"",
		"## History",
		...entry.history.map((line) => `- ${line}`),
		"",
		"## Related",
		...entry.related.map((line) => `- ${line}`),
		"",
	].join("\n");
}

function parse(content: string, id: string): MemoryEntry {
	const lines = content.split("\n");
	if (lines[0] !== "---") throw new Error(`Invalid memory file: ${id}`);
	const end = lines.indexOf("---", 1);
	if (end < 0) throw new Error(`Invalid memory file: ${id}`);
	const front: Record<string, string> = {};
	for (const line of lines.slice(1, end)) {
		const at = line.indexOf(":");
		if (at > 0) front[line.slice(0, at).trim()] = line.slice(at + 1).trim();
	}
	const rest = lines.slice(end + 1);
	const title =
		rest
			.find((line) => line.startsWith("# "))
			?.slice(2)
			.trim() ?? id;
	const section = (name: string): string[] => {
		const start = rest.indexOf(`## ${name}`);
		if (start < 0) return [];
		const result: string[] = [];
		for (const line of rest.slice(start + 1)) {
			if (line.startsWith("## ")) break;
			if (line.trim()) result.push(line.replace(/^- /, ""));
		}
		return result;
	};
	const type = TYPES.includes(front["type"] as MemoryType) ? (front["type"] as MemoryType) : "project";
	return {
		id: front["id"] ?? id,
		type,
		title,
		summary: front["summary"] ?? "",
		body: section("Current").join("\n"),
		history: section("History"),
		related: section("Related"),
		updatedAt: front["updated"] ?? new Date(0).toISOString(),
	};
}

export class MemoryStore {
	readonly #homeDir: string;

	constructor(homeDir: string) {
		this.#homeDir = homeDir;
	}

	directory(projectRoot: string): string {
		return join(this.#homeDir, ".moros", "memory", projectDirName(projectRoot));
	}

	private topicPath(projectRoot: string, id: string): string {
		if (!/^[\p{L}\p{N}_-]+$/u.test(id)) throw new Error("Invalid memory id");
		return join(this.directory(projectRoot), "topics", `${id}.md`);
	}

	private async readState(projectRoot: string): Promise<{ lastSeq: number }> {
		try {
			const raw = await readFile(join(this.directory(projectRoot), "state.json"), "utf8");
			const parsed = JSON.parse(raw) as { lastSeq?: number };
			return { lastSeq: typeof parsed.lastSeq === "number" ? parsed.lastSeq : 0 };
		} catch (error) {
			if (isMissingPath(error)) return { lastSeq: 0 };
			throw error;
		}
	}

	async getLastSeq(projectRoot: string): Promise<number> {
		return (await this.readState(projectRoot)).lastSeq;
	}

	async setLastSeq(projectRoot: string, lastSeq: number): Promise<void> {
		const dir = this.directory(projectRoot);
		await mkdir(dir, { recursive: true });
		await atomicWriteFile(join(dir, "state.json"), `${JSON.stringify({ lastSeq }, null, 2)}\n`);
	}

	async list(projectRoot: string): Promise<readonly MemoryEntry[]> {
		const dir = join(this.directory(projectRoot), "topics");
		let names: string[];
		try {
			names = await readdir(dir);
		} catch (error) {
			if (isMissingPath(error)) return [];
			throw error;
		}
		const entries: MemoryEntry[] = [];
		for (const name of names.filter((item) => item.endsWith(".md")).sort()) {
			const id = name.slice(0, -3);
			entries.push(parse(await readFile(join(dir, name), "utf8"), id));
		}
		return entries;
	}

	async read(projectRoot: string, id: string): Promise<MemoryEntry> {
		return parse(await readFile(this.topicPath(projectRoot, id), "utf8"), id);
	}

	async search(projectRoot: string, query: string, limit = 8): Promise<readonly MemoryEntry[]> {
		const needle = query.trim().toLowerCase();
		if (!needle) return (await this.list(projectRoot)).slice(0, limit);
		return (await this.list(projectRoot))
			.map((entry) => ({
				entry,
				score:
					(entry.title.toLowerCase().includes(needle) ? 5 : 0) +
					(entry.summary.toLowerCase().includes(needle) ? 3 : 0) +
					(entry.body.toLowerCase().includes(needle) ? 1 : 0),
			}))
			.filter((item) => item.score > 0)
			.sort((a, b) => b.score - a.score || b.entry.updatedAt.localeCompare(a.entry.updatedAt))
			.slice(0, limit)
			.map((item) => item.entry);
	}

	async write(projectRoot: string, input: MemoryWriteInput): Promise<MemoryEntry> {
		assertType(input.type);
		const id = input.id ? slugify(input.id) : slugify(input.title);
		const existing = await this.list(projectRoot).then((entries) => entries.find((entry) => entry.id === id));
		if (existing) throw new Error(`Memory ${id} already exists; use update_memory`);
		const now = new Date().toISOString();
		const entry: MemoryEntry = {
			id,
			type: input.type,
			title: clip(redactForMemory(input.title), MAX_TITLE_CHARS),
			summary: clip(redactForMemory(input.summary), MAX_SUMMARY_CHARS),
			body: clip(redactForMemory(input.body), MAX_BODY_CHARS),
			history: [],
			related: (input.related ?? []).map((item) => clip(redactForMemory(item), MAX_SUMMARY_CHARS)).slice(0, 20),
			updatedAt: now,
		};
		await this.#save(projectRoot, entry);
		return entry;
	}

	async update(projectRoot: string, id: string, input: MemoryUpdateInput): Promise<MemoryEntry> {
		const current = await this.read(projectRoot, id);
		if (input.type !== undefined) assertType(input.type);
		const previous = `${current.summary} (${current.updatedAt})`;
		const entry: MemoryEntry = {
			...current,
			...(input.type === undefined ? {} : { type: input.type }),
			...(input.title === undefined ? {} : { title: clip(redactForMemory(input.title), MAX_TITLE_CHARS) }),
			...(input.summary === undefined ? {} : { summary: clip(redactForMemory(input.summary), MAX_SUMMARY_CHARS) }),
			...(input.body === undefined ? {} : { body: clip(redactForMemory(input.body), MAX_BODY_CHARS) }),
			...(input.related === undefined
				? {}
				: { related: input.related.map((item) => clip(redactForMemory(item), MAX_SUMMARY_CHARS)).slice(0, 20) }),
			history: [previous, ...current.history].slice(0, MAX_HISTORY_LINES),
			updatedAt: new Date().toISOString(),
		};
		await this.#save(projectRoot, entry);
		return entry;
	}

	async forget(projectRoot: string, id: string): Promise<void> {
		const source = this.topicPath(projectRoot, id);
		const trash = join(this.directory(projectRoot), ".trash");
		await mkdir(trash, { recursive: true });
		await rename(source, join(trash, `${new Date().toISOString().replace(/[:.]/g, "-")}-${id}.md`));
		await this.#writeIndex(
			projectRoot,
			(await this.list(projectRoot)).filter((entry) => entry.id !== id),
		);
	}

	formatSection(projectRoot: string, entries: readonly MemoryEntry[], maxChars = MAX_INDEX_BYTES): string | undefined {
		if (entries.length === 0) return undefined;
		const lines = [`## Memory Index (${entries.length})`, "Use read_memory/search_memory for topic details."];
		for (const entry of entries) lines.push(`- [${entry.type}] ${entry.title} — ${entry.summary} (${entry.id})`);
		let result = lines.join("\n");
		if (lines.length > MAX_INDEX_LINES) {
			result = `${lines.slice(0, MAX_INDEX_LINES).join("\n")}\n… index truncated; use search_memory.`;
		}
		if (Buffer.byteLength(result, "utf8") > maxChars) {
			result = `${Buffer.from(result, "utf8")
				.subarray(0, Math.max(0, maxChars - 64))
				.toString("utf8")}\n… index truncated.`;
		}
		return result;
	}

	async #save(projectRoot: string, entry: MemoryEntry): Promise<void> {
		const dir = join(this.directory(projectRoot), "topics");
		await mkdir(dir, { recursive: true });
		await atomicWriteFile(this.topicPath(projectRoot, entry.id), render(entry));
		await this.#writeIndex(projectRoot, await this.list(projectRoot));
	}

	async #writeIndex(projectRoot: string, entries: readonly MemoryEntry[]): Promise<void> {
		const dir = this.directory(projectRoot);
		await mkdir(dir, { recursive: true });
		const lines = [
			"# Memory Index",
			...entries.map((entry) => `- [${entry.type}] ${entry.title} — ${entry.summary} (${entry.id})`),
		];
		await atomicWriteFile(join(dir, "MEMORY.md"), `${lines.join("\n")}\n`);
	}
}
