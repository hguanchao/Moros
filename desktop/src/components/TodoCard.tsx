import { useEffect, useRef, useState, type JSX } from "react";

import { formatCompletion, formatTodoCounts, todoCounts, type TodoView } from "../utils/task-view.ts";
import { Collapse, DisclosureChevron } from "./Collapse.tsx";
import { CircleCheckIcon, CircleDashedIcon, CircleXIcon, ClockIcon, ListChecksIcon } from "./Icons.tsx";
import { useT } from "../i18n/index.tsx";
import type { TodoStatus } from "../utils/task-view.ts";

/** 静态状态图标（进行中用 spinner，见下方分支）。 */
const STATUS_ICONS: Readonly<Record<Exclude<TodoStatus, "in_progress">, typeof CircleDashedIcon>> = {
	pending: CircleDashedIcon,
	completed: CircleCheckIcon,
	failed: CircleXIcon,
};

/** 逐条任务清单（对话流任务卡与底部面板共用）。 */
export function TodoItemList({
	view,
	running = false,
}: {
	readonly view: TodoView;
	/** 会话是否仍在运行：只有运行时 in_progress 才转圈，否则显示静态时钟，避免结束后假转。 */
	readonly running?: boolean;
}): JSX.Element {
	return (
		<div className="todo-items">
			{view.items.map((item, index) => {
				const Icon = item.status === "in_progress" ? undefined : STATUS_ICONS[item.status];
				return (
					<div className={`todo-item status-${item.status}`} key={`${index}-${item.content}`}>
						<span className="todo-item-icon">
							{Icon === undefined ? (
								running ? (
									<span className="spinner small" />
								) : (
									<ClockIcon size={12} />
								)
							) : (
								<Icon size={12} />
							)}
						</span>
						<span className="todo-item-text">{item.content}</span>
					</div>
				);
			})}
		</div>
	);
}

/**
 * 对话流中的收尾任务卡：任务全部完成/失败后落进对话流，常驻可见。
 * 有 in_progress 项时默认展开，用户手动折叠后不被重渲染打回。
 */
export function TodoCard({ view }: { readonly view: TodoView }): JSX.Element {
	const t = useT();
	const counts = todoCounts(view.items);
	const hasActive = counts.running > 0;
	const defaultOpen = view.collapsed !== true && hasActive;
	const [open, setOpen] = useState(defaultOpen);
	const manuallyToggled = useRef(false);
	useEffect(() => {
		if (!manuallyToggled.current && hasActive) setOpen(true);
	}, [hasActive]);

	return (
		<div className={`todo-card ${open ? "is-open" : ""}`}>
			<button
				type="button"
				className="todo-card-head"
				aria-expanded={open}
				onClick={() => {
					manuallyToggled.current = true;
					setOpen(!open);
				}}
			>
				<ListChecksIcon size={13} />
				<span className="todo-card-title">{t("待办")}</span>
				<span className="todo-card-progress">{formatCompletion(view.items)}</span>
				<span className="todo-card-counts">{formatTodoCounts(counts)}</span>
				<DisclosureChevron open={open} />
			</button>
			<Collapse open={open} className="todo-card-collapse">
				<div className="todo-card-body">
					<TodoItemList view={view} />
				</div>
			</Collapse>
		</div>
	);
}
