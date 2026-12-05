import { useState, type JSX } from "react";

import { formatSubagentCounts, subagentGroupCounts, type SubagentGroup } from "../utils/task-view.ts";
import { Collapse, DisclosureChevron } from "./Collapse.tsx";
import { BranchIcon, CheckIcon, CircleXIcon } from "./Icons.tsx";
import { useT, t as tr } from "../i18n/index.tsx";

/** 子代理分组：组头计数 + 可展开成员清单 + 失败原因展开。 */
export function SubagentGroupView({ group }: { readonly group: SubagentGroup }): JSX.Element {
	const t = useT();
	const [open, setOpen] = useState(false);
	const counts = subagentGroupCounts(group);
	const hasRunning = counts.running > 0;
	const tokenTotal = group.members.reduce((sum, member) => sum + (member.totalTokens ?? 0), 0);
	const duration = group.members
		.map((member) => member.durationMs)
		.filter((value): value is number => value !== undefined);
	const maxDuration = duration.length === 0 ? undefined : Math.max(...duration);

	return (
		<div className={`subagent-group ${hasRunning ? "is-running" : ""}`}>
			<button type="button" className="subagent-group-head" aria-expanded={open} onClick={() => setOpen(!open)}>
				<BranchIcon size={13} />
				<span className="subagent-group-label">{t("子任务")}</span>
				<span className="subagent-group-counts">{formatSubagentCounts(counts)}</span>
				{maxDuration === undefined ? null : <span className="subagent-group-duration">{formatMs(maxDuration)}</span>}
				{tokenTotal > 0 ? <span className="subagent-group-tokens">⇣ {tokenTotal}</span> : null}
				<DisclosureChevron open={open} />
			</button>
			<Collapse open={open}>
				<SubagentMemberList members={group.members} />
			</Collapse>
		</div>
	);
}

/** 子代理成员清单：对话流卡片与悬浮胶囊共用。 */
export function SubagentMemberList({ members }: { readonly members: SubagentGroup["members"] }): JSX.Element {
	return (
		<div className="subagent-members">
			{members.map((member) => (
				<SubagentMemberRow key={member.callId} member={member} />
			))}
		</div>
	);
}

function SubagentMemberRow({ member }: { readonly member: SubagentGroup["members"][number] }): JSX.Element {
	const t = useT();
	const [showFailure, setShowFailure] = useState(false);
	const statusLabel = member.status === "running" ? t("运行中") : member.status === "done" ? t("已完成") : t("失败");
	const statusIcon =
		member.status === "done" ? (
			<CheckIcon size={12} />
		) : member.status === "failed" ? (
			<CircleXIcon size={12} />
		) : (
			<span className="spinner small" />
		);
	const metric = [
		member.steps === undefined ? undefined : t("{count} 步", { count: member.steps }),
		member.totalTokens === undefined ? undefined : `${member.totalTokens} tokens`,
		member.durationMs === undefined ? undefined : formatMs(member.durationMs),
	]
		.filter((part): part is string => part !== undefined)
		.join(" · ");

	return (
		<div className={`subagent-member status-${member.status}`}>
			<div className="subagent-member-main">
				<span className="subagent-member-status">{statusIcon}</span>
				<span className="subagent-member-status-label">{statusLabel}</span>
				<span className="subagent-member-task" data-tooltip={member.task}>
					{member.task}
				</span>
				{metric.length === 0 ? null : <span className="subagent-member-metric">{metric}</span>}
				{member.failure === undefined ? null : (
					<button
						type="button"
						className="icon-button subagent-failure-toggle"
						data-tooltip={t("查看失败原因")}
						aria-label={t("查看失败原因")}
						onClick={() => setShowFailure(!showFailure)}
					>
						<CircleXIcon size={12} />
					</button>
				)}
			</div>
			{member.failure === undefined ? null : (
				<Collapse open={showFailure}>
					<div className="subagent-failure">{member.failure}</div>
				</Collapse>
			)}
		</div>
	);
}

function formatMs(ms: number): string {
	if (ms < 1_000) return `${Math.round(ms)} ms`;
	const seconds = Math.round(ms / 1_000);
	if (seconds < 60) return tr("{seconds} 秒", { seconds });
	return tr("{minutes}分{seconds}秒", { minutes: Math.floor(seconds / 60), seconds: seconds % 60 });
}
