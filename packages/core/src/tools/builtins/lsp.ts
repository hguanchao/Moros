import { readFile } from "node:fs/promises";
import { isAbsolute, relative, resolve } from "node:path";

import { z } from "zod";

import type { ToolDefinition, ToolContext, ToolResult } from "../../harness/types.ts";
import type { LspManager } from "../../lsp/manager.ts";
import {
	fromLspUri,
	toLspUri,
	type LspDiagnostic,
	type LspLocation,
	type LspWorkspaceEdit,
} from "../../lsp/protocol.ts";
import { asToolArguments } from "../tool-utils.ts";

const POSITION = {
	path: z.string().min(1).describe("Workspace-relative or absolute source file path."),
	line: z.number().int().positive().describe("1-based line number."),
	character: z.number().int().positive().describe("1-based character column."),
} as const;

const DEFINITION_SCHEMA = z.object(POSITION);
const REFERENCES_SCHEMA = z.object({
	...POSITION,
	includeDeclaration: z.boolean().default(true),
});
const DIAGNOSTICS_SCHEMA = z.object({
	path: z.string().min(1).describe("Workspace-relative or absolute source file path."),
});
const RENAME_SCHEMA = z.object({
	...POSITION,
	newName: z.string().min(1).describe("Replacement identifier."),
});

const SEVERITIES: Readonly<Record<number, string>> = { 1: "error", 2: "warning", 3: "info", 4: "hint" };

/** LSP 代码智能工具：只读查询，不修改文件；所有位置对模型暴露为 1-based。 */
export function createLspTools(manager: LspManager): readonly ToolDefinition[] {
	return [
		{
			name: "lsp_definition",
			description: "Find symbol definitions with a configured language server.",
			schema: DEFINITION_SCHEMA,
			resource: "read",
			paths: (args) => [asToolArguments(args).path as string],
			applyResolvedPaths: (args, paths) => ({ ...asToolArguments(args), path: paths[0] }),
			isConcurrencySafe: () => true,
			execute: async (args, context) => {
				const input = DEFINITION_SCHEMA.parse(args);
				const { client, uri } = await prepare(manager, input.path, context);
				const locations = await client.definition(uri, input.line - 1, input.character - 1, context.signal);
				return formatLocations(locations, context, manager.maxResults, "No LSP definitions found");
			},
		},
		{
			name: "lsp_references",
			description: "Find symbol references with a configured language server.",
			schema: REFERENCES_SCHEMA,
			resource: "read",
			paths: (args) => [asToolArguments(args).path as string],
			applyResolvedPaths: (args, paths) => ({ ...asToolArguments(args), path: paths[0] }),
			isConcurrencySafe: () => true,
			execute: async (args, context) => {
				const input = REFERENCES_SCHEMA.parse(args);
				const { client, uri } = await prepare(manager, input.path, context);
				const locations = await client.references(
					uri,
					input.line - 1,
					input.character - 1,
					input.includeDeclaration,
					context.signal,
				);
				return formatLocations(locations, context, manager.maxResults, "No LSP references found");
			},
		},
		{
			name: "lsp_diagnostics",
			description: "Read compiler and linter diagnostics for a source file from its language server.",
			schema: DIAGNOSTICS_SCHEMA,
			resource: "read",
			paths: (args) => [asToolArguments(args).path as string],
			applyResolvedPaths: (args, paths) => ({ ...asToolArguments(args), path: paths[0] }),
			isConcurrencySafe: () => true,
			execute: async (args, context) => {
				const input = DIAGNOSTICS_SCHEMA.parse(args);
				const { client, uri } = await prepare(manager, input.path, context);
				const diagnostics = await client.diagnostics(uri, context.signal);
				return formatDiagnostics(diagnostics, context, manager.maxResults);
			},
		},
		{
			name: "lsp_rename",
			description:
				"Preview cross-file text edits for renaming a symbol. Returns edits only; apply them with edit/write tools.",
			schema: RENAME_SCHEMA,
			resource: "read",
			paths: (args) => [asToolArguments(args).path as string],
			applyResolvedPaths: (args, paths) => ({ ...asToolArguments(args), path: paths[0] }),
			isConcurrencySafe: () => true,
			execute: async (args, context) => {
				const input = RENAME_SCHEMA.parse(args);
				const { client, uri } = await prepare(manager, input.path, context);
				const edit = await client.rename(uri, input.line - 1, input.character - 1, input.newName, context.signal);
				return formatWorkspaceEdit(edit, context, manager.maxResults);
			},
		},
	];
}

async function prepare(manager: LspManager, filePath: string, context: ToolContext) {
	const absolute = resolve(filePath);
	const text = await readFile(absolute, "utf8");
	const { client, languageId } = await manager.forFile(absolute);
	const uri = toLspUri(absolute);
	await client.syncDocument(uri, languageId, text, context.signal);
	return { client, uri };
}

function formatLocations(
	locations: readonly LspLocation[],
	context: ToolContext,
	maxResults: number,
	empty: string,
): ToolResult {
	if (locations.length === 0) return { content: empty };
	const lines = locations.slice(0, maxResults).map((location) => {
		const path = displayPath(location.uri, context.roots ?? [context.projectRoot]);
		const { line, character } = location.range.start;
		return `${path}:${line + 1}:${character + 1}`;
	});
	return { content: withLimit(lines.join("\n"), locations.length, maxResults) };
}

function formatDiagnostics(
	diagnostics: readonly LspDiagnostic[],
	context: ToolContext,
	maxResults: number,
): ToolResult {
	if (diagnostics.length === 0) return { content: "No LSP diagnostics" };
	const lines = diagnostics.slice(0, maxResults).map((diagnostic) => {
		const severity = SEVERITIES[diagnostic.severity ?? 0] ?? "diagnostic";
		const source = diagnostic.source ? `${diagnostic.source}: ` : "";
		const code = diagnostic.code === undefined ? "" : ` [${diagnostic.code}]`;
		const { line, character } = diagnostic.range.start;
		return `${severity}${code} at ${line + 1}:${character + 1} ${source}${diagnostic.message}`;
	});
	return { content: withLimit(lines.join("\n"), diagnostics.length, maxResults) };
}

function formatWorkspaceEdit(edit: LspWorkspaceEdit, context: ToolContext, maxResults: number): ToolResult {
	const entries: Array<{ uri: string; range: { start: { line: number; character: number } }; newText: string }> = [];
	for (const [uri, edits] of Object.entries(edit.changes ?? {})) {
		for (const item of edits) entries.push({ uri, ...item });
	}
	for (const change of edit.documentChanges ?? []) {
		if (!change.textDocument) continue;
		for (const item of change.edits) entries.push({ uri: change.textDocument.uri, ...item });
	}
	if (entries.length === 0) return { content: "No LSP rename edits" };
	const lines = entries.slice(0, maxResults).map((entry) => {
		const path = displayPath(entry.uri, context.roots ?? [context.projectRoot]);
		const { line, character } = entry.range.start;
		const text = entry.newText.length > 200 ? `${entry.newText.slice(0, 200)}…` : entry.newText;
		return `${path}:${line + 1}:${character + 1} ${JSON.stringify(text)}`;
	});
	return { content: withLimit(lines.join("\n"), entries.length, maxResults) };
}

function displayPath(uri: string, roots: readonly string[]): string {
	const path = fromLspUri(uri) ?? uri;
	if (!isAbsolute(path)) return path;
	for (const root of roots) {
		const absoluteRoot = resolve(root);
		const relativePath = relative(absoluteRoot, path);
		if (relativePath === "" || (!relativePath.startsWith("..") && !isAbsolute(relativePath))) return relativePath;
	}
	return path;
}

function withLimit(content: string, total: number, maxResults: number): string {
	return total > maxResults ? `${content}\n[Showing ${maxResults} of ${total} results]` : content;
}
