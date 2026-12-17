import type { EventRecord } from "./schema.ts";

/**
 * 从事件 payload 派生精简审计摘要：保留路径、命令、审批结果与耗时等可 grep 字段，
 * 但不把工具输出全文、图片数据或上下文消息带进查询目标。
 */
export function auditSummary(event: EventRecord): Record<string, unknown> {
	switch (event.type) {
		case "session.created":
			return { title: event.payload.title, mode: event.payload.mode };
		case "mode.switched":
			return { from: event.payload.from, to: event.payload.to };
		case "message.feedback":
			return { targetSeq: event.payload.targetSeq, rating: event.payload.rating };
		case "model.changed":
			return {
				from: event.payload.fromModel,
				to: event.payload.toModel,
				appliesNextTurn: event.payload.appliesNextTurn,
			};
		case "session.renamed":
			return { title: event.payload.title };
		case "session.archived":
			return { archived: event.payload.archived };
		case "user.input":
			return {
				text: event.payload.text.slice(0, 200),
				...(event.payload.images ? { images: event.payload.images.length } : {}),
			};
		case "llm.request":
			return { endpoint: event.payload.endpoint, model: event.payload.model, messageCount: event.payload.messageCount };
		case "llm.response":
			return { stopReason: event.payload.stopReason, toolCalls: event.payload.toolCalls.length };
		case "tool.call":
			return {
				tool: event.payload.tool,
				args: event.payload.args,
				...(event.payload.toolCallId ? { toolCallId: event.payload.toolCallId } : {}),
			};
		case "tool.result":
			return {
				tool: event.payload.tool,
				isError: event.payload.isError,
				...(event.payload.elapsedMs !== undefined ? { elapsedMs: event.payload.elapsedMs } : {}),
				...(event.payload.toolCallId ? { toolCallId: event.payload.toolCallId } : {}),
			};
		case "approval.requested":
			return { id: event.payload.id, tool: event.payload.tool, args: event.payload.args, reason: event.payload.reason };
		case "approval.granted":
			return {
				...(event.payload.id ? { id: event.payload.id } : {}),
				tool: event.payload.tool,
				decisionMs: event.payload.decisionMs,
				...(event.payload.automatic ? { automatic: true } : {}),
				...(event.payload.sessionApproved ? { sessionApproved: true } : {}),
			};
		case "approval.denied":
			return { id: event.payload.id, tool: event.payload.tool, decisionMs: event.payload.decisionMs };
		case "approval.reviewed":
			return {
				tool: event.payload.tool,
				risk: event.payload.risk,
				decision: event.payload.decision,
				reason: event.payload.reason,
				...(event.payload.model ? { model: event.payload.model } : {}),
			};
		case "question.asked":
			return { id: event.payload.id, toolCallId: event.payload.toolCallId, questions: event.payload.questions.length };
		case "question.answered":
			return { id: event.payload.id, outcome: event.payload.outcome, durationMs: event.payload.durationMs };
		case "plan.approved":
			return { toolCallId: event.payload.toolCallId, path: event.payload.path };
		case "file.changed":
			return { path: event.payload.path, op: event.payload.op, snapshotId: event.payload.snapshotId };
		case "rollback.done":
			return { scope: event.payload.scope, files: event.payload.files };
		case "breakpoint.paused":
		case "breakpoint.resumed":
			return { reason: event.payload.reason };
		case "run.aborted":
			return { ...(event.payload.reason === undefined ? {} : { reason: event.payload.reason }) };
		case "compaction.start":
			return { messageCount: event.payload.messageCount };
		case "compaction.done":
			return { fromSeq: event.payload.fromSeq, toSeq: event.payload.toSeq, summaryChars: event.payload.summaryChars };
		case "subagent.started":
			return { toolCallId: event.payload.toolCallId, task: event.payload.task };
		case "subagent.finished":
			return {
				toolCallId: event.payload.toolCallId,
				steps: event.payload.steps,
				totalTokens: event.payload.totalTokens,
				durationMs: event.payload.durationMs,
				ok: event.payload.ok,
			};
		case "team.created":
		case "team.assigned":
		case "team.message":
		case "team.finished":
			return { ...event.payload };
		case "background-task.started":
		case "background-task.finished":
			return { ...event.payload };
		case "limit.blocked":
			return {
				...(event.payload.rule ? { rule: event.payload.rule } : {}),
				...(event.payload.kind ? { kind: event.payload.kind } : {}),
				...(event.payload.message ? { message: event.payload.message } : {}),
				...(event.payload.command ? { command: event.payload.command } : {}),
			};
		case "error":
			return { kind: event.payload.kind, message: event.payload.message, recoverable: event.payload.recoverable };
	}
}
