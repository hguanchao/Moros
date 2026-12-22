import { useRef, useState, type Dispatch, type JSX, type PointerEvent as ReactPointerEvent } from "react";

import { call, errorMessage } from "../api/api.ts";
import { MAX_SIDEBAR_WIDTH, MIN_SIDEBAR_WIDTH } from "../shared/contract.ts";
import { useT } from "../i18n/index.tsx";
import type { Action } from "../store/state.tsx";

/**
 * 侧栏右缘的拖拽手柄：拖动时即时更新宽度，松手后由宿主持久化。
 * 用 pointer capture 保证拖出手柄范围仍继续跟踪。
 * 工作区侧栏与设置页导航共用同一宽度状态与持久化通道，行为保持一致。
 */
export function SidebarResizeHandle({
	width,
	dispatch,
}: {
	readonly width: number;
	readonly dispatch: Dispatch<Action>;
}): JSX.Element {
	const t = useT();
	const [dragging, setDragging] = useState(false);
	const startX = useRef(0);
	const startWidth = useRef(width);
	const latestWidth = useRef(width);

	const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (event.button !== 0) return;
		event.preventDefault();
		event.currentTarget.setPointerCapture(event.pointerId);
		startX.current = event.clientX;
		startWidth.current = width;
		latestWidth.current = width;
		setDragging(true);
		document.documentElement.classList.add("is-resizing-sidebar");
	};

	const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (!dragging) return;
		const next = Math.max(
			MIN_SIDEBAR_WIDTH,
			Math.min(MAX_SIDEBAR_WIDTH, startWidth.current + event.clientX - startX.current),
		);
		latestWidth.current = next;
		dispatch({ type: "sidebar-width", width: next });
	};

	const finish = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (!dragging) return;
		event.currentTarget.releasePointerCapture(event.pointerId);
		setDragging(false);
		document.documentElement.classList.remove("is-resizing-sidebar");
		void call(window.moros.sidebarSetWidth(latestWidth.current)).catch((error: unknown) => {
			console.warn(`[moros] 无法保存侧栏宽度：${errorMessage(error)}`);
		});
	};

	return (
		<div
			className={`sidebar-resize-handle ${dragging ? "is-dragging" : ""}`}
			role="separator"
			aria-orientation="vertical"
			aria-label={t("调整侧栏宽度")}
			onPointerDown={onPointerDown}
			onPointerMove={onPointerMove}
			onPointerUp={finish}
			onPointerCancel={finish}
		/>
	);
}
