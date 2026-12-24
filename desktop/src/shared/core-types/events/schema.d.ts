import { z } from "zod";
declare const UserInputImageSchema: z.ZodObject<
	{
		attachmentId: z.ZodString;
		mediaType: z.ZodEnum<{
			"image/png": "image/png";
			"image/jpeg": "image/jpeg";
			"image/webp": "image/webp";
			"image/gif": "image/gif";
		}>;
		width: z.ZodNumber;
		height: z.ZodNumber;
		bytes: z.ZodNumber;
		sourceUrl: z.ZodOptional<z.ZodString>;
	},
	z.core.$strip
>;
/** user.input 事件中持久化的图片附件元数据；二进制数据单独存储。 */
export type UserInputImage = z.infer<typeof UserInputImageSchema>;
/**
 * 按事件类型校验 payload 的判别联合，防止持久化无效事件。
 */
export declare const EventSchema: z.ZodDiscriminatedUnion<
	[
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"session.created">;
				payload: z.ZodObject<
					{
						title: z.ZodString;
						projectRoot: z.ZodString;
						workspaceRoot: z.ZodOptional<z.ZodString>;
						roots: z.ZodOptional<z.ZodArray<z.ZodString>>;
						mode: z.ZodEnum<{
							standard: "standard";
							creator: "creator";
						}>;
						forkedFrom: z.ZodOptional<z.ZodString>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"mode.switched">;
				payload: z.ZodObject<
					{
						from: z.ZodEnum<{
							standard: "standard";
							creator: "creator";
						}>;
						to: z.ZodEnum<{
							standard: "standard";
							creator: "creator";
						}>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"message.feedback">;
				payload: z.ZodObject<
					{
						targetSeq: z.ZodNumber;
						rating: z.ZodEnum<{
							up: "up";
							down: "down";
							none: "none";
						}>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"model.changed">;
				payload: z.ZodObject<
					{
						from: z.ZodString;
						to: z.ZodString;
						fromModel: z.ZodString;
						toModel: z.ZodString;
						appliesNextTurn: z.ZodBoolean;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"session.renamed">;
				payload: z.ZodObject<
					{
						title: z.ZodString;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"session.archived">;
				payload: z.ZodObject<
					{
						archived: z.ZodBoolean;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"user.input">;
				payload: z.ZodObject<
					{
						text: z.ZodString;
						images: z.ZodOptional<
							z.ZodArray<
								z.ZodObject<
									{
										attachmentId: z.ZodString;
										mediaType: z.ZodEnum<{
											"image/png": "image/png";
											"image/jpeg": "image/jpeg";
											"image/webp": "image/webp";
											"image/gif": "image/gif";
										}>;
										width: z.ZodNumber;
										height: z.ZodNumber;
										bytes: z.ZodNumber;
										sourceUrl: z.ZodOptional<z.ZodString>;
									},
									z.core.$strip
								>
							>
						>;
						replacesInputSeq: z.ZodOptional<z.ZodNumber>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"llm.request">;
				payload: z.ZodObject<
					{
						endpoint: z.ZodString;
						model: z.ZodString;
						provider: z.ZodOptional<z.ZodString>;
						reasoningEffort: z.ZodOptional<
							z.ZodEnum<{
								off: "off";
								minimal: "minimal";
								low: "low";
								medium: "medium";
								high: "high";
								xhigh: "xhigh";
								max: "max";
							}>
						>;
						messageCount: z.ZodNumber;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"llm.response">;
				payload: z.ZodObject<
					{
						text: z.ZodString;
						reasoning: z.ZodOptional<z.ZodString>;
						toolCalls: z.ZodArray<z.ZodUnknown>;
						consumedTaskIds: z.ZodOptional<z.ZodArray<z.ZodString>>;
						usage: z.ZodObject<
							{
								inputTokens: z.ZodNumber;
								outputTokens: z.ZodNumber;
								cacheReadTokens: z.ZodOptional<z.ZodNumber>;
								cacheWriteTokens: z.ZodOptional<z.ZodNumber>;
							},
							z.core.$strip
						>;
						stopReason: z.ZodString;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"tool.call">;
				payload: z.ZodObject<
					{
						tool: z.ZodString;
						args: z.ZodUnknown;
						toolCallId: z.ZodString;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"tool.result">;
				payload: z.ZodObject<
					{
						tool: z.ZodString;
						result: z.ZodString;
						isError: z.ZodBoolean;
						toolCallId: z.ZodString;
						elapsedMs: z.ZodOptional<z.ZodNumber>;
						spillPath: z.ZodOptional<z.ZodString>;
						truncated: z.ZodOptional<z.ZodBoolean>;
						images: z.ZodOptional<
							z.ZodArray<
								z.ZodObject<
									{
										attachmentId: z.ZodString;
										mediaType: z.ZodEnum<{
											"image/png": "image/png";
											"image/jpeg": "image/jpeg";
											"image/webp": "image/webp";
											"image/gif": "image/gif";
										}>;
										width: z.ZodNumber;
										height: z.ZodNumber;
										bytes: z.ZodNumber;
										sourceUrl: z.ZodOptional<z.ZodString>;
									},
									z.core.$strip
								>
							>
						>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"approval.requested">;
				payload: z.ZodObject<
					{
						id: z.ZodString;
						tool: z.ZodString;
						args: z.ZodUnknown;
						reason: z.ZodString;
						risk: z.ZodOptional<
							z.ZodEnum<{
								low: "low";
								medium: "medium";
								high: "high";
							}>
						>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"approval.granted">;
				payload: z.ZodObject<
					{
						id: z.ZodOptional<z.ZodString>;
						tool: z.ZodString;
						automatic: z.ZodOptional<z.ZodBoolean>;
						sessionApproved: z.ZodOptional<z.ZodBoolean>;
						reviewed: z.ZodOptional<z.ZodBoolean>;
						risk: z.ZodOptional<
							z.ZodEnum<{
								low: "low";
								medium: "medium";
								high: "high";
							}>
						>;
						decisionMs: z.ZodNumber;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"approval.denied">;
				payload: z.ZodObject<
					{
						id: z.ZodString;
						tool: z.ZodString;
						risk: z.ZodOptional<
							z.ZodEnum<{
								low: "low";
								medium: "medium";
								high: "high";
							}>
						>;
						decisionMs: z.ZodNumber;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"approval.reviewed">;
				payload: z.ZodObject<
					{
						tool: z.ZodString;
						risk: z.ZodEnum<{
							low: "low";
							medium: "medium";
							high: "high";
						}>;
						decision: z.ZodEnum<{
							error: "error";
							allow: "allow";
							deny: "deny";
						}>;
						reason: z.ZodString;
						model: z.ZodOptional<z.ZodString>;
						latencyMs: z.ZodOptional<z.ZodNumber>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"question.asked">;
				payload: z.ZodObject<
					{
						id: z.ZodString;
						toolCallId: z.ZodString;
						questions: z.ZodArray<
							z.ZodObject<
								{
									header: z.ZodString;
									question: z.ZodString;
									options: z.ZodArray<
										z.ZodObject<
											{
												label: z.ZodString;
												description: z.ZodOptional<z.ZodString>;
											},
											z.core.$strip
										>
									>;
									multiSelect: z.ZodBoolean;
								},
								z.core.$strip
							>
						>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"question.answered">;
				payload: z.ZodObject<
					{
						id: z.ZodString;
						outcome: z.ZodEnum<{
							answered: "answered";
							declined: "declined";
							timeout: "timeout";
							no_ui: "no_ui";
						}>;
						answers: z.ZodArray<
							z.ZodObject<
								{
									question: z.ZodString;
									selected: z.ZodArray<z.ZodString>;
									custom: z.ZodOptional<z.ZodString>;
								},
								z.core.$strip
							>
						>;
						durationMs: z.ZodNumber;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"plan.approved">;
				payload: z.ZodObject<
					{
						toolCallId: z.ZodString;
						path: z.ZodString;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"file.changed">;
				payload: z.ZodObject<
					{
						path: z.ZodString;
						op: z.ZodEnum<{
							create: "create";
							modify: "modify";
							delete: "delete";
						}>;
						before: z.ZodNullable<z.ZodString>;
						after: z.ZodNullable<z.ZodString>;
						snapshotId: z.ZodString;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"rollback.done">;
				payload: z.ZodObject<
					{
						scope: z.ZodEnum<{
							step: "step";
							task: "task";
							checkpoint: "checkpoint";
						}>;
						files: z.ZodArray<z.ZodString>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"breakpoint.paused">;
				payload: z.ZodObject<
					{
						reason: z.ZodEnum<{
							user: "user";
							"circuit-break": "circuit-break";
							"turn-limit": "turn-limit";
						}>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"breakpoint.resumed">;
				payload: z.ZodObject<
					{
						reason: z.ZodEnum<{
							user: "user";
							"circuit-break": "circuit-break";
							"turn-limit": "turn-limit";
						}>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"run.aborted">;
				payload: z.ZodObject<
					{
						reason: z.ZodOptional<
							z.ZodEnum<{
								user: "user";
								session: "session";
								external: "external";
							}>
						>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"compaction.start">;
				payload: z.ZodObject<
					{
						messageCount: z.ZodNumber;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"compaction.done">;
				payload: z.ZodObject<
					{
						fromSeq: z.ZodNumber;
						toSeq: z.ZodNumber;
						summaryChars: z.ZodNumber;
						compactedTokens: z.ZodOptional<z.ZodNumber>;
						summary: z.ZodString;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"subagent.started">;
				payload: z.ZodObject<
					{
						toolCallId: z.ZodString;
						task: z.ZodString;
						taskId: z.ZodOptional<z.ZodString>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"subagent.finished">;
				payload: z.ZodObject<
					{
						toolCallId: z.ZodString;
						steps: z.ZodNumber;
						totalTokens: z.ZodNumber;
						durationMs: z.ZodNumber;
						ok: z.ZodBoolean;
						paused: z.ZodBoolean;
						preview: z.ZodString;
						taskId: z.ZodOptional<z.ZodString>;
						status: z.ZodOptional<
							z.ZodEnum<{
								error: "error";
								exited: "exited";
								stopped: "stopped";
							}>
						>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"background-task.started">;
				payload: z.ZodObject<
					{
						taskId: z.ZodString;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"background-task.finished">;
				payload: z.ZodObject<
					{
						taskId: z.ZodString;
						status: z.ZodEnum<{
							timeout: "timeout";
							exited: "exited";
							stopped: "stopped";
						}>;
						exitCode: z.ZodNumber;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"limit.blocked">;
				payload: z.ZodObject<
					{
						rule: z.ZodOptional<
							z.ZodEnum<{
								denylist: "denylist";
								"rate-limit": "rate-limit";
							}>
						>;
						kind: z.ZodOptional<z.ZodString>;
						message: z.ZodOptional<z.ZodString>;
						command: z.ZodOptional<z.ZodString>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
		z.ZodObject<
			{
				seq: z.ZodNumber;
				ts: z.ZodString;
				corr: z.ZodOptional<z.ZodString>;
				type: z.ZodLiteral<"error">;
				payload: z.ZodObject<
					{
						kind: z.ZodString;
						message: z.ZodString;
						recoverable: z.ZodBoolean;
						status: z.ZodOptional<z.ZodNumber>;
						errorType: z.ZodOptional<z.ZodString>;
					},
					z.core.$strip
				>;
			},
			z.core.$strip
		>,
	],
	"type"
>;
export declare const EVENT_TYPES: readonly [
	"session.created",
	"mode.switched",
	"message.feedback",
	"model.changed",
	"session.renamed",
	"session.archived",
	"user.input",
	"llm.request",
	"llm.response",
	"tool.call",
	"tool.result",
	"approval.requested",
	"approval.granted",
	"approval.denied",
	"approval.reviewed",
	"question.asked",
	"question.answered",
	"plan.approved",
	"file.changed",
	"rollback.done",
	"breakpoint.paused",
	"breakpoint.resumed",
	"run.aborted",
	"compaction.start",
	"compaction.done",
	"subagent.started",
	"subagent.finished",
	"background-task.started",
	"background-task.finished",
	"limit.blocked",
	"error",
];
export type EventRecord = z.infer<typeof EventSchema>;
export type EventType = EventRecord["type"];
export type NewEvent = {
	[Type in EventType]: Omit<
		Extract<
			EventRecord,
			{
				type: Type;
			}
		>,
		"seq" | "ts"
	> & {
		ts?: string;
	};
}[EventType];
/**
 * 校验并解析从事件文件读取的外部 JSON。
 * @param value 待解析的 JSON 值。
 * @returns 通过 schema 校验的事件记录。
 * @throws 当事件类型、payload 或元数据无效时抛出 ZodError。
 */
export declare function parseEvent(value: unknown): EventRecord;
export {};
