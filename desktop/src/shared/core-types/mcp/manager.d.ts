import type { ToolDefinition } from "../harness/types.ts";
import type { McpTransport } from "./transport.ts";
import type { McpServerConfig, McpStatus } from "./types.ts";
/** 首条消息前给仍在握手的 server 的收口窗口；整个进程只等第一次。 */
export declare const STARTUP_SETTLE_MS = 3000;
/** 断线重连的退避序列；耗尽后停在 unreachable，等使用者在 /mcps 里手动重连。 */
export declare const RECONNECT_DELAYS_MS: readonly [2000, 4000, 8000, 16000, 30000];
export interface McpManagerOptions {
	readonly projectRoot: string;
	/** 全部可访问的工作区根；缺省只有 projectRoot。stdio 的 cwd 仍用主根。 */
	readonly roots?: readonly string[];
	readonly servers: readonly McpServerConfig[];
	readonly version: string;
	/** `${ENV}` / `!command` 的解析来源；缺省 process.env。 */
	readonly env?: NodeJS.ProcessEnv;
	/** HTTP 传输使用的 fetch；测试与代理注入用。 */
	readonly fetch?: typeof fetch;
	/** 测试注入：替换传输层构造。 */
	readonly transportFactory?: (
		config: McpServerConfig,
		environment: {
			readonly env: Record<string, string>;
			readonly headers: Record<string, string>;
		},
	) => McpTransport;
	/** 测试注入：重连退避序列。 */
	readonly reconnectDelaysMs?: readonly number[];
	/** 测试注入：启动收口窗口。 */
	readonly startupSettleMs?: number;
}
/**
 * 一个项目内全部 MCP server 的生命周期。
 *
 * 连接在后台进行，不阻塞宿主启动；工具清单是实时快照，连上后下一轮对话自动补进工具面。
 * 连接失败只影响该 server 的状态，不会让其它 server 或主流程停下来。断开后按固定退避
 * 重连，耗尽后停在 unreachable，由 `/mcps` 的 r 手动重连。
 */
export declare class McpManager {
	#private;
	constructor(options: McpManagerOptions);
	/** 后台启动全部启用的 server；重复调用是幂等的。 */
	start(): void;
	/** 当前可用的 MCP 工具；每次调用按连接状态重新生成，下一轮对话自然拿到新清单。 */
	tools(): readonly ToolDefinition[];
	/** 每个 server 的实时状态，供 `/mcps` 与启动握手轮询。 */
	status(): readonly McpStatus[];
	/**
	 * 等待握手收口；只等第一次。
	 * 超时照常放行，迟到的工具下一轮补上。
	 */
	awaitStartup(): Promise<void>;
	/** 是否已有同名 server；运行时增删前去重。 */
	hasServer(name: string): boolean;
	/**
	 * 运行时新增一个 server 并立即后台连接。同名已存在时忽略。
	 * 配置写回后调用，使变更在无进程重启的情况下生效。
	 */
	addServer(config: McpServerConfig): void;
	/**
	 * 运行时移除一个 server：停止连接并清掉它的工具名缓存。
	 * McpConnection.stop() 是终结态，移除后不可再启动，需要时用 addServer 重建。
	 * @returns 是否命中并移除了该 server。
	 */
	removeServer(name: string): Promise<boolean>;
	/** 用新配置替换一个 server（先移除旧连接再新增），保持运行时与配置一致。 */
	replaceServer(config: McpServerConfig): Promise<void>;
	/** 手动重连一个 server；返回给使用者看的结果说明。 */
	reconnect(name: string): Promise<string>;
	/** 检查全部连接；每个 server 一行。 */
	healthCheck(): Promise<readonly string[]>;
	/** 关闭全部连接与重连定时器；可重复调用。 */
	close(): Promise<void>;
}
