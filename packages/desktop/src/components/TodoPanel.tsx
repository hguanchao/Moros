import { useEffect, useRef, useState, type JSX } from "react";

import { currentTaskText, formatCompletion, todoCounts, type TodoView } from "../utils/task-view.ts";
import { ChevronDownIcon, CircleCheckIcon, CircleXIcon } from "./Icons.tsx";
import { TodoItemList } from "./TodoCard.tsx";
import { useT } from "../i18n/index.tsx";
import { useMenuPresence } from "../hooks/use-menu-presence.ts";

/** 胶囊的三种展示状态。 */
type CapsuleState = "active" | "done" | "failed" | "partial";

function capsuleState(
	total: number,
	running: number,
	done: number,
	failed: number,
	sessionRunning: boolean,
): CapsuleState {
	// 只有会话真在运行才显示"进行中"；停止后即便列表里还标着 in_progress 也退回静态态。
	if (running > 0 && sessionRunning) return "active";
	if (failed > 0 && failed + done === total) return "failed";
	if (done === total && total > 0) return "done";
	return "partial";
}

/**
 * 输入框上方悬浮的待办胶囊：折叠态按状态显示图标 + 文案 + 进度（如 ✓ 已完成 4/4），
 * 点击向上弹出完整清单。全部收尾后胶囊与对话流任务卡并存，直到用户发新消息才消失。
 */
export function TodoPanel({
	view,
	running,
}: {
	readonly view: TodoView | undefined;
	/** 会话是否正在运行（决定是否显示动态提示）。 */
	readonly running: boolean;
}): JSX.Element | null {
	const t = useT();
	const counts = view === undefined ? undefined : todoCounts(view.items);
	const hasActive = counts === undefined ? false : counts.running > 0;
	const [open, setOpen] = useState(false);
	const { mounted: popoverMounted, closing: popoverClosing } = useMenuPresence(open);
	const manuallyToggled = useRef(false);
	const rootRef = useRef<HTMLDivElement | null>(null);
	// 有任务进行中时自动展开；用户手动切换后不再被状态变化覆盖。
	useEffect(() => {
		if (!manuallyToggled.current && hasActive) setOpen(true);
	}, [hasActive]);
	// 点击胶囊外部时关闭弹层；仅在展开时监听。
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

	if (view === undefined || counts === undefined) return null;
	const active = currentTaskText(view.items);
	const progress = formatCompletion(view.items);
	const state = capsuleState(view.items.length, counts.running, counts.done, counts.failed, running);
	// 四种状态都带文案，胶囊恒为「图标 + 文案 + 进度」三段式。
	const stateLabel =
		state === "done" ? t("已完成") : state === "failed" ? t("失败") : state === "active" ? t("进行中") : t("待办");

	return (
		<div className={`todo-capsule ${open ? "is-open" : ""}`} ref={rootRef}>
			<div className="todo-capsule-trigger-wrap">
				{popoverMounted ? (
					<div
						className={`todo-capsule-popover menu-surface ${popoverClosing ? "is-closing" : ""}`}
						data-menu-direction="pop"
					>
						<TodoItemList view={view} running={running} />
					</div>
				) : null}
				<button
					type="button"
					className={`todo-capsule-trigger state-${state}`}
					aria-label={t("查看待办清单")}
					data-tooltip={active === undefined ? t("查看待办清单") : t("正在实现 {task}", { task: active })}
					onClick={() => {
						manuallyToggled.current = true;
						setOpen(!open);
					}}
				>
					{/* 状态徽章：图标与清单里对应状态的条目一致。 */}
					<span className="todo-capsule-badge">
						{state === "done" ? (
							<CircleCheckIcon size={11} />
						) : state === "failed" ? (
							<CircleXIcon size={11} />
						) : state === "active" ? (
							// 进行中：与清单里 in_progress 条目同为转圈图标。
							<span className="spinner small" />
						) : (
							// 部分完成：三点静态。
							<span className="todo-capsule-dots" aria-hidden="true">
								<span />
								<span />
								<span />
							</span>
						)}
					</span>
					<span className="todo-capsule-label">{stateLabel}</span>
					<span className="todo-capsule-progress">{progress}</span>
					<ChevronDownIcon size={12} className={open ? "is-open" : ""} />
				</button>
			</div>
		</div>
	);
}
