import type { MemoryStore } from "../../memory.ts";
import type { ToolDefinition } from "../../harness/types.ts";
export declare function createMemoryTools(options: {
	readonly store: MemoryStore;
	readonly projectRoot: string;
}): readonly ToolDefinition[];
