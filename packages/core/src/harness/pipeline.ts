import { randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import micromatch from "micromatch";

import type { UserInputImage } from "../events/schema.ts";
import { storeToolImages } from "../tools/tool-images.ts";
import { DEFAULT_SPILL_THRESHOLD, OutputCollector, SPILL_READBACK_MAX_BYTES } from "../tools/output-collector.ts";
import { splitCommandSegments, tokenizeCommandSegment } from "./command-text.ts";
import { approvalScope } from "./approval-scope.ts";
import { createPolicy } from "./policy.ts";
import {
	isInsideSpillDirectory,
	qualifyWorkspacePath,
	resolveSandboxPath,
	unqualifyWorkspacePath,
} from "./path-sandbox.ts";
import { assessCommandRisk, FILE_TOOL_RISK, isAutoApproved, type RiskAssessment } from "./risk.ts";
import type {
	ApprovalDecision,
	ApprovalRequest,
	Mode,
	PipelineOptions,
	PipelineResult,
	ReviewVerdict,
	ToolDefinition,
	ToolResult,
} from "./types.ts";
import { isMissingPath, isNotFound } from "../fs-error.ts";

export interface RollbackPlan {
	readonly files: readonly string[];
	readonly restored: number;
	readonly removed: number;
}

const DENYLIST = [
	"rm -rf /",
	"rm -rf /*",
	"mkfs*",
	// "format *" 带空格：拦截磁盘格式化（format C:），但不误伤 PowerShell 的
	// Format-List / Format-Table 输出管道（真实测试复现的误伤，见 §7.4）
	"format *",
	"dd if=* of=/dev/*",
	"reg delete *",
	"shutdown*",
	":(){:|:&};:*",
] as const;

interface SnapshotTarget {
	readonly absolutePath: string;
	readonly relativePath: string;
	readonly before: string | null;
}

/** 所有工具调用唯一入口，按固定次序完成校验、授权、快照、执行与审计。 */
export class ToolPipeline {
	readonly #options: PipelineOptions;
	readonly #tools: ReadonlyMap<string, ToolDefinition>;
	readonly #now: () => number;
	#mode: Mode;
	#approval: "ask" | "auto" | "yolo";
	/**
	 * 用户以 `allow-session` 放行过的作用域（见 approval-scope.ts）。
	 *
	 * 由调用方注入而不是管线自建：管线每轮对话都会新建，自建集合会让「本会话」在下一轮
	 * 就失忆，用户批准过的命令前缀又要重问一遍。
	 */
	readonly #sessionApproved: Set<string>;

	constructor(options: PipelineOptions) {
		this.#options = options;
		this.#tools = new Map(options.tools.map((tool) => [tool.name, tool]));
		this.#sessionApproved = options.sessionApproved ?? new Set();
		this.#now = options.monotonicNow ?? (() => performance.now());
		this.#mode = options.mode;
		this.#approval = options.approval;
	}

	/** 为后续调用替换策略配置；已经通过审批或正在执行的调用不变更。 */
	setPolicy(mode: Mode, approval: "ask" | "auto" | "yolo"): void {
		this.#mode = mode;
		this.#approval = approval;
	}

	/** 运行已注册工具；调用、结果与管控事件统一追加到会话事件流。 */
	async run(
		name: string,
		rawArgs: unknown,
		corr: string,
		signal?: AbortSignal,
		toolCallId?: string,
	): Promise<PipelineResult> {
		const { events, sessionId, projectRoot } = this.#options;
		const roots = this.#options.roots ?? [projectRoot];
		const tool = this.#tools.get(name);
		// 管线保证每个工具调用都有调用 ID：调用方没给就现场生成，事件流里不再出现无 ID 的记录
		const callId = toolCallId ?? randomUUID();
		const callEvent = await events.append({
			type: "tool.call",
			corr,
			payload: { tool: name, args: redactArguments(rawArgs), toolCallId: callId },
		});

		if (!tool) return this.#failure(name, "tool-not-found", `Unknown tool: ${name}`, corr, "error", {}, callId);
		if (signal?.aborted) return this.#failure(name, "aborted", "Tool call was cancelled", corr, "error", {}, callId);
		const parsed = tool.schema.safeParse(rawArgs);
		if (!parsed.success)
			return this.#failure(name, "invalid-arguments", parsed.error.message, corr, "error", {}, callId);
		const args: unknown = parsed.data;
		if (this.#options.hooks) {
			const outcome = await this.#options.hooks.run(
				"PreToolUse",
				{
					event: "PreToolUse",
					sessionId,
					projectRoot,
					cwd: projectRoot,
					timestamp: new Date().toISOString(),
					tool: name,
					toolInput: args,
				},
				signal,
			);
			if (outcome.denied)
				return this.#failure(
					name,
					"hook",
					outcome.reason ?? `Tool ${name} blocked by hook`,
					corr,
					"limit.blocked",
					{ kind: "hook", message: outcome.reason ?? `Tool ${name} blocked by hook` },
					callId,
				);
		}
		const resolvedPaths: string[] = [];
		let resolving = "";
		try {
			for (const path of tool.paths?.(args) ?? []) {
				resolving = path;
				resolvedPaths.push(
					await resolveSandboxPath(roots, path, {
						allowMissingLeaf: tool.resource === "write",
						// spill 豁免只给只读工具（ADR-9）：模型按结果里的路径回读超限输出的全文
						...(tool.resource === "read" && this.#options.spillDirectory
							? { spillDirectory: this.#options.spillDirectory }
							: {}),
					}),
				);
			}
		} catch (error) {
			// 原始 ENOENT 带着 realpath 与绝对路径，模型很难直接看出是哪个参数错了
			const message = isNotFound(error) ? `Path does not exist: ${resolving || "(unknown path)"}` : errorText(error);
			return this.#failure(name, isNotFound(error) ? "not-found" : "sandbox", message, corr, "error", {}, callId);
		}

		const executedArgs = tool.applyResolvedPaths ? tool.applyResolvedPaths(args, resolvedPaths) : args;
		const command = tool.command?.(args);
		const policy = createPolicy(this.#mode, this.#options.plan ?? false);
		// 工具可声明固定风险（MCP 工具无法从命令文本分级）；缺省按命令文本或文件写入推断
		const risk = tool.risk ?? (command === undefined ? FILE_TOOL_RISK : assessCommandRisk(command));
		// denylist 三档一律硬拦截：档位只放弃「问」，不放弃「拦」。审批档位不能把已知的
		// 破坏性命令变成可执行——这与 Claude Code 的 bypass 断路器、Gemini CLI 的 deny 规则一致。
		if (command !== undefined && isDeniedCommand(command)) {
			return this.#failure(
				name,
				"denylist",
				"Command blocked by built-in denylist",
				corr,
				"limit.blocked",
				{
					rule: "denylist",
					...(name === "background_start" || name === "background_send" ? {} : { command: redactCommand(command) }),
				},
				callId,
			);
		}

		const access = policy.access[tool.resource];
		if (access === "deny")
			return this.#failure(
				name,
				"policy",
				`Tool ${name} is not allowed in ${policy.id} mode`,
				corr,
				"error",
				{},
				callId,
			);
		const approvalResult = await this.#approveIfRequired(tool, args, access, risk, command, corr, signal);
		if (!approvalResult.approved)
			return this.#failure(name, "approval", approvalResult.message, corr, "error", {}, callId);

		let snapshots: SnapshotTarget[] = [];
		if (resolvedPaths.length > 0 && tool.resource === "write" && policy.snapshot) {
			try {
				snapshots = await this.#snapshotBefore(resolvedPaths);
				await this.#options.snapshots.appendRecord(sessionId, {
					id: approvalResult.snapshotId,
					phase: "before",
					seq: callEvent.seq,
					files: snapshots.map((snapshot) => ({
						path: snapshot.relativePath,
						op: snapshot.before === null ? "create" : "modify",
						before: snapshot.before,
						after: null,
					})),
				});
			} catch (error) {
				return this.#failure(name, "snapshot", errorText(error), corr, "error", {}, callId);
			}
		}

		const startedAt = this.#now();
		const spillDirectory = this.#options.spillDirectory ?? join(tmpdir(), "moros-spill");
		// 回读豁免：读的是已落盘的结果时不再二次落盘。否则「超限落盘 → 读回 → 读回又超限 →
		// 又落盘」会层层套娃，一份网页要五六轮才读得到正文（真实会话复现，ADR-9 续）。
		const readingSpill = resolvedPaths.some((path) => isInsideSpillDirectory(spillDirectory, path));
		const transientOutput = name === "background_logs";
		const collector = new OutputCollector({
			threshold: readingSpill || transientOutput ? 0 : (this.#options.spillThreshold ?? DEFAULT_SPILL_THRESHOLD),
			...(readingSpill ? { maxBytes: SPILL_READBACK_MAX_BYTES } : {}),
			directory: spillDirectory,
			name: `${callEvent.seq}-${name}`,
		});
		let streamedOutput = false;
		let result: ToolResult;
		let storedImages: readonly UserInputImage[] = [];
		// 提问卡需要落盘：把宿主回调包一层，记录 question.asked / question.answered，
		// 对话流才能把 ask_user 工具行还原成可回看的回答卡。
		const requestUserInput = this.#options.requestUserInput;
		try {
			result = await tool.execute(executedArgs, {
				toolCallId: callId,
				sessionId,
				projectRoot,
				roots,
				policy,
				...(signal ? { signal } : {}),
				writeOutput: async (chunk) => {
					streamedOutput = true;
					this.#options.onToolOutput?.(callId, chunk);
					await collector.write(chunk);
				},
				...(requestUserInput
					? {
							requestUserInput: async (request, requestSessionId, requestSignal) => {
								const askedAt = this.#now();
								await this.#options.events.append({
									type: "question.asked",
									corr,
									payload: {
										id: request.id,
										toolCallId: request.toolCallId,
										questions: request.questions.map((question) => ({
											header: question.header,
											question: question.question,
											options: question.options.map((option) => ({
												label: option.label,
												...(option.description === undefined ? {} : { description: option.description }),
											})),
											multiSelect: question.multiSelect,
										})),
									},
								});
								const answer = await requestUserInput(request, requestSessionId, requestSignal);
								await this.#options.events.append({
									type: "question.answered",
									corr,
									payload: {
										id: answer.id,
										outcome: answer.outcome,
										answers: answer.answers.map((entry) => ({
											question: entry.question,
											selected: [...entry.selected],
											...(entry.custom === undefined ? {} : { custom: entry.custom }),
										})),
										durationMs: Math.max(0, this.#now() - askedAt),
									},
								});
								return answer;
							},
						}
					: {}),
			});
		} catch (error) {
			result = { content: errorText(error), isError: true };
		}
		if (this.#options.hooks) {
			await this.#options.hooks
				.run(
					"PostToolUse",
					{
						event: "PostToolUse",
						sessionId,
						projectRoot,
						cwd: projectRoot,
						timestamp: new Date().toISOString(),
						tool: name,
						toolInput: args,
						toolResult: result.content,
						...(result.isError ? { isError: true } : {}),
					},
					signal,
				)
				.catch(() => undefined);
		}

		try {
			if (result.content) {
				if (!streamedOutput) await collector.write(result.content);
				else await collector.write(`\n${result.content}`);
			}
			storedImages = await storeToolImages(result.images ?? [], this.#options);
			const collected = await collector.finish();
			if (snapshots.length > 0)
				await this.#recordSnapshotAfter(
					snapshots,
					result.changedPaths ?? [],
					sessionId,
					corr,
					approvalResult.snapshotId,
				);
			const failed = result.isError ?? false;
			const elapsedMs = Math.max(0, this.#now() - startedAt);
			await events.append({
				type: "tool.result",
				corr,
				// spillPath 是结构化通道：审计与界面不必从结果文本里反解路径（§8.8）
				payload: {
					tool: name,
					result: collected.text,
					isError: failed,
					elapsedMs,
					toolCallId: callId,
					...(collected.spillPath === undefined ? {} : { spillPath: collected.spillPath }),
					...(collected.truncated ? { truncated: true } : {}),
					...(storedImages.length > 0 ? { images: [...storedImages] } : {}),
				},
			});
			return { ...result, content: collected.text, storedImages };
		} catch (error) {
			const collected = await collector.finish().catch(() => undefined);
			return this.#failure(
				name,
				"tool-finalization",
				errorText(error),
				corr,
				"error",
				collected?.spillPath ? { spillPath: collected.spillPath } : {},
				callId,
			);
		}
	}

	/** 回滚最近一次文件变更，并追加反向快照以支持再次回滚。 */
	async rollbackStep(options: { readonly dryRun?: boolean } = {}): Promise<RollbackPlan> {
		const records = await this.#options.snapshots.readRecords(this.#options.sessionId);
		const record = [...records].reverse().find((entry) => entry.phase !== "before");
		if (!record) return { files: [], restored: 0, removed: 0 };
		return await this.#rollback(
			record.files.map((file) => ({ path: file.path, target: file.before, current: file.after })),
			"step",
			options,
		);
	}

	/**
	 * 恢复到指定快照记录（checkpoint）：把该记录里文件的 before 状态写回。
	 * @param id 快照记录 id。
	 * @returns 恢复与删除的文件数。
	 * @throws 记录不存在时抛出错误。
	 */
	async restoreCheckpoint(
		id: string,
		options: { readonly dryRun?: boolean } = {},
	): Promise<{ restored: number; removed: number }> {
		const records = await this.#options.snapshots.readRecords(this.#options.sessionId);
		const record = records.find((entry) => entry.id === id);
		if (!record) throw new Error(`Checkpoint ${id} does not exist`);
		const plan = await this.#rollback(
			record.files.map((file) => ({ path: file.path, target: file.before, current: file.after })),
			"checkpoint",
			options,
		);
		return { restored: plan.restored, removed: plan.removed };
	}

	/** 按首次快照状态恢复本会话全部已改文件。 */
	async rollbackTask(options: { readonly dryRun?: boolean } = {}): Promise<RollbackPlan> {
		const records = await this.#options.snapshots.readRecords(this.#options.sessionId);
		const initial = new Map<string, { target: string | null; current: string | null }>();
		for (const record of records) {
			if (record.phase !== "before") continue;
			for (const file of record.files) {
				if (!initial.has(file.path)) initial.set(file.path, { target: file.before, current: null });
			}
		}
		return await this.#rollback(
			[...initial].map(([path, value]) => ({ path, ...value })),
			"task",
			options,
		);
	}

	/**
	 * 审批闸门：按档位与命令风险决定放行、静默放行还是挂卡等人。
	 *
	 * - yolo：不问就放，但 denylist 已在前面硬拦；
	 * - auto：low/medium 按规则静默放行；high 先交模型审查，审查通过才放行，
	 *   审查拒绝或不可用（error）都退回人工——审查只减少打扰，不替代人；
	 * - ask：一律挂卡，风险等级随卡片展示，供使用者判断该不该点同意。
	 */
	async #approveIfRequired(
		tool: ToolDefinition,
		args: unknown,
		access: "allow" | "approve" | "deny",
		risk: RiskAssessment,
		command: string | undefined,
		corr: string,
		signal?: AbortSignal,
	): Promise<{ approved: boolean; message: string; snapshotId: string }> {
		const id = randomUUID();
		if (access !== "approve") return { approved: access === "allow", message: "Tool access denied", snapshotId: id };
		if (this.#approval === "yolo") return { approved: true, message: "", snapshotId: id };
		if (this.#approval === "auto" && isAutoApproved(risk.level)) {
			await this.#options.events.append({
				type: "approval.granted",
				corr,
				payload: { id, tool: tool.name, automatic: true, risk: risk.level, decisionMs: 0 },
			});
			return { approved: true, message: "", snapshotId: id };
		}
		let reviewNote: string | undefined;
		const reviewCommand = this.#options.reviewCommand;
		if (this.#approval === "auto" && reviewCommand !== undefined) {
			const verdict = await this.#review(reviewCommand, tool.name, command, args, risk, corr, signal);
			if (verdict.decision === "allow") {
				await this.#options.events.append({
					type: "approval.granted",
					corr,
					payload: { id, tool: tool.name, automatic: true, reviewed: true, risk: risk.level, decisionMs: 0 },
				});
				return { approved: true, message: "", snapshotId: id };
			}
			// 审查拒绝或不可用：把理由带给人工，让人带着审查意见再判断一次
			reviewNote = verdict.reason;
		}
		// 作用域 = 工具 + 命令前缀（shell）或工具名（其余），见 approval-scope.ts
		const scopeKey = approvalScope(tool.name, args).key;
		if (this.#sessionApproved.has(scopeKey)) {
			await this.#options.events.append({
				type: "approval.granted",
				corr,
				payload: { id, tool: tool.name, automatic: true, sessionApproved: true, risk: risk.level, decisionMs: 0 },
			});
			return { approved: true, message: "", snapshotId: id };
		}
		const request: ApprovalRequest = {
			id,
			tool: tool.name,
			args: redactArguments(args),
			reason:
				reviewNote === undefined
					? `Tool requires approval: ${tool.name} (${risk.level} risk · ${risk.rule})`
					: `Tool requires approval: ${tool.name} (${risk.level} risk · ${risk.rule}); reviewer: ${reviewNote}`,
			risk: risk.level,
		};
		await this.#options.events.append({ type: "approval.requested", corr, payload: request });
		const startedAt = this.#now();
		const decision = await requestApprovalWithTimeout(
			this.#options.requestApproval,
			this.#options.sessionId,
			request,
			signal,
		);
		const sessionApproved = decision === "allow-session";
		if (sessionApproved) this.#sessionApproved.add(scopeKey);
		const approved = sessionApproved || decision === "allow";
		const decisionMs = Math.max(0, this.#now() - startedAt);
		await this.#options.events.append({
			type: approved ? "approval.granted" : "approval.denied",
			corr,
			payload: {
				id,
				tool: tool.name,
				decisionMs,
				risk: risk.level,
				...(sessionApproved ? { sessionApproved: true } : {}),
			},
		});
		return { approved, message: `Approval denied for ${tool.name}`, snapshotId: id };
	}

	/** 送审并把结论写进事件流；审查者抛错时按 error 收尾，调用方据此退回人工。 */
	async #review(
		reviewCommand: NonNullable<PipelineOptions["reviewCommand"]>,
		tool: string,
		command: string | undefined,
		args: unknown,
		risk: RiskAssessment,
		corr: string,
		signal?: AbortSignal,
	): Promise<ReviewVerdict> {
		const startedAt = this.#now();
		let verdict: ReviewVerdict;
		try {
			verdict = await reviewCommand({ tool, command: command ?? "", risk, args }, signal);
		} catch (error) {
			verdict = { decision: "error", reason: error instanceof Error ? error.message : "Review failed" };
		}
		await this.#options.events.append({
			type: "approval.reviewed",
			corr,
			payload: {
				tool,
				risk: risk.level,
				decision: verdict.decision,
				reason: verdict.reason,
				latencyMs: Math.max(0, this.#now() - startedAt),
				...(verdict.model === undefined ? {} : { model: verdict.model }),
			},
		});
		return verdict;
	}

	async #snapshotBefore(paths: readonly string[]): Promise<SnapshotTarget[]> {
		const snapshots: SnapshotTarget[] = [];
		for (const absolutePath of paths) {
			const relativePath = qualifyWorkspacePath(this.#options.roots ?? [this.#options.projectRoot], absolutePath);
			try {
				const before = await this.#options.snapshots.put(await readFile(absolutePath));
				snapshots.push({ absolutePath, relativePath, before });
			} catch (error) {
				if (!isMissingPath(error)) throw error;
				snapshots.push({ absolutePath, relativePath, before: null });
			}
		}
		return snapshots;
	}

	async #recordSnapshotAfter(
		snapshots: readonly SnapshotTarget[],
		changedPaths: readonly string[],
		sessionId: string,
		corr: string,
		snapshotId: string,
	): Promise<void> {
		const allowedPaths = new Map(snapshots.map((snapshot) => [snapshot.absolutePath, snapshot]));
		const changed: Array<{ snapshot: SnapshotTarget; after: string | null }> = [];
		for (const changedPath of changedPaths) {
			const absolutePath = await resolveSandboxPath(this.#options.roots ?? [this.#options.projectRoot], changedPath, {
				allowMissingLeaf: true,
			});
			const snapshot = allowedPaths.get(absolutePath);
			if (!snapshot) throw new Error("A write tool reported a path that was not snapshotted before execution");
			let after: string | null = null;
			try {
				after = await this.#options.snapshots.put(await readFile(absolutePath));
			} catch (error) {
				if (!isMissingPath(error)) throw error;
			}
			if (after === snapshot.before) continue;
			changed.push({ snapshot, after });
		}

		const files: Array<{
			path: string;
			op: "create" | "modify" | "delete";
			before: string | null;
			after: string | null;
		}> = [];
		for (const { snapshot, after } of changed) {
			const op: "create" | "modify" | "delete" =
				snapshot.before === null ? "create" : after === null ? "delete" : "modify";
			files.push({ path: snapshot.relativePath, op, before: snapshot.before, after });
			await this.#options.events.append({
				type: "file.changed",
				corr,
				payload: { path: snapshot.relativePath, op, before: snapshot.before, after, snapshotId },
			});
		}
		if (files.length > 0) {
			await this.#options.snapshots.appendRecord(sessionId, {
				id: snapshotId,
				phase: "after",
				seq: this.#options.events.lastSeq,
				files,
			});
		}
	}

	async #rollback(
		entries: readonly { path: string; target: string | null; current: string | null }[],
		scope: "step" | "task" | "checkpoint",
		options: { readonly dryRun?: boolean } = {},
	): Promise<RollbackPlan> {
		const roots = this.#options.roots ?? [this.#options.projectRoot];
		const prepared: Array<{
			entry: { path: string; target: string | null; current: string | null };
			path: string;
			temporary?: string;
			current: string | null;
		}> = [];
		const conflicts: string[] = [];
		// 预检：快照对象全部可读、当前内容未偏离记录，且所有临时文件写完后才落盘。
		for (const entry of entries) {
			const target = entry.target === null ? null : await this.#options.snapshots.get(entry.target);
			const path = await resolveSandboxPath(roots, unqualifyWorkspacePath(roots, entry.path), {
				allowMissingLeaf: true,
			});
			let current: string | null = null;
			try {
				current = await this.#options.snapshots.put(await readFile(path));
			} catch (error) {
				if (!isMissingPath(error)) throw error;
			}
			if (current !== entry.current) conflicts.push(entry.path);
			prepared.push({
				entry,
				path,
				current,
				...(target === null ? {} : { temporary: await this.#stageRollback(path, target) }),
			});
		}
		if (conflicts.length > 0) throw new Error(`Rollback conflicts: ${conflicts.join(", ")}`);
		const plan: RollbackPlan = {
			files: entries.map((entry) => entry.path),
			restored: entries.filter((entry) => entry.target !== null).length,
			removed: entries.filter((entry) => entry.target === null).length,
		};
		if (options.dryRun) {
			await Promise.all(prepared.map((item) => (item.temporary ? rm(item.temporary, { force: true }) : undefined)));
			return plan;
		}

		const inverseFiles: Array<{
			path: string;
			op: "create" | "modify" | "delete";
			before: string | null;
			after: string | null;
		}> = [];
		const rollbackSnapshotId = randomUUID();
		try {
			for (const item of prepared) {
				if (item.entry.target === null) await rm(item.path, { force: true });
				else if (item.temporary) await rename(item.temporary, item.path);
				const op = item.current === null ? "create" : item.entry.target === null ? "delete" : "modify";
				inverseFiles.push({ path: item.entry.path, op, before: item.current, after: item.entry.target });
				await this.#options.events.append({
					type: "file.changed",
					payload: {
						path: item.entry.path,
						op,
						before: item.current,
						after: item.entry.target,
						snapshotId: rollbackSnapshotId,
					},
				});
			}
		} catch (error) {
			await Promise.all(prepared.map((item) => (item.temporary ? rm(item.temporary, { force: true }) : undefined)));
			throw error;
		}
		if (inverseFiles.length > 0) {
			await this.#options.snapshots.appendRecord(this.#options.sessionId, {
				id: rollbackSnapshotId,
				phase: "rollback",
				seq: this.#options.events.lastSeq,
				files: inverseFiles,
			});
		}
		await this.#options.events.append({
			type: "rollback.done",
			payload: { scope, files: [...plan.files] },
		});
		return plan;
	}

	async #stageRollback(path: string, target: Buffer): Promise<string> {
		await mkdir(dirname(path), { recursive: true });
		const temporary = `${path}.${randomUUID()}.rollback`;
		await writeFile(temporary, target, { flag: "wx" });
		return temporary;
	}

	async #failure(
		tool: string,
		kind: string,
		message: string,
		corr: string,
		eventType: "error" | "limit.blocked" = "error",
		summary: Record<string, unknown> = {},
		toolCallId: string,
	): Promise<ToolResult> {
		if (eventType === "limit.blocked") {
			await this.#options.events.append({
				type: "limit.blocked",
				corr,
				payload: {
					rule: kind === "denylist" ? "denylist" : "rate-limit",
					kind,
					message,
					command: typeof summary.command === "string" ? summary.command : undefined,
				},
			});
		}
		// 只发 tool.result(isError)：前端工具行已展示失败原因，再发 error 事件会让同一条
		// 错误在对话流里重复出现一次。error 事件留给非工具级错误（如压缩失败）。
		await this.#options.events.append({
			type: "tool.result",
			corr,
			payload: { tool, result: message, isError: true, elapsedMs: 0, toolCallId },
		});
		return { content: message, isError: true };
	}
}

async function requestApprovalWithTimeout(
	requestApproval: PipelineOptions["requestApproval"],
	sessionId: string,
	request: ApprovalRequest,
	signal?: AbortSignal,
): Promise<ApprovalDecision> {
	if (!requestApproval) return "deny";
	if (signal?.aborted) return "deny";
	return new Promise((resolve) => {
		let settled = false;
		const finish = (approved: ApprovalDecision) => {
			if (settled) return;
			settled = true;
			clearTimeout(timeout);
			signal?.removeEventListener("abort", abort);
			resolve(approved);
		};
		const abort = () => finish("deny");
		const timeout = setTimeout(() => finish("deny"), 120_000);
		signal?.addEventListener("abort", abort, { once: true });
		// 检查与注册之间若刚好中止，abort 事件已经派发过，补一次判定避免挂到超时。
		if (signal?.aborted) {
			finish("deny");
			return;
		}
		requestApproval(request, sessionId, signal).then(finish, () => finish("deny"));
	});
}

/** denylist 模式先切成 token；匹配时按 token 序列比较，避免把路径分隔符当空格。 */
const DENYLIST_TOKENS = DENYLIST.map((pattern) => tokenizeCommandSegment(pattern).map((token) => token.toLowerCase()));
/** 打印类命令后面提到的危险写法只是文本，不是要执行的命令。 */
const PRINT_COMMANDS = new Set(["echo", "printf"]);

function isDeniedCommand(command: string): boolean {
	// 先按 shell 语义切段并去壳：引号内的分隔符不切段，引号本身也不参与匹配，
	// 否则 `rm -rf "/"` 这类写法能绕过按原文匹配的 denylist。
	const normalized = command
		.replace(/\\\\[\s\S]/g, " ")
		.replace(/\\\r?\n/g, " ")
		.replace(/#[^\r\n]*/g, " ");
	return splitCommandSegments(normalized).some((segment) =>
		// 引号内的整段参数可能含空格（`bash -c "rm -rf /"`），摊平后再做子序列匹配。
		matchesDenylist(
			tokenizeCommandSegment(segment)
				.flatMap((token) => token.split(/\s+/))
				.filter(Boolean),
		),
	);
}

/**
 * 在 token 序列里找 denylist 模式的连续子序列。
 *
 * 包装前缀（sudo/env/timeout/xargs）、环境变量赋值、解释器的 `-c` 都只是把真正的命令
 * 往后推，摊成 token 后命令本身仍然是连续的；不需要为每种包装器维护开关表。
 */
function matchesDenylist(tokens: readonly string[]): boolean {
	const lower = tokens.map((token) => token.toLowerCase());
	return DENYLIST_TOKENS.some((pattern) => {
		for (let start = 0; start + pattern.length <= lower.length; start += 1) {
			// `echo rm -rf /` 只是打印文本，不是命令；其余位置照常判定。
			if (start > 0 && PRINT_COMMANDS.has(lower[start - 1]!)) continue;
			if (pattern.every((part, index) => tokenMatches(lower[start + index]!, part))) return true;
		}
		return false;
	});
}

function tokenMatches(token: string, pattern: string): boolean {
	return token === pattern || micromatch.isMatch(token, pattern);
}

function redactCommand(command: string): string {
	return command.replace(/(api[_-]?key|token|password)=\S+/gi, "$1=***");
}

function redactArguments(value: unknown, key = ""): unknown {
	if (typeof value === "string") {
		if (/api.?key|secret|token|password/i.test(key)) return "***";
		return redactCommand(value);
	}
	if (Array.isArray(value)) return value.map((item) => redactArguments(item));
	if (!value || typeof value !== "object") return value;
	return Object.fromEntries(
		Object.entries(value).map(([childKey, child]) => [childKey, redactArguments(child, childKey)]),
	);
}

function errorText(error: unknown): string {
	return error instanceof Error ? error.message : "Tool execution failed";
}
