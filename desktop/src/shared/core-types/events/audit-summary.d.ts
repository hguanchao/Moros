import type { EventRecord } from "./schema.ts";
/**
 * 从事件 payload 派生精简审计摘要：保留路径、命令、审批结果与耗时等可 grep 字段，
 * 但不把工具输出全文、图片数据或上下文消息带进查询目标。
 */
export declare function auditSummary(event: EventRecord): Record<string, unknown>;
