import { useEffect, useLayoutEffect, useRef, useState, type JSX, type RefObject } from "react";
import { createPortal } from "react-dom";

import type { SessionMetrics } from "@moros/core";
import { call } from "../api/api.ts";
import { CircleAlertIcon, XIcon } from "./Icons.tsx";
import { SubagentMemberList } from "./SubagentGroupView.tsx";
import { TodoItemList } from "./TodoCard.tsx";
import { contextPercent, contextTone, formatTokenCount } from "../utils/context-window.ts";
import { displayPath } from "../utils/format.ts";
import {
	formatSubagentCounts,
	formatTodoCounts,
	subagentGroupCounts,
	todoCounts,
	type SubagentGroup,
	type TodoView,
} from "../utils/task-view.ts";
import { runErrorHeadline } from "../shared/run-error.ts";
import type { RunError } from "../store/state.tsx";
import { useT } from "../i18n/index.tsx";

export interface SessionInfoPopoverProps {
	/** 顶栏上下文环形按钮：作为 popover 锚点与关闭后的焦点归还目标。 */
	readonly triggerRef: RefObject<HTMLButtonElement | null>;
	readonly onClose: () => void;
	readonly workspaceName: string;
	readonly workspaceRoot: string;
	readonly sessionId: string;
	readonly readOnly: boolean;
	readonly metrics: SessionMetrics;
	readonly contextWindow?: number | undefined;
	readonly running: boolean;
	readonly todo?: TodoView | undefined;
	/** 最后一轮的全部子代理成员（含已完成/失败）。 */
	readonly subagents?: SubagentGroup | undefined;
	readonly runError?: RunError | undefined;
}

interface PopoverPosition {
	readonly top: number;
	readonly left: number;
	readonly width: number;
	readonly below: boolean;
	readonly origin: string;
}

/** 浮层与触发按钮的间距、以及距视口边缘的最小安全距离（与 demo placeInfoPopover 一致）。 */
const POPOVER_GAP = 8;
const POPOVER_MARGIN = 10;
const POPOVER_MAX_WIDTH = 300;

function popoverWidth(): number {
	return Math.min(POPOVER_MAX_WIDTH, Math.max(0, window.innerWidth - POPOVER_MARGIN * 2));
}

/**
 * 会话信息浮层：顶栏上下文环形按钮点击后锚定展开。
 *
 * 工作区/分支/会话 ID/只读、上下文用量、当前任务、子任务与运行错误集中在这里；
 * 仅在打开时挂载（portal 到 body），每次打开按需获取分支，失败静默显示“—”。
 */
export function SessionInfoPopover({
	triggerRef,
	onClose,
	workspaceName,
	workspaceRoot,
	sessionId,
	readOnly,
	metrics,
	contextWindow,
	running,
	todo,
	subagents,
	runError,
}: SessionInfoPopoverProps): JSX.Element {
	const t = useT();
	const panelRef = useRef<HTMLDivElement | null>(null);
	const [position, setPosition] = useState<PopoverPosition | undefined>(undefined);
	const [branch, setBranch] = useState<{ readonly loading: boolean; readonly name: string | undefined }>(() => ({
		loading: workspaceRoot.length > 0,
		name: undefined,
	}));

	// 锚定到触发按钮（输入框内的上下文环）：默认向上展开，上方放不下且下方放得下时向下展开；
	// 横向围绕触发按钮居中并夹紧视口边距。首帧定位完成前隐藏避免闪跳。
	useLayoutEffect(() => {
		const trigger = triggerRef.current;
		const panel = panelRef.current;
		if (trigger === null || panel === null) return;
		const rect = trigger.getBoundingClientRect();
		const width = popoverWidth();
		const height = panel.offsetHeight;
		const fitsAbove = rect.top >= height + POPOVER_GAP + POPOVER_MARGIN;
		const fitsBelow = window.innerHeight - rect.bottom >= height + POPOVER_GAP + POPOVER_MARGIN;
		const above = fitsAbove || !fitsBelow;
		const rawTop = above ? rect.top - height - POPOVER_GAP : rect.bottom + POPOVER_GAP;
		const top = Math.max(POPOVER_MARGIN, Math.min(rawTop, window.innerHeight - height - POPOVER_MARGIN));
		const center = rect.left + rect.width / 2;
		const left = Math.max(POPOVER_MARGIN, Math.min(center - width / 2, window.innerWidth - width - POPOVER_MARGIN));
		const originX = Math.min(Math.max(12, center - left), width - 12);
		setPosition({ top, left, width, below: !above, origin: `${originX}px ${above ? "100%" : "0%"}` });
	}, [triggerRef]);

	// 按需读取当前分支；取消过期请求，失败/非 git 仓库静默显示“—”。
	useEffect(() => {
		if (workspaceRoot.length === 0) {
			setBranch({ loading: false, name: undefined });
			return;
		}
		let cancelled = false;
		setBranch({ loading: true, name: undefined });
		void Promise.resolve()
			.then(() => call(window.moros.gitBranches(workspaceRoot)))
			.then((info) => {
				if (!cancelled) setBranch({ loading: false, name: info.current });
			})
			.catch(() => {
				if (!cancelled) setBranch({ loading: false, name: undefined });
			});
		return () => {
			cancelled = true;
		};
	}, [workspaceRoot]);

	// 定位完成、首帧可见后再移入焦点；首帧 visibility:hidden 时调用 focus() 会被浏览器忽略。
	useEffect(() => {
		if (position === undefined) return;
		panelRef.current?.focus({ preventScroll: true });
	}, [position]);

	// 外点/resize/滚动/ Esc 关闭，其中 Esc 与关闭按钮把焦点归还触发按钮。
	useEffect(() => {
		const onPointerDown = (event: PointerEvent): void => {
			const target = event.target;
			if (!(target instanceof Node)) return;
			if (panelRef.current?.contains(target) === true) return;
			if (triggerRef.current?.contains(target) === true) return;
			onClose();
		};
		const onScroll = (event: Event): void => {
			const target = event.target;
			if (target instanceof Node && panelRef.current?.contains(target) === true) return;
			onClose();
		};
		const onResize = (): void => onClose();
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
			event.preventDefault();
			onClose();
			triggerRef.current?.focus();
		};

		document.addEventListener("pointerdown", onPointerDown);
		window.addEventListener("scroll", onScroll, true);
		window.addEventListener("resize", onResize);
		window.addEventListener("keydown", onKeyDown);
		return () => {
			document.removeEventListener("pointerdown", onPointerDown);
			window.removeEventListener("scroll", onScroll, true);
			window.removeEventListener("resize", onResize);
			window.removeEventListener("keydown", onKeyDown);
		};
	}, [onClose, triggerRef]);

	const dismissToTrigger = (): void => {
		onClose();
		triggerRef.current?.focus();
	};

	const rootText = workspaceRoot.length > 0 ? displayPath(workspaceRoot) : "—";
	const nameText = workspaceName.length > 0 ? workspaceName : "—";
	const branchText = branch.loading ? "…" : (branch.name ?? "—");
	const used = metrics.contextUsed;
	const percent = contextPercent(used, contextWindow);
	const tone = contextTone(percent ?? 0);
	const cacheRate = Math.round(Math.min(1, Math.max(0, metrics.cacheHitRate)) * 100);
	const headline =
		runError === undefined
			? ""
			: runError.source === "llm"
				? t(
						runErrorHeadline({
							message: runError.text,
							...(runError.status === undefined ? {} : { status: runError.status }),
							...(runError.type === undefined ? {} : { errorType: runError.type }),
						}),
					)
				: runError.text;
	const errorDetail = runError?.source === "llm" ? runError.text : undefined;

	const style =
		position === undefined
			? { visibility: "hidden" as const, width: `${popoverWidth()}px` }
			: {
					top: `${position.top}px`,
					left: `${position.left}px`,
					width: `${position.width}px`,
					transformOrigin: position.origin,
				};
	const below = position?.below === true;

	return createPortal(
		<div
			ref={panelRef}
			className={`menu-surface session-info-popover${below ? " is-below" : ""}`}
			data-menu-direction={below ? "down" : "up"}
			role="dialog"
			aria-label={t("会话信息")}
			tabIndex={-1}
			style={style}
		>
			<header className="session-info-head">
				<div className="session-info-head-top">
					<span className="session-info-workspace-name" data-tooltip={nameText}>
						{nameText}
					</span>
					{readOnly ? <span className="pill session-info-readonly">{t("只读会话")}</span> : null}
					<button
						type="button"
						className="icon-button icon-close session-info-close"
						aria-label={t("关闭")}
						data-tooltip={t("关闭")}
						onClick={dismissToTrigger}
					>
						<XIcon size={14} />
					</button>
				</div>
				<span className="session-info-workspace-path" data-tooltip={workspaceRoot}>
					{rootText}
				</span>
				<dl className="session-info-facts">
					<div className="session-info-fact">
						<dt>{t("分支")}</dt>
						<dd
							className="session-info-branch"
							data-branch-state={branch.loading ? "loading" : "ready"}
							{...(branch.name === undefined ? {} : { "data-tooltip": branch.name })}
						>
							{branchText}
						</dd>
					</div>
					<div className="session-info-fact">
						<dt>{t("会话 ID")}</dt>
						<dd className="session-info-id" data-tooltip={sessionId}>
							{sessionId.slice(0, 12)}
						</dd>
					</div>
				</dl>
			</header>

			<section className="session-info-section" aria-label={t("上下文")}>
				<div className="session-info-section-head">
					<h3 className="session-info-heading">{t("上下文")}</h3>
					{contextWindow === undefined || percent === undefined ? null : (
						<span className="session-info-percent">{percent}%</span>
					)}
				</div>
				{contextWindow === undefined || percent === undefined ? null : (
					<div
						className="session-info-meter"
						role="progressbar"
						aria-label={t("上下文")}
						aria-valuemin={0}
						aria-valuemax={100}
						aria-valuenow={percent}
					>
						<span className={`session-info-meter-fill tone-${tone}`} style={{ width: `${percent}%` }} />
					</div>
				)}
				<dl className="session-info-rows">
					{contextWindow === undefined ? (
						<div className="session-info-row">
							<dt>{t("已用")}</dt>
							<dd>{formatTokenCount(used)} tokens</dd>
						</div>
					) : (
						<div className="session-info-row">
							<dt>{t("已用 / 窗口")}</dt>
							<dd>
								{formatTokenCount(used)} / {formatTokenCount(contextWindow)} tokens
							</dd>
						</div>
					)}
					<div className="session-info-row">
						<dt>{t("缓存命中")}</dt>
						<dd>{cacheRate}%</dd>
					</div>
					<div className="session-info-row">
						<dt>{t("输入")}</dt>
						<dd>{formatTokenCount(metrics.inputTokens)} tokens</dd>
					</div>
					<div className="session-info-row">
						<dt>{t("输出")}</dt>
						<dd>{formatTokenCount(metrics.outputTokens)} tokens</dd>
					</div>
				</dl>
			</section>

			<section className="session-info-section" aria-label={t("当前任务")}>
				<div className="session-info-section-head">
					<h3 className="session-info-heading">{t("当前任务")}</h3>
					{todo !== undefined && todo.items.length > 0 ? (
						<span className="session-info-section-meta">{formatTodoCounts(todoCounts(todo.items))}</span>
					) : null}
				</div>
				{todo !== undefined && todo.items.length > 0 ? (
					<div className="session-info-todo">
						<TodoItemList view={todo} running={running} />
					</div>
				) : (
					<p className="session-info-empty">{t("暂无待办")}</p>
				)}
			</section>

			<section className="session-info-section" aria-label={t("子任务")}>
				<div className="session-info-section-head">
					<h3 className="session-info-heading">{t("子任务")}</h3>
					{subagents !== undefined && subagents.members.length > 0 ? (
						<span className="session-info-section-meta">{formatSubagentCounts(subagentGroupCounts(subagents))}</span>
					) : null}
				</div>
				{subagents !== undefined && subagents.members.length > 0 ? (
					<div className="session-info-subagents">
						<SubagentMemberList members={subagents.members} />
					</div>
				) : (
					<p className="session-info-empty">{t("暂无子任务")}</p>
				)}
			</section>

			{runError === undefined ? null : (
				<section className="session-info-section" aria-label={t("运行错误")}>
					<h3 className="session-info-heading">{t("运行错误")}</h3>
					<div className="inline-notice notice-error session-info-error" role="alert">
						<CircleAlertIcon size={13} />
						<span>
							{headline}
							{errorDetail === undefined ? "" : `：${errorDetail}`}
						</span>
					</div>
				</section>
			)}
		</div>,
		document.body,
	);
}
