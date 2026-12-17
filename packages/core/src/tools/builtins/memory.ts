import { z } from "zod";

import type { MemoryStore, MemoryType } from "../../memory.ts";
import type { ToolDefinition } from "../../harness/types.ts";

const ID_SCHEMA = z.object({ id: z.string().min(1).max(80) });
const SEARCH_SCHEMA = z.object({
	query: z.string().min(1).max(200),
	limit: z.number().int().min(1).max(20).default(8),
});
const TYPE_SCHEMA = z.enum(["user", "feedback", "project", "reference"]);
const REMEMBER_SCHEMA = z.object({
	id: z.string().min(1).max(80).optional(),
	type: TYPE_SCHEMA.default("project"),
	title: z.string().min(1).max(120),
	summary: z.string().min(1).max(240),
	body: z.string().min(1).max(8192),
	related: z.array(z.string().min(1).max(240)).max(20).optional(),
});
const UPDATE_SCHEMA = ID_SCHEMA.extend({
	type: TYPE_SCHEMA.optional(),
	title: z.string().min(1).max(120).optional(),
	summary: z.string().min(1).max(240).optional(),
	body: z.string().min(1).max(8192).optional(),
	related: z.array(z.string().min(1).max(240)).max(20).optional(),
});

function render(entry: {
	id: string;
	type: MemoryType;
	title: string;
	summary: string;
	body: string;
	related: readonly string[];
}): string {
	return [
		`${entry.id} [${entry.type}] ${entry.title}`,
		entry.summary,
		"",
		entry.body,
		...entry.related.map((item) => `- ${item}`),
	].join("\n");
}

export function createMemoryTools(options: {
	readonly store: MemoryStore;
	readonly projectRoot: string;
}): readonly ToolDefinition[] {
	const { store, projectRoot } = options;
	return [
		{
			name: "read_memory",
			description: "Read one persistent memory topic from this project's memory store.",
			schema: ID_SCHEMA,
			resource: "read",
			execute: async (args) => {
				const { id } = ID_SCHEMA.parse(args);
				return { content: render(await store.read(projectRoot, id)) };
			},
		},
		{
			name: "search_memory",
			description: "Search persistent memories for durable facts relevant to the current task.",
			schema: SEARCH_SCHEMA,
			resource: "read",
			execute: async (args) => {
				const { query, limit } = SEARCH_SCHEMA.parse(args);
				const entries = await store.search(projectRoot, query, limit);
				return { content: entries.length ? entries.map(render).join("\n\n---\n\n") : "No matching memories." };
			},
		},
		{
			name: "remember",
			description:
				"Save a durable user preference, feedback, project decision, or external reference for future sessions. Do not store secrets, raw commands, or tool logs.",
			schema: REMEMBER_SCHEMA,
			resource: "write",
			execute: async (args) => {
				const input = REMEMBER_SCHEMA.parse(args);
				const entry = await store.write(projectRoot, {
					type: input.type,
					title: input.title,
					summary: input.summary,
					body: input.body,
					...(input.id === undefined ? {} : { id: input.id }),
					...(input.related === undefined ? {} : { related: input.related }),
				});
				return { content: `Saved memory ${entry.id}.` };
			},
		},
		{
			name: "update_memory",
			description: "Update an existing persistent memory while keeping a short history entry.",
			schema: UPDATE_SCHEMA,
			resource: "write",
			execute: async (args) => {
				const { id, ...input } = UPDATE_SCHEMA.parse(args);
				const entry = await store.update(projectRoot, id, {
					...(input.type === undefined ? {} : { type: input.type }),
					...(input.title === undefined ? {} : { title: input.title }),
					...(input.summary === undefined ? {} : { summary: input.summary }),
					...(input.body === undefined ? {} : { body: input.body }),
					...(input.related === undefined ? {} : { related: input.related }),
				});
				return { content: `Updated memory ${entry.id}.` };
			},
		},
		{
			name: "forget_memory",
			description: "Soft-delete a persistent memory by moving it to the trash directory.",
			schema: ID_SCHEMA,
			resource: "write",
			execute: async (args) => {
				const { id } = ID_SCHEMA.parse(args);
				await store.forget(projectRoot, id);
				return { content: `Forgot memory ${id}.` };
			},
		},
	];
}
