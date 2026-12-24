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
		readonly textDocument?: {
			readonly uri: string;
			readonly version?: number;
		};
		readonly edits: readonly LspTextEdit[];
	}[];
}
export interface LspInitializeResult {
	readonly capabilities?: Record<string, unknown>;
}
export declare class LspProtocolError extends Error {
	constructor(message: string);
}
/** LSP stdio 用 Content-Length 头分帧；MCP 的按行 reader 不能复用。 */
export declare class LspMessageReader {
	#private;
	constructor(maxBytes?: number);
	push(chunk: Buffer | string, onMessage: (message: unknown) => void): void;
}
/** 序列化一条 LSP JSON-RPC 报文；Content-Type 固定为 UTF-8。 */
export declare function serializeLspMessage(message: unknown): string;
export declare function toLspUri(filePath: string): string;
export declare function fromLspUri(uri: string): string | undefined;
export declare function parseLocations(result: unknown): LspLocation[];
export declare function parseDiagnostics(result: unknown): LspDiagnostic[];
export declare function parseWorkspaceEdit(result: unknown): LspWorkspaceEdit;
