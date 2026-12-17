import { parseSse } from "../sse.ts";
import { ProviderError } from "../retry.ts";
import { objectAt, parseJsonObject, stringAt } from "../json.ts";
import { googleBaseUrl, googleModelId } from "../google-endpoint.ts";
import { mergeUsage, numberAt, parseToolCall, streamHeaders } from "./shared.ts";
import type { ProtocolAdapter } from "../protocol.ts";
import type { CanonicalMessage, CanonicalPart, ModelResponse, ModelUsage, ReasoningEffort } from "../types.ts";

/** Google Gemini（Generative Language API）协议适配器。 */
export const googleGenerativeAiAdapter: ProtocolAdapter = {
	id: "google-generative-ai",
	endpoint(baseUrl, request) {
		return `${googleBaseUrl(baseUrl)}/${googleModelId(request.model)}:streamGenerateContent?alt=sse`;
	},
	headers(request) {
		const headers = streamHeaders(request);
		if (request.apiKey) headers.set("x-goog-api-key", request.apiKey);
		return headers;
	},
	body(request) {
		const system = request.messages
			.filter((message) => message.role === "system")
			.map((message) => message.content)
			.join("\n\n");
		const body: Record<string, unknown> = {
			contents: request.messages.filter((message) => message.role !== "system").map(toContent),
			generationConfig: {
				maxOutputTokens: request.maxTokens,
				...thinkingConfig(request.reasoningEffort, request.model),
			},
		};
		if (system) body.systemInstruction = { parts: [{ text: system }] };
		if (request.tools?.length) {
			body.tools = [
				{
					functionDeclarations: request.tools.map((tool) => ({
						name: tool.name,
						description: tool.description,
						parameters: tool.parameters,
					})),
				},
			];
		}
		return body;
	},
	async parse(stream, request, onText, signal, onReasoning) {
		let text = "";
		let reasoningText = "";
		let usage: ModelUsage | undefined;
		let stopReason: ModelResponse["stopReason"] = "end_turn";
		let receivedFinishReason = false;
		const tools = new Map<string, { id: string; name: string; json: string }>();
		let streamingToolId: string | undefined;
		for await (const event of parseSse(stream, {
			idleTimeoutMs: request.streamIdleTimeoutSec ? request.streamIdleTimeoutSec * 1000 : 0,
			...(signal ? { signal } : {}),
		})) {
			const data = parseJsonObject(event.data, "Google stream contained invalid JSON");
			const error = objectAt(data, "error");
			if (error || stringAt(data, "message")) {
				throw new ProviderError(
					stringAt(error, "message") ?? stringAt(data, "message") ?? "Google stream error",
					undefined,
					undefined,
					undefined,
					stringAt(error, "status"),
				);
			}
			const feedback = objectAt(data, "promptFeedback");
			const blockReason = stringAt(feedback, "blockReason");
			if (blockReason) {
				throw new ProviderError(`Google prompt blocked: ${blockReason}`, undefined, undefined, false, blockReason);
			}
			usage = mergeUsage(usage, parseUsage(objectAt(data, "usageMetadata")));
			const candidate = firstRecord(data.candidates);
			if (!candidate) continue;
			const content = objectAt(candidate, "content");
			const parts = content && Array.isArray(content.parts) ? content.parts : [];
			for (const value of parts) {
				const part = asRecord(value);
				const piece = stringAt(part, "text");
				if (piece) {
					if (part.thought === true) {
						reasoningText += piece;
						onReasoning?.(piece);
					} else {
						text += piece;
						onText?.(piece);
					}
				}
				const call = objectAt(part, "functionCall");
				if (!call) continue;
				const name = stringAt(call, "name") ?? "";
				const id = stringAt(call, "id") ?? streamingToolId ?? `${name}_${tools.size}`;
				streamingToolId = id;
				let tool = tools.get(id);
				if (!tool) {
					tool = { id, name, json: "{}" };
					tools.set(id, tool);
				}
				if (name) tool.name = name;
				if (call.args !== undefined) tool.json = JSON.stringify(call.args);
			}
			const finishReason = stringAt(candidate, "finishReason");
			if (finishReason) {
				receivedFinishReason = true;
				streamingToolId = undefined;
				if (finishReason === "STOP") stopReason = "end_turn";
				else if (finishReason === "MAX_TOKENS" || finishReason === "CONTINUATION") stopReason = "max_tokens";
				else if (tools.size > 0) stopReason = "tool_use";
				else stopReason = "error";
			}
		}
		if (!receivedFinishReason && tools.size === 0) {
			throw new ProviderError("Google stream ended before a finish reason", undefined, undefined, true);
		}
		if (stopReason === "end_turn" && tools.size > 0) stopReason = "tool_use";
		return {
			text,
			...(reasoningText.length > 0 ? { reasoning: reasoningText } : {}),
			toolCalls: [...tools.values()].map(parseToolCall),
			...(usage ? { usage } : {}),
			stopReason,
		};
	},
};

function toContent(message: CanonicalMessage): Record<string, unknown> {
	if (message.role === "assistant") {
		return {
			role: "model",
			parts: [
				...(message.content ? [{ text: message.content }] : []),
				...(message.toolCalls?.map((call) => ({
					functionCall: { id: call.id, name: call.name, args: call.arguments },
				})) ?? []),
			],
		};
	}
	if (message.role === "tool") {
		return {
			role: "user",
			parts: [
				{
					functionResponse: {
						id: message.toolCallId,
						response: message.isError ? { error: message.content } : { output: message.content },
					},
				},
			],
		};
	}
	return {
		role: "user",
		parts: typeof message.content === "string" ? [{ text: message.content }] : message.content.map(toPart),
	};
}

function toPart(part: CanonicalPart): Record<string, unknown> {
	return part.type === "text" ? { text: part.text } : { inlineData: { mimeType: part.mediaType, data: part.data } };
}

function thinkingConfig(effort: ReasoningEffort | undefined, model: string): Record<string, unknown> {
	if (!effort || effort === "off") return {};
	const normalized = model.toLowerCase();
	const usesLevel =
		/gemini-3(?:\.\d+)?-(?:pro|flash)/.test(normalized) ||
		geminiMajorVersion(normalized) >= 4 ||
		normalized === "gemini-flash-latest" ||
		normalized === "gemini-flash-lite-latest" ||
		/gemma-?4/.test(normalized);
	if (usesLevel) {
		const level = effort === "max" ? "XHIGH" : effort.toUpperCase();
		return { thinkingConfig: { includeThoughts: true, thinkingLevel: level } };
	}
	const level = effort === "xhigh" || effort === "max" ? "high" : effort;
	const budgets: Record<"minimal" | "low" | "medium" | "high", number> = normalized.includes("2.5-flash-lite")
		? { minimal: 512, low: 2048, medium: 8192, high: 24576 }
		: normalized.includes("2.5-flash")
			? { minimal: 128, low: 2048, medium: 8192, high: 24576 }
			: normalized.includes("2.5-pro")
				? { minimal: 128, low: 2048, medium: 8192, high: 32768 }
				: { minimal: -1, low: -1, medium: -1, high: -1 };
	return { thinkingConfig: { includeThoughts: true, thinkingBudget: budgets[level] } };
}

function geminiMajorVersion(model: string): number {
	const match = /gemini-(\d+)/.exec(model);
	return match ? Number(match[1]) : 0;
}

function parseUsage(value: Record<string, unknown> | undefined): ModelUsage | undefined {
	if (!value) return undefined;
	const cacheRead = numberAt(value, "cachedContentTokenCount");
	return {
		inputTokens: numberAt(value, "promptTokenCount"),
		outputTokens: numberAt(value, "candidatesTokenCount") + numberAt(value, "thoughtsTokenCount"),
		...(cacheRead > 0 ? { cacheReadTokens: cacheRead } : {}),
	};
}

function firstRecord(value: unknown): Record<string, unknown> | undefined {
	return Array.isArray(value) && value.length > 0 ? asRecord(value[0]) : undefined;
}

function asRecord(value: unknown): Record<string, unknown> {
	return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
}
