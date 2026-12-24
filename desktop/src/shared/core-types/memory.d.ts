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
export declare const MEMORY_TYPES: readonly MemoryType[];
/** 记忆只保存策划后的事实；凭据、完整命令和工具日志原文一律不入库。 */
export declare function redactForMemory(text: string): string;
export declare class MemoryStore {
	#private;
	constructor(homeDir: string);
	directory(projectRoot: string): string;
	private topicPath;
	private readState;
	getLastSeq(projectRoot: string): Promise<number>;
	setLastSeq(projectRoot: string, lastSeq: number): Promise<void>;
	list(projectRoot: string): Promise<readonly MemoryEntry[]>;
	read(projectRoot: string, id: string): Promise<MemoryEntry>;
	search(projectRoot: string, query: string, limit?: number): Promise<readonly MemoryEntry[]>;
	write(projectRoot: string, input: MemoryWriteInput): Promise<MemoryEntry>;
	update(projectRoot: string, id: string, input: MemoryUpdateInput): Promise<MemoryEntry>;
	forget(projectRoot: string, id: string): Promise<void>;
	formatSection(projectRoot: string, entries: readonly MemoryEntry[], maxChars?: number): string | undefined;
}
