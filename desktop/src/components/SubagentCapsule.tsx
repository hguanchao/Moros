import { useEffect, useRef, useState, type JSX } from "react";

import type { SubagentGroup } from "../utils/task-view.ts";
import { formatSubagentCounts, subagentGroupCounts } from "../utils/task-view.ts";
import { BranchIcon, ChevronDownIcon } from "./Icons.tsx";
import { SubagentMemberList } from "./SubagentGroupView.tsx";
import { useT } from "../i18n/index.tsx";
import { useMenuPresence } from "../hooks/use-menu-presence.ts";

/**
 * 输入框上方悬浮的子代理胶囊：运行中显示进度，点击向上弹出成员清单。
 * 全部收尾后由对话流里的 SubagentGroupView 卡片接手，胶囊自动消失。
 */
export function SubagentCapsule({
	group,
	running,
}: {
	readonly group: SubagentGroup | undefined;
	/** 会话是否正在运行（决定是否显示动态提示）。 */
	readonly running: boolean;
}): JSX.Element | null {
	const t = useT();
	const [open, setOpen] = useState(false);
	const { mounted: popoverMounted, closing: popoverClosing } = useMenuPresence(open);
	const manuallyToggled = useRef(false);
	const rootRef = useRef<HTMLDivElement | null>(null);
	// 有运行中成员时自动展开；用户手动切换后不再被状态变化覆盖。
	useEffect(() => {
		if (!manuallyToggled.current && group !== undefined) setOpen(true);
	}, [group?.members.map((m) => m.callId).join(",")]);
	// 点击胶囊外部时关闭弹层。
	useEffect(() => {
		if (!open) return;
		const onPointerDown = (event: PointerEvent): void => {
			if (event.target instanceof Node && rootRef.current?.contains(event.target) === true) return;
			manuallyToggled.current = true;
			setOpen(false);
		};
		document.addEventListener("pointerdown", onPointerDown);
		return () => document.removeEventListener("pointerdown", onPointerDown);
	}, [open]);

	if (group === undefined) return null;
	const counts = subagentGroupCounts(group);
	const isActive = counts.running > 0;

	return (
		<div className={`subagent-capsule ${open ? "is-open" : ""}`} ref={rootRef}>
			<div className="subagent-capsule-trigger-wrap">
				{popoverMounted ? (
					<div
						className={`subagent-capsule-popover menu-surface ${popoverClosing ? "is-closing" : ""}`}
						data-menu-direction="pop"
					>
						<div className="subagent-capsule-popover-head">
							<span>{t("子任务")}</span>
							<span className="subagent-capsule-counts">{formatSubagentCounts(counts)}</span>
						</div>
						<SubagentMemberList members={group.members} />
					</div>
				) : null}
				<button
					type="button"
					className={`subagent-capsule-trigger ${isActive && running ? "is-active" : ""}`}
					aria-label={t("查看子任务")}
					data-tooltip={t("查看子任务")}
					onClick={() => {
						manuallyToggled.current = true;
						setOpen(!open);
					}}
				>
					<span className="subagent-capsule-badge">
						<BranchIcon size={11} />
					</span>
					<span className="subagent-capsule-label">{t("子任务")}</span>
					<span className="subagent-capsule-progress">{counts.running}</span>
					<ChevronDownIcon size={12} className={open ? "is-open" : ""} />
				</button>
			</div>
		</div>
	);
}
