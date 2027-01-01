import { useMemo, useState, type JSX } from "react";

import type { EventRecord } from "@moros/core";
import { t as tr, useT } from "../i18n/index.tsx";
import { formatSubagentCounts, subagentGroupCounts, type SubagentMember } from "../utils/task-view.ts";
import { buildTimelineBase } from "../utils/transcript-timeline.ts";
import { formatMs } from "../utils/duration.ts";
import { BranchIcon, CheckIcon, CircleXIcon } from "../components/Icons.tsx";
import { Transcript } from "../components/Transcript.tsx";

/** 子任务面板的成员：在 SubagentMember 基础上补充子代理返回的结果摘要与失败原因。 */
export interface SubtaskMember extends SubagentMember {
	readonly result?: string;
}

const noop = (): void => undefined;

/** 从事件流提取子代理成员：subagent.started 建成员，subagent.finished 补统计与结果。 */
export function deriveSubtaskMembers(events: readonly EventRecord[]): readonly SubtaskMember[] {
	const map = new Map<string, SubtaskMember>();
	const order: string[] = [];
	for (const event of events) {
		if (event.type === "subagent.started") {
			const { toolCallId, task } = event.payload;
			if (!map.has(toolCallId)) order.push(toolCallId);
			map.set(toolCallId, { callId: toolCallId, task, status: "running" });
			continue;
		}
		if (event.type === "subagent.finished") {
			const payload = event.payload;
			if (!map.has(payload.toolCallId)) order.push(payload.toolCallId);
			const existing = map.get(payload.toolCallId);
			const failed = !payload.ok || payload.status === "error" || payload.status === "stopped";
			const preview = payload.preview.trim();
			map.set(payload.toolCallId, {
				callId: payload.toolCallId,
				task: existing?.task ?? payload.taskId ?? "",
				status: failed ? "failed" : "done",
				steps: payload.steps,
				totalTokens: payload.totalTokens,
				durationMs: payload.durationMs,
				...(preview.length === 0 ? {} : { result: preview }),
				...(failed && preview.length > 0 ? { failure: preview } : {}),
			});
		}
	}
	return order.map((id) => map.get(id)).filter((member): member is SubtaskMember => member !== undefined);
}

/**
 * 按 toolCallId 归组子代理的真实事件流：core 在子代理运行期间把子会话的每条原始事件
 * 以 `subagent.event` 透传到父会话，这里还原成可直接交给主对话流渲染器的子会话事件。
 */
export function deriveSubagentEventStreams(
	events: readonly EventRecord[],
): ReadonlyMap<string, readonly EventRecord[]> {
	const streams = new Map<string, EventRecord[]>();
	for (const event of events) {
		if (event.type !== "subagent.event") continue;
		const inner = event.payload.event;
		if (inner === null || typeof inner !== "object") continue;
		const record = inner as Partial<EventRecord>;
		if (typeof record.type !== "string" || typeof record.seq !== "number" || typeof record.ts !== "string") continue;
		const list = streams.get(event.payload.toolCallId) ?? [];
		list.push(record as EventRecord);
		streams.set(event.payload.toolCallId, list);
	}
	return streams;
}

function formatMetrics(member: SubtaskMember): string {
	return [
		member.steps === undefined ? undefined : tr("{count} 步", { count: member.steps }),
		member.totalTokens === undefined ? undefined : `${member.totalTokens} tokens`,
		member.durationMs === undefined ? undefined : formatMs(member.durationMs),
	]
		.filter((part): part is string => part !== undefined)
		.join(" · ");
}

/** 工作台「对话流」：子代理列表 + 选中子任务自己的对话流（复用主 Transcript 渲染器）。 */
export function SubtasksPage({ events }: { readonly events: readonly EventRecord[] }): JSX.Element {
	const t = useT();
	const members = useMemo(() => deriveSubtaskMembers(events), [events]);
	const streams = useMemo(() => deriveSubagentEventStreams(events), [events]);
	const [selectedId, setSelectedId] = useState<string | undefined>(undefined);
	const selected = members.find((member) => member.callId === selectedId) ?? members[0];
	const selectedCallId = selected?.callId;
	const selectedStream = useMemo(
		() => (selectedCallId === undefined ? [] : (streams.get(selectedCallId) ?? [])),
		[streams, selectedCallId],
	);
	const turns = useMemo(() => buildTimelineBase(selectedStream), [selectedStream]);
	const counts = subagentGroupCounts({ members });

	if (members.length === 0) {
		return (
			<div className="subtasks-panel">
				<div className="subtasks-empty">
					<span className="subtasks-empty-icon">
						<BranchIcon size={18} />
					</span>
					<strong>{t("暂无子代理")}</strong>
					<p>{t("主代理委派子任务后，子代理与对话流会显示在这里。")}</p>
				</div>
			</div>
		);
	}

	const selectedLabel =
		selected?.status === "running" ? t("运行中") : selected?.status === "failed" ? t("失败") : t("已完成");

	return (
		<div className="subtasks-panel">
			<div className="wb-block">
				<div className="wb-block-head">
					{t("子代理")}
					<span className="oc-status">{formatSubagentCounts(counts)}</span>
				</div>
				<div className="subtask-agent-list" role="listbox" aria-label={t("子代理")}>
					{members.map((member) => {
						const isSelected = selected?.callId === member.callId;
						const metric = formatMetrics(member);
						return (
							<button
								key={member.callId}
								type="button"
								role="option"
								aria-selected={isSelected}
								className={`subtask-agent-row${isSelected ? " is-selected" : ""}`}
								onClick={() => setSelectedId(member.callId)}
							>
								<span className={`sm-status ${member.status}`}>
									{member.status === "done" ? (
										<CheckIcon size={9} />
									) : member.status === "failed" ? (
										<CircleXIcon size={9} />
									) : (
										<span className="spinner small" />
									)}
								</span>
								<span className="sm-task" data-tooltip={member.task}>
									{member.task}
								</span>
								{metric.length === 0 ? null : <span className="sm-meta">{metric}</span>}
							</button>
						);
					})}
				</div>
			</div>

			{selected === undefined ? null : (
				<>
					<div className="subtask-detail-head">
						<span className="subtask-detail-icon">
							<BranchIcon size={14} />
						</span>
						<div className="subtask-detail-title-wrap">
							<div className="subtask-detail-title">{selected.task}</div>
							<div className="subtask-detail-sub">
								{[selectedLabel, formatMetrics(selected)].filter((part) => part.length > 0).join(" · ")}
							</div>
						</div>
						<span className={`subtask-status-pill is-${selected.status}`}>{selectedLabel}</span>
					</div>
					<div className="wb-block subtask-chat-block">
						<div className="wb-block-head">
							{t("对话流")}
							<span className="oc-status">
								{selectedStream.length === 0
									? t("等待子代理输出")
									: t("{count} 条事件", { count: selectedStream.length })}
							</span>
						</div>
						{selectedStream.length > 0 ? (
							<div className="subtask-chat">
								<Transcript
									turns={turns}
									running={selected.status === "running"}
									planning={false}
									onApproveSpec={noop}
									onReviseSpec={noop}
								/>
							</div>
						) : selected.status === "running" ? (
							<div className="subtask-chat-pending">
								<span className="spinner small" /> {t("子任务执行中")}
							</div>
						) : (
							<div className="subtask-chat-pending">{t("该子任务没有可回放的对话事件。")}</div>
						)}
						{selected.status === "failed" && selected.failure !== undefined ? (
							<div className="subtask-failure">
								<span className="subtask-msg-role">{t("失败原因")}</span>
								{selected.failure}
							</div>
						) : null}
					</div>
				</>
			)}
		</div>
	);
}
