/**
 * 生成 MCP 工具名：`mcp__<server>__<tool>`。
 *
 * 与 pi 的规则一致：除字母、数字、下划线外的字符一律转 `_`；超长或与已有工具重名时追加
 * 8 位内容 hash，保证同一个 server/tool 每次得到相同的名字。`isTaken` 用于跨 server 的
 * 冲突检测。
 * @param server server 名。
 * @param tool server 自己的工具名。
 * @param isTaken 该名字是否已被别的工具占用。
 */
export declare function createMcpToolName(server: string, tool: string, isTaken?: (name: string) => boolean): string;
/** server 的工具命名空间：`mcp__<server>`，`-` 与工具名一样转成 `_`。 */
export declare function mcpNamespace(server: string): string;
