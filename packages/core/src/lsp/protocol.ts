import { fileURLToPath, pathToFileURL } from "node:url";

import { isRecord } from "../guards.ts";

export interface LspPosition {
	readonly line: number;
	readonly character: number;
}

export interface LspRange {
	readonly start: LspPosition;
	readonly end: LspPosition;
}

export interface LspLocation {
	readonly uri: string;
	readonly range: LspRange;
}

export interface LspDiagnostic {
	readonly range: LspRange;
	readonly severity?: number;
	readonly code?: string | number;
	readonly source?: string;
	readonly message: string;
}

export interface LspTextEdit {
	readonly range: LspRange;
	readonly newText: string;
}

export interface LspWorkspaceEdit {
	readonly changes?: Readonly<Record<string, readonly LspTextEdit[]>>;
	readonly documentChanges?: readonly {
		readonly textDocument?: { readonly uri: string; readonly version?: number };
		readonly edits: readonly LspTextEdit[];
	}[];
}

export interface LspInitializeResult {
	readonly capabilities?: Record<string, unknown>;
}

export class LspProtocolError extends Error {
	constructor(message: string) {
		super(message);
		this.name = "LspProtocolError";
	}
}

/** LSP stdio 用 Content-Length 头分帧；MCP 的按行 reader 不能复用。 */
export class LspMessageReader {
	readonly #maxBytes: number;
	#buffer = Buffer.alloc(0);

	constructor(maxBytes = 16 * 1024 * 1024) {
		this.#maxBytes = maxBytes;
	}

	push(chunk: Buffer | string, onMessage: (message: unknown) => void): void {
		this.#buffer = Buffer.concat([this.#buffer, Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)]);
		if (this.#buffer.length > this.#maxBytes) throw new LspProtocolError("LSP message buffer exceeded limit");
		while (true) {
			const headerEnd = this.#buffer.indexOf("\r\n\r\n");
			if (headerEnd < 0) return;
			const header = this.#buffer.subarray(0, headerEnd).toString("latin1");
			const match = /content-length:\s*(\d+)/i.exec(header);
			if (!match) throw new LspProtocolError("LSP message is missing Content-Length");
			const length = Number(match[1]);
			if (!Number.isSafeInteger(length) || length < 0 || length > this.#maxBytes)
				throw new LspProtocolError("Invalid LSP Content-Length");
			const start = headerEnd + 4;
			if (this.#buffer.length < start + length) return;
			const payload = this.#buffer.subarray(start, start + length).toString("utf8");
			this.#buffer = this.#buffer.subarray(start + length);
			onMessage(JSON.parse(payload));
		}
	}
}

/** 序列化一条 LSP JSON-RPC 报文；Content-Type 固定为 UTF-8。 */
export function serializeLspMessage(message: unknown): string {
	const body = JSON.stringify(message);
	const bytes = Buffer.byteLength(body, "utf8");
	return `Content-Length: ${bytes}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n${body}`;
}

export function toLspUri(filePath: string): string {
	return pathToFileURL(filePath).href;
}

export function fromLspUri(uri: string): string | undefined {
	if (!uri.startsWith("file:")) return undefined;
	try {
		return fileURLToPath(uri);
	} catch {
		return undefined;
	}
}

export function parseLocations(result: unknown): LspLocation[] {
	if (Array.isArray(result)) {
		return result.flatMap((entry) => {
			if (isRecord(entry) && isRecord(entry["range"]) && typeof entry["uri"] === "string") {
				const range = parseRange(entry["range"]);
				return range ? [{ uri: entry["uri"], range }] : [];
			}
			if (isRecord(entry) && typeof entry["targetUri"] === "string" && isRecord(entry["targetRange"])) {
				const range = parseRange(entry["targetRange"]);
				return range ? [{ uri: entry["targetUri"], range }] : [];
			}
			return [];
		});
	}
	return [];
}

export function parseDiagnostics(result: unknown): LspDiagnostic[] {
	const source = isRecord(result) && Array.isArray(result["items"]) ? result["items"] : result;
	if (!Array.isArray(source)) return [];
	return source.flatMap((entry): LspDiagnostic[] => {
		if (!isRecord(entry) || !isRecord(entry["range"]) || typeof entry["message"] !== "string") return [];
		const range = parseRange(entry["range"]);
		if (!range) return [];
		const severity = typeof entry["severity"] === "number" ? entry["severity"] : undefined;
		const code = typeof entry["code"] === "string" || typeof entry["code"] === "number" ? entry["code"] : undefined;
		return [
			{
				range,
				message: entry["message"],
				...(severity === undefined ? {} : { severity }),
				...(code === undefined ? {} : { code }),
			},
		];
	});
}

export function parseWorkspaceEdit(result: unknown): LspWorkspaceEdit {
	if (!isRecord(result)) return {};
	const changes: Record<string, LspTextEdit[]> = {};
	if (isRecord(result["changes"])) {
		for (const [uri, rawEdits] of Object.entries(result["changes"])) {
			if (!Array.isArray(rawEdits)) continue;
			const edits = rawEdits.flatMap((edit) => parseTextEdit(edit));
			if (edits.length > 0) changes[uri] = edits;
		}
	}
	const documentChanges: Array<{
		readonly textDocument?: { readonly uri: string; readonly version?: number };
		readonly edits: readonly LspTextEdit[];
	}> = [];
	if (Array.isArray(result["documentChanges"])) {
		for (const change of result["documentChanges"]) {
			if (!isRecord(change) || !Array.isArray(change["edits"])) continue;
			const edits = change["edits"].flatMap((edit) => parseTextEdit(edit));
			if (edits.length === 0) continue;
			const rawDocument = change["textDocument"];
			if (isRecord(rawDocument) && typeof rawDocument["uri"] === "string") {
				const version = typeof rawDocument["version"] === "number" ? rawDocument["version"] : undefined;
				documentChanges.push({
					textDocument: {
						uri: rawDocument["uri"],
						...(version === undefined ? {} : { version }),
					},
					edits,
				});
			} else {
				documentChanges.push({ edits });
			}
		}
	}
	return {
		...(Object.keys(changes).length > 0 ? { changes } : {}),
		...(documentChanges.length > 0 ? { documentChanges } : {}),
	};
}

function parseTextEdit(value: unknown): LspTextEdit[] {
	if (!isRecord(value) || !isRecord(value["range"]) || typeof value["newText"] !== "string") return [];
	const range = parseRange(value["range"]);
	return range ? [{ range, newText: value["newText"] }] : [];
}

function parseRange(value: Record<string, unknown>): LspRange | undefined {
	const start = parsePosition(value["start"]);
	const end = parsePosition(value["end"]);
	return start && end ? { start, end } : undefined;
}

function parsePosition(value: unknown): LspPosition | undefined {
	if (!isRecord(value) || typeof value["line"] !== "number" || typeof value["character"] !== "number") return undefined;
	return { line: value["line"], character: value["character"] };
}
