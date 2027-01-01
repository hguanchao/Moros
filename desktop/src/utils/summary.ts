import type { EventRecord } from "@moros/core";
import type { PlanPreviewInput, TraceStep, TraceTurn } from "../shared/contract.ts";
import type { WorkbenchResourceKind } from "./workbench.ts";
import { asRecord } from "./guards.ts";

export type SummarySectionKind = "plan" | "changes" | "artifacts" | "files" | "sources" | "trace";
export type SummaryDetailMode = "all" | "single";

export interface SummaryDetailRequest {
	readonly section: SummarySectionKind;
	readonly mode: SummaryDetailMode;
	readonly target?: string;
	readonly nonce: number;
}

export const SUMMARY_SECTION_TO_WORKBENCH: Readonly<Record<SummarySectionKind, WorkbenchResourceKind>> = {
	plan: "plan",
	changes: "changes",
	artifacts: "artifacts",
	files: "files",
	sources: "sources",
	trace: "trace",
};

export interface SummaryPlanStep {
	readonly index: number;
	readonly text: string;
	readonly detail: string;
}

export interface SummaryPlan {
	readonly toolCallId: string;
	readonly seq: number;
	readonly ts: string;
	readonly text: string;
	readonly title: string;
	readonly path?: string;
	readonly ordinal: number;
	readonly steps: readonly SummaryPlanStep[];
}

export interface SummaryChange {
	readonly seq: number;
	readonly path: string;
	readonly op: "create" | "modify" | "delete";
	readonly ts: string;
}

export interface SummaryPathItem {
	readonly path: string;
	readonly seq: number;
}

export interface SummarySource {
	readonly id: string;
	readonly kind: "web" | "image" | "file";
	readonly title: string;
	readonly url?: string;
	readonly detail: string;
}

export interface SummaryTraceStep {
	readonly turn: TraceTurn;
	readonly step: TraceStep;
}

function stringField(record: Record<string, unknown> | undefined, key: string): string | undefined {
	const value = record?.[key];
	return typeof value === "string" && value.trim().length > 0 ? value.trim() : undefined;
}

function stripInlineMarkdown(text: string): string {
	return text
		.replaceAll(/\[([^\]]+)\]\([^)]+\)/g, "$1")
		.replaceAll(/[*_`~]/g, "")
		.trim();
}

function oneLine(text: string, limit = 120): string {
	const line = text.replaceAll(/\s+/g, " ").trim();
	return line.length <= limit ? line : `${line.slice(0, limit - 1)}…`;
}

function planTitle(text: string, ordinal: number): string {
	for (const raw of text.split("\n")) {
		const line = raw.trim();
		if (line.length === 0) continue;
		const heading = /^#{1,6}\s+(.+)$/.exec(line)?.[1];
		return oneLine(stripInlineMarkdown(heading ?? line), 90) || `计划 ${ordinal}`;
	}
	return `计划 ${ordinal}`;
}

function parsePlanSteps(text: string): readonly SummaryPlanStep[] {
	const steps: Array<{ readonly text: string; readonly detail: string[] }> = [];
	let inCodeFence = false;
	for (const raw of text.split("\n")) {
		const line = raw.trim();
		if (line.startsWith("```")) {
			inCodeFence = !inCodeFence;
			continue;
		}
		if (inCodeFence || line.length === 0) continue;
		if (/^#{1,6}\s+/.test(line)) continue;
		const step = /^(?:\d+[.)、]|[-*])\s+(?:\[[ xX]\]\s*)?(.+)$/.exec(line)?.[1];
		if (step !== undefined) {
			steps.push({ text: oneLine(stripInlineMarkdown(step), 140), detail: [] });
			continue;
		}
		const last = steps.at(-1);
		if (last !== undefined) last.detail.push(oneLine(stripInlineMarkdown(line), 180));
	}
	if (steps.length === 0) {
		return text
			.split("\n")
			.map((line) => line.trim())
			.filter((line) => line.length > 0 && !/^#{1,6}\s+/.test(line) && !line.startsWith("```"))
			.slice(0, 6)
			.map((line, index) => ({
				index,
				text: oneLine(stripInlineMarkdown(line), 140),
				detail: "",
			}));
	}
	return steps.map((step, index) => ({
		index,
		text: step.text,
		detail: step.detail.filter((line) => line.length > 0).join(" "),
	}));
}

/** 事件流中的全部计划提交（按提交顺序），并按 tool_call_id 关联批准后的文档路径。 */
export function deriveSummaryPlans(events: readonly EventRecord[]): readonly SummaryPlan[] {
	const approved = new Map<string, string>();
	for (const event of events) {
		if (event.type === "plan.approved") approved.set(event.payload.toolCallId, event.payload.path);
	}
	const plans: SummaryPlan[] = [];
	for (const event of events) {
		if (event.type !== "tool.call" || event.payload.tool !== "plan") continue;
		const args = asRecord(event.payload.args);
		const text = stringField(args, "plan");
		if (text === undefined) continue;
		const ordinal = plans.length + 1;
		const path = approved.get(event.payload.toolCallId);
		plans.push({
			toolCallId: event.payload.toolCallId,
			seq: event.seq,
			ts: event.ts,
			text,
			title: planTitle(text, ordinal),
			...(path === undefined ? {} : { path }),
			ordinal,
			steps: parsePlanSteps(text),
		});
	}
	return plans;
}

export function latestPlanPreviewFromEvents(events: readonly EventRecord[]): PlanPreviewInput | undefined {
	const plan = deriveSummaryPlans(events).at(-1);
	if (plan === undefined) return undefined;
	return { text: plan.text, ...(plan.path === undefined ? {} : { path: plan.path }) };
}

/** 变更：按路径去重保留最近一次 file.changed，最新在前。 */
export function deriveSummaryChanges(events: readonly EventRecord[]): readonly SummaryChange[] {
	const seen = new Set<string>();
	const result: SummaryChange[] = [];
	for (let index = events.length - 1; index >= 0; index -= 1) {
		const event = events[index];
		if (event?.type !== "file.changed") continue;
		if (seen.has(event.payload.path)) continue;
		seen.add(event.payload.path);
		result.push({
			seq: event.seq,
			path: event.payload.path,
			op: event.payload.op,
			ts: event.ts,
		});
	}
	return result;
}

/** 产物：本会话通过文件工具创建的文件，按路径去重保留最新一次，最新在前。 */
export function deriveSummaryArtifacts(events: readonly EventRecord[]): readonly SummaryPathItem[] {
	const seen = new Set<string>();
	const result: SummaryPathItem[] = [];
	for (let index = events.length - 1; index >= 0; index -= 1) {
		const event = events[index];
		if (event?.type !== "file.changed" || event.payload.op !== "create") continue;
		if (seen.has(event.payload.path)) continue;
		seen.add(event.payload.path);
		result.push({ path: event.payload.path, seq: event.seq });
	}
	return result;
}

/** 相关文件：会话中读取、修改、生成的文件以及已批准计划文档，最新在前。 */
export function deriveSummaryFiles(events: readonly EventRecord[]): readonly SummaryPathItem[] {
	const seen = new Set<string>();
	const result: SummaryPathItem[] = [];
	const push = (path: string | undefined, seq: number): void => {
		if (path === undefined || path.length === 0 || seen.has(path)) return;
		seen.add(path);
		result.push({ path, seq });
	};
	for (let index = events.length - 1; index >= 0; index -= 1) {
		const event = events[index];
		if (event === undefined) continue;
		if (event.type === "file.changed" || event.type === "plan.approved") {
			push(event.payload.path, event.seq);
			continue;
		}
		if (event.type !== "tool.call") continue;
		if (!["read", "write", "edit"].includes(event.payload.tool)) continue;
		const args = asRecord(event.payload.args);
		push(stringField(args, "path") ?? stringField(args, "file_path"), event.seq);
	}
	return result;
}

function resultTextByCall(events: readonly EventRecord[]): ReadonlyMap<string, string> {
	const results = new Map<string, string>();
	for (const event of events) {
		if (event.type === "tool.result") results.set(event.payload.toolCallId, event.payload.result);
	}
	return results;
}

function searchSources(toolCallId: string, args: Record<string, unknown> | undefined, result: string): SummarySource[] {
	const query = stringField(args, "query") ?? "";
	const sources: SummarySource[] = [];
	const blocks = result.split(/\n{2,}/);
	for (const block of blocks) {
		const lines = block
			.split("\n")
			.map((line) => line.trim())
			.filter((line) => line.length > 0);
		const urlIndex = lines.findIndex((line) => /^https?:\/\//i.test(line));
		if (urlIndex < 0) continue;
		const url = lines[urlIndex] ?? "";
		const titleLine = (lines[urlIndex - 1] ?? url).replace(/^\d+[.)、]\s*/, "");
		const detail = [...lines.slice(0, Math.max(0, urlIndex - 1)), ...lines.slice(urlIndex + 1)].join(" ");
		sources.push({
			id: `search:${toolCallId}:${sources.length}`,
			kind: "web",
			title: oneLine(stripInlineMarkdown(titleLine), 90) || url,
			url,
			detail: oneLine(detail || (query.length > 0 ? `搜索：${query}` : "网页搜索结果"), 200),
		});
	}
	return sources;
}

function userImageSources(events: readonly EventRecord[]): SummarySource[] {
	const sources: SummarySource[] = [];
	for (const event of events) {
		if (event.type !== "user.input") continue;
		const images = Array.isArray(event.payload.images) ? event.payload.images : [];
		images.forEach((image, index) => {
			const sourceUrl = stringField(asRecord(image), "sourceUrl");
			if (sourceUrl === undefined) return;
			sources.push({
				id: `image:${event.seq}:${index}`,
				kind: "image",
				title: oneLine(sourceUrl, 90),
				url: sourceUrl,
				detail: "用户输入引用的网络图片",
			});
		});
	}
	return sources;
}

/** 来源：网页搜索、网页抓取与用户输入引用的网络图片，按 URL 去重最新在前。 */
export function deriveSummarySources(events: readonly EventRecord[]): readonly SummarySource[] {
	const results = resultTextByCall(events);
	const collected: SummarySource[] = [];
	for (const event of events) {
		if (event.type !== "tool.call") continue;
		const tool = event.payload.tool;
		if (tool !== "web_fetch" && tool !== "web_search") continue;
		const args = asRecord(event.payload.args);
		const result = results.get(event.payload.toolCallId) ?? "";
		if (tool === "web_fetch") {
			const url = stringField(args, "url");
			if (url === undefined) continue;
			collected.push({
				id: `fetch:${event.payload.toolCallId}`,
				kind: "web",
				title: oneLine(url, 90),
				url,
				detail: oneLine(result.replace(/^.*untrusted.*$/gim, "").trim() || "已抓取网页内容", 220),
			});
		} else {
			collected.push(...searchSources(event.payload.toolCallId, args, result));
		}
	}
	collected.push(...userImageSources(events));
	const seen = new Set<string>();
	const latest: SummarySource[] = [];
	for (let index = collected.length - 1; index >= 0; index -= 1) {
		const source = collected[index];
		if (source === undefined) continue;
		const key = source.url ?? source.id;
		if (seen.has(key)) continue;
		seen.add(key);
		latest.push(source);
	}
	return latest;
}

export function makeTraceTarget(turnId: string, stepId: string): string {
	return `${turnId}::${stepId}`;
}

/** 单轮回答里的检索 / 抓取工具调用输入；只需块里的这几个字段，避免依赖时间线模块。 */
export interface SourceToolInput {
	readonly callId: string;
	readonly name: string;
	readonly args: unknown;
	readonly result?: string;
}

/**
 * 回答引用的来源（AI Patterns · Citation Pill）：从本轮 web_search / web_fetch 工具块提取，
 * 与 deriveSummarySources 一样按 URL 去重、最新在前，供回答下方来源卡定位到右侧「来源」页。
 */
export function deriveToolSources(tools: readonly SourceToolInput[]): readonly SummarySource[] {
	const collected: SummarySource[] = [];
	for (const tool of tools) {
		if (tool.name === "web_fetch") {
			const url = stringField(asRecord(tool.args), "url");
			if (url === undefined) continue;
			const result = tool.result ?? "";
			collected.push({
				id: `fetch:${tool.callId}`,
				kind: "web",
				title: oneLine(url, 90),
				url,
				detail: oneLine(result.replace(/^.*untrusted.*$/gim, "").trim() || "已抓取网页内容", 220),
			});
		} else if (tool.name === "web_search") {
			collected.push(...searchSources(tool.callId, asRecord(tool.args), tool.result ?? ""));
		}
	}
	const seen = new Set<string>();
	const latest: SummarySource[] = [];
	for (let index = collected.length - 1; index >= 0; index -= 1) {
		const source = collected[index];
		if (source === undefined) continue;
		const key = source.url ?? source.id;
		if (seen.has(key)) continue;
		seen.add(key);
		latest.push(source);
	}
	return latest;
}

export function parseTraceTarget(
	target: string | undefined,
): { readonly turnId: string; readonly stepId: string } | undefined {
	if (target === undefined) return undefined;
	const separator = target.indexOf("::");
	if (separator <= 0 || separator >= target.length - 2) return undefined;
	return { turnId: target.slice(0, separator), stepId: target.slice(separator + 2) };
}

/** 轨迹步骤：按回合顺序展开，最新在前。 */
export function flattenTraceSteps(turns: readonly TraceTurn[]): readonly SummaryTraceStep[] {
	const result: SummaryTraceStep[] = [];
	for (const turn of turns) {
		for (const step of turn.steps) result.push({ turn, step });
	}
	return result.reverse();
}
