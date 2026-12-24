import type { McpServerDraft } from "../mcp/config.ts";
/** 允许由产品写回全局 config.toml 的顶层键；其余键仍由使用者手工维护。 */
export interface GlobalConfigPatch {
	/** providers.json 中的供应商名。 */
	readonly provider?: string;
	/** 该供应商下的模型 ID。 */
	readonly model?: string;
	/** 推理强度档位（off|minimal|low|medium|high|max）。 */
	readonly reasoningEffort?: string;
}
/**
 * 把补丁写回全局 `~/.moros/config.toml`。
 *
 * 采用按行补写而不是整文件重序列化：文件是使用者手工维护的，模板里带有大量注释，
 * 整体重写会把注释与排版全部抹掉。已有键在原位整行替换为规范拼写（snake_case）；
 * 缺失的键插到第一个表格头之前（这些键只属于顶层作用域），没有表格头时追加到末尾。
 * 文件不存在时创建。写入采用临时名 → rename 原子替换，崩溃不会留下半截配置。
 *
 * @param patch 要写回的键值；只允许 GlobalConfigPatch 声明的顶层键。
 * @param options.homeDir 用户主目录，配置位于 `<homeDir>/.moros/config.toml`。
 * @throws 同一键的两种拼写并存（视为配置错误，与加载规则一致），或文件不可读时抛出。
 */
export declare function updateGlobalConfig(
	patch: GlobalConfigPatch,
	options: {
		homeDir: string;
	},
): Promise<void>;
/** `[trusts]` 表的补丁：按路径设置或删除信任决定。 */
export interface TrustsPatch {
	/** 归一化项目路径 → 决定 */
	readonly set?: Readonly<Record<string, boolean>>;
	/** 要删除的归一化项目路径 */
	readonly remove?: readonly string[];
}
/**
 * 把信任决定写回全局 config.toml 的 `[trusts]` 表。
 *
 * 路径键以双引号包裹并转义（TOML 基本字符串，与 JSON 转义一致）；已存在的条目原位
 * 替换，缺失条目追加到表尾；remove 命中的行删除。表不存在时在文件末尾新建。
 * 与 updateGlobalConfig 一样按行补写，保留其余注释与排版，临时名 → rename 原子写。
 * @param patch 决定集合；路径必须先由调用方归一化。
 * @param options.homeDir 用户主目录。
 * @throws 配置文件不可读时抛出错误。
 */
export declare function updateGlobalTrusts(
	patch: TrustsPatch,
	options: {
		homeDir: string;
	},
): Promise<void>;
/** 设置页可写的嵌套表：键为配置组，值按 canonical 名称与允许的拼写给出。 */
declare const SECTION_KEYS: {
	readonly limits: {
		readonly maxTurns: readonly ["maxTurns", "max_turns"];
		readonly spillThreshold: readonly ["spillThreshold", "spill_threshold"];
		readonly streamIdleTimeoutSec: readonly ["streamIdleTimeoutSec", "stream_idle_timeout_sec"];
		readonly maxParallelToolCalls: readonly ["maxParallelToolCalls", "max_parallel_tool_calls"];
	};
	readonly retry: {
		readonly maxRetries: readonly ["maxRetries", "max_retries"];
		readonly maxDelayMs: readonly ["maxDelayMs", "max_delay_ms"];
	};
	readonly memory: {
		readonly enabled: readonly ["enabled"];
		readonly mode: readonly ["mode"];
		readonly windowMessages: readonly ["windowMessages", "window_messages"];
		readonly maxInjectChars: readonly ["maxInjectChars", "max_inject_chars"];
	};
	readonly lsp: {
		readonly enabled: readonly ["enabled"];
		readonly requestTimeoutMs: readonly ["requestTimeoutMs", "request_timeout_ms"];
		readonly maxResults: readonly ["maxResults", "max_results"];
	};
	readonly compaction: {
		readonly compactAt: readonly ["compactAt", "compact_at"];
		readonly keepRecent: readonly ["keepRecent", "keep_recent"];
		readonly summaryTimeoutSec: readonly ["summaryTimeoutSec", "summary_timeout_sec"];
	};
	readonly ui: {
		readonly theme: readonly ["theme"];
		readonly language: readonly ["language"];
		readonly notify: readonly ["notify"];
		readonly fontSize: readonly ["fontSize", "font_size"];
		readonly workStepDetail: readonly ["workStepDetail", "work_step_detail"];
	};
};
type SectionName = keyof typeof SECTION_KEYS;
/** 标量设置补丁；null 表示删除该键。 */
export interface ScalarSettingsPatch {
	readonly provider?: string | null | undefined;
	readonly model?: string | null | undefined;
	readonly reasoningEffort?: string | undefined;
	readonly approval?: string | undefined;
	readonly clientIdentity?: string | null | undefined;
	readonly shellPath?: string | null | undefined;
	readonly proxyMode?: string | null | undefined;
	readonly httpProxy?: string | null | undefined;
}
/** 可写入 TOML 的设置值；布尔用于 limits/memory/lsp 等开关。 */
type SettingValue = string | number | boolean;
/** `[mcp_servers]` 补丁：按 server 名设置或删除整个表。 */
export interface McpServersPatch {
	readonly set?: Readonly<Record<string, McpServerDraft>> | undefined;
	readonly remove?: readonly string[] | undefined;
}
/** 嵌套表设置补丁；null 表示删除该键。 */
export type SectionSettingsPatch = {
	readonly [S in SectionName]?:
		| {
				readonly [K in keyof (typeof SECTION_KEYS)[S]]?: SettingValue | null | undefined;
		  }
		| undefined;
};
/**
 * 把设置页的改动写回全局 config.toml：顶层标量与四个嵌套表都按行补写。
 *
 * 与 updateGlobalConfig 相同，保留注释与排版；目标键在所属作用域内原位替换，缺失时
 * 顶层插到第一个表头前、嵌套项插到对应表尾，表不存在时新建。null 删除键。整体一次
 * 原子替换，不会出现半截配置。
 * @param patch 标量与嵌套表补丁。
 * @param options homeDir 用户主目录。
 * @throws 同一键两种拼写并存、配置不可读时抛出错误。
 */
export declare function updateGlobalSettings(
	patch: ScalarSettingsPatch & SectionSettingsPatch,
	options: {
		homeDir: string;
	},
): Promise<void>;
/**
 * 把 MCP server 写回全局 config.toml 的 `[mcp_servers]` 表。
 *
 * 每个 server 是一个独立表 `[mcp_servers.<name>]`：已存在则逐字段原位替换（保留注释行
 * 与其他字段顺序），新字段追加到表尾；不存在则在文件末尾新建；remove 命中整段删除。
 * 与 updateGlobalTrusts 一致按行补写，其余注释与排版不动，临时名 → rename 原子写。
 * headers/env 写成内联表，避免生成 `[mcp_servers.x.env]` 子表干扰边界判定。
 * @param patch 要设置/删除的 server；调用方应先用 validateMcpServerDraft 校验。
 * @param options.homeDir 用户主目录。
 */
export declare function updateGlobalMcpServers(
	patch: McpServersPatch,
	options: {
		homeDir: string;
	},
): Promise<void>;
export {};
