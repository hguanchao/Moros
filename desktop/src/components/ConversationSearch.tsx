import { useEffect, useRef, useState, type JSX } from "react";

import type { EventRecord } from "@moros/core/events/schema.ts";
import { ArrowDownIcon, ArrowUpIcon, SearchIcon, XIcon } from "./Icons.tsx";
import { useT, t as tr } from "../i18n/index.tsx";

/** 一条搜索结果；turnKey 对应 Transcript 中 .turn 的 id（turn-<user.input seq>）。 */
export interface ConversationSearchHit {
	readonly seq: number;
	readonly kind: string;
	readonly snippet: string;
	readonly turnKey: string;
	/** 匹配片段在 snippet 中的起止位置，用于高亮。 */
	readonly matchStart: number;
	readonly matchEnd: number;
}

/** 取事件里可搜索的文本与类型标签；无文本的事件返回 undefined。 */
function searchable(event: EventRecord): { text: string; kind: string } | undefined {
	switch (event.type) {
		case "user.input":
			return { text: event.payload.text, kind: tr("用户") };
		case "llm.response":
			return {
				text: `${event.payload.text}\n${event.payload.reasoning ?? ""}`.trim(),
				kind: tr("助手"),
			};
		case "tool.call":
			return { text: `${event.payload.tool} ${safeString(event.payload.args)}`, kind: tr("工具") };
		case "tool.result":
			return { text: `${event.payload.tool} ${event.payload.result}`, kind: tr("工具结果") };
		case "error":
			return { text: `${event.payload.kind} ${event.payload.message}`, kind: tr("错误") };
		case "file.changed":
			return { text: `${event.payload.op} ${event.payload.path}`, kind: tr("文件") };
		case "model.changed":
			return { text: tr("模型 {from} → {to}", { from: event.payload.from, to: event.payload.to }), kind: tr("模型") };
		case "limit.blocked":
			return {
				text: event.payload.message ?? event.payload.command ?? event.payload.kind ?? tr("请求被拦截"),
				kind: tr("拦截"),
			};
		default:
			return undefined;
	}
}

function safeString(value: unknown): string {
	if (typeof value === "string") return value;
	try {
		return JSON.stringify(value) ?? "";
	} catch {
		return "";
	}
}

/**
 * 在当前会话事件里搜索子串（大小写不敏感）。
 * @returns 命中列表，按事件顺序；turnKey 为往前最近一条 user.input 的 seq 对应的 turn id。
 */
export function searchEvents(events: readonly EventRecord[], query: string): readonly ConversationSearchHit[] {
	const needle = query.trim().toLowerCase();
	if (needle.length === 0) return [];
	const hits: ConversationSearchHit[] = [];
	let lastUserSeq = 0;
	for (const event of events) {
		if (event.type === "user.input") lastUserSeq = event.seq;
		const entry = searchable(event);
		if (entry === undefined) continue;
		const index = entry.text.toLowerCase().indexOf(needle);
		if (index === -1) continue;
		const snippetStart = Math.max(0, index - 30);
		const snippetEnd = Math.min(entry.text.length, index + needle.length + 60);
		hits.push({
			seq: event.seq,
			kind: entry.kind,
			snippet: entry.text.slice(snippetStart, snippetEnd).replaceAll("\n", " ").trim(),
			turnKey: `turn-${lastUserSeq}`,
			matchStart: index - snippetStart,
			matchEnd: index - snippetStart + needle.length,
		});
	}
	return hits;
}

/** 对话内搜索弹层：输入即过滤，点击结果跳转到对应回合。 */
export function ConversationSearch({
	matchTurnKeys,
	query,
	onQueryChange,
	onJump,
	onClose,
	onActiveIndexChange,
}: {
	readonly matchTurnKeys: readonly string[];
	readonly query: string;
	readonly onQueryChange: (value: string) => void;
	readonly onJump: (turnKey: string) => void;
	readonly onClose: () => void;
	readonly onActiveIndexChange: (index: number) => void;
}): JSX.Element {
	const t = useT();
	const inputRef = useRef<HTMLInputElement>(null);
	const [activeIndex, setActiveIndex] = useState(-1);
	useEffect(() => inputRef.current?.focus(), []);
	useEffect(() => {
		setActiveIndex(-1);
		onActiveIndexChange(-1);
	}, [query, onActiveIndexChange]);
	const goTo = (index: number): void => {
		const turnKey = matchTurnKeys[index];
		if (turnKey === undefined) return;
		setActiveIndex(index);
		onActiveIndexChange(index);
		onJump(turnKey);
	};
	const goNext = (): void => {
		if (matchTurnKeys.length === 0) return;
		goTo((activeIndex + 1) % matchTurnKeys.length);
	};
	const goPrev = (): void => {
		if (matchTurnKeys.length === 0) return;
		goTo(activeIndex <= 0 ? matchTurnKeys.length - 1 : activeIndex - 1);
	};
	const count = matchTurnKeys.length === 0 ? "0/0" : `${Math.max(activeIndex, 0) + 1}/${matchTurnKeys.length}`;

	return (
		<div className="conversation-search">
			<div className="search-box conv-search-box">
				<SearchIcon size={14} />
				<input
					ref={inputRef}
					value={query}
					placeholder={t("搜索本会话对话内容")}
					onChange={(event) => onQueryChange(event.target.value)}
					onKeyDown={(event) => {
						if (event.key === "Escape") onClose();
						if (event.key === "Enter") {
							event.preventDefault();
							if (event.shiftKey) goPrev();
							else goNext();
						}
					}}
				/>
				<span className="conv-search-count" aria-live="polite">
					{count}
				</span>
				<button
					className="icon-button"
					aria-label={t("上一个匹配")}
					data-tooltip={t("上一个匹配")}
					disabled={matchTurnKeys.length === 0}
					onClick={goPrev}
				>
					<ArrowUpIcon size={12} />
				</button>
				<button
					className="icon-button"
					aria-label={t("下一个匹配")}
					data-tooltip={t("下一个匹配")}
					disabled={matchTurnKeys.length === 0}
					onClick={goNext}
				>
					<ArrowDownIcon size={12} />
				</button>
				<button
					className="icon-button icon-close"
					aria-label={t("关闭搜索")}
					data-tooltip={t("关闭搜索")}
					onClick={onClose}
				>
					<XIcon size={13} />
				</button>
			</div>
		</div>
	);
}
