import { useCallback, useSyncExternalStore } from "react";

import type { PushMessage } from "../shared/contract.ts";

/**
 * 流式正文的独立存储。
 *
 * 为什么不放 reducer：正文每个增量都要更新，走全局 state 会让 12 个 `useApp` 消费者
 * 一起重渲染（主进程按 40ms 合并推送，即 25Hz）。正文只有对话框需要，放在这里按会话订阅，
 * 其余组件不再跟着流式输出重渲染；运行状态、队列等低频字段仍留在 reducer。
 */

export interface LiveText {
	readonly text: string;
	readonly reasoning: string;
	readonly toolOutputs: Readonly<Record<string, string>>;
}

const EMPTY: LiveText = { text: "", reasoning: "", toolOutputs: {} };

const snapshots = new Map<string, LiveText>();
const listeners = new Map<string, Set<() => void>>();

/** 当前会话的实时正文快照；没有时返回稳定空对象。 */
export function liveTextOf(sessionId: string): LiveText {
	return snapshots.get(sessionId) ?? EMPTY;
}

export function subscribeLiveText(sessionId: string, listener: () => void): () => void {
	let set = listeners.get(sessionId);
	if (set === undefined) {
		set = new Set();
		listeners.set(sessionId, set);
	}
	set.add(listener);
	return () => {
		set.delete(listener);
		if (set.size === 0) listeners.delete(sessionId);
	};
}

function publish(sessionId: string, next: LiveText): void {
	snapshots.set(sessionId, next);
	for (const listener of listeners.get(sessionId) ?? []) listener();
}

/** 追加一段正文或推理增量。 */
export function applyStreamDelta(sessionId: string, kind: "text" | "reasoning", delta: string): void {
	const current = liveTextOf(sessionId);
	publish(sessionId, { ...current, [kind]: current[kind] + delta });
}

/** 追加一段工具实时输出。 */
export function applyToolOutputDelta(sessionId: string, toolCallId: string, delta: string): void {
	const current = liveTextOf(sessionId);
	publish(sessionId, {
		...current,
		toolOutputs: { ...current.toolOutputs, [toolCallId]: (current.toolOutputs[toolCallId] ?? "") + delta },
	});
}

/**
 * 清空某会话的实时正文（重试、回合结束、会话删除）。
 *
 * 直接删条目而不是存一个空对象：删掉的会话不会在快照表里留下永久条目，
 * 读者侧对缺失的会话本来就返回稳定空快照。
 */
export function resetLiveText(sessionId: string): void {
	if (!snapshots.delete(sessionId)) return;
	for (const listener of listeners.get(sessionId) ?? []) listener();
}

/** 用宿主快照回填（切会话/重启后恢复正在跑的回合）。 */
export function seedLiveText(
	sessionId: string,
	text: string,
	reasoning: string,
	toolOutputs: Readonly<Record<string, string>>,
): void {
	if (text.length === 0 && reasoning.length === 0 && Object.keys(toolOutputs).length === 0) {
		resetLiveText(sessionId);
		return;
	}
	publish(sessionId, { text, reasoning, toolOutputs });
}

/** 订阅某会话的实时正文；会话切换时自动换订阅。 */
export function useLiveText(sessionId: string | undefined): LiveText {
	const subscribe = useCallback(
		(listener: () => void) => (sessionId === undefined ? () => undefined : subscribeLiveText(sessionId, listener)),
		[sessionId],
	);
	const getSnapshot = useCallback(() => (sessionId === undefined ? EMPTY : liveTextOf(sessionId)), [sessionId]);
	return useSyncExternalStore(subscribe, getSnapshot, () => EMPTY);
}

/**
 * 把推送消息里与正文有关的部分写进存储。
 *
 * 返回 true 表示这条消息已被完全消费，调用方不要再 dispatch（否则又会让整棵树重渲染）；
 * 返回 false 的消息仍要走 reducer，只是顺带清理了正文（重试、回合结束、会话删除）。
 */
export function routeLivePush(message: PushMessage): boolean {
	switch (message.type) {
		case "stream":
			applyStreamDelta(message.sessionId, message.kind, message.delta);
			return true;
		case "tool-output":
			applyToolOutputDelta(message.sessionId, message.toolCallId, message.delta);
			return true;
		case "retry":
			resetLiveText(message.sessionId);
			return false;
		case "run":
			if (message.state === "idle" || message.state === "error") resetLiveText(message.sessionId);
			return false;
		case "session-cleared":
			resetLiveText(message.sessionId);
			return false;
		default:
			return false;
	}
}
