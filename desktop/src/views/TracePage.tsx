import { useEffect, useMemo, useRef, useState, type JSX } from "react";

import type { TraceStep, TraceTurn } from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { firstLine, formatDuration, relativeTime } from "../utils/format.ts";
import { riskText } from "../utils/labels.ts";
import { summarizeTraceStep } from "../utils/trace-summary.ts";
import { parseTraceTarget, type SummaryDetailRequest } from "../utils/summary.ts";
import { ChevronLeftIcon, ListTreeIcon, MaximizeIcon, RefreshIcon, XIcon } from "../components/Icons.tsx";
import { PageHeader } from "../components/PageHeader.tsx";
import { useApp } from "../store/state.tsx";
import { useDebouncedValue } from "../hooks/use-debounced.ts";
import { useT, t as tr, currentLocale } from "../i18n/index.tsx";

interface Selection {
	readonly turn: TraceTurn;
	readonly step: TraceStep;
}

export type TraceFilter = "all" | "command" | "file" | "search" | "orchestration" | "failed" | "thinking";

const TRACE_FILTERS: readonly TraceFilter[] = [
	"all",
	"command",
	"file",
	"search",
	"orchestration",
	"failed",
	"thinking",
];

const FILTER_LABELS: Readonly<Record<TraceFilter, string>> = {
	all: "全部",
	command: "命令",
	file: "文件",
	search: "搜索",
	orchestration: "编排",
	failed: "失败",
	thinking: "思考",
};

/** 步骤是否命中类型过滤：按工具名归类，llm 视为思考，其余按 kind。 */
export function matchesFilter(step: TraceStep, filter: TraceFilter): boolean {
	if (filter === "all") return true;
	if (filter === "failed") return step.status === "error" || step.status === "blocked";
	if (filter === "thinking") return step.kind === "llm";
	if (filter === "orchestration") return step.kind === "subagent" || step.kind === "approval";
	if (step.kind !== "tool") return false;
	const tool = step.tool ?? "";
	switch (filter) {
		case "command":
			return tool === "bash" || tool === "powershell";
		case "file":
			return tool === "read" || tool === "write" || tool === "edit";
		case "search":
			return tool === "grep" || tool === "glob" || tool === "web_fetch" || tool === "web_search";
		default:
			return false;
	}
}

/** 搜索：对摘要、args、result 做大小写不敏感子串匹配。 */
export function matchesQuery(step: TraceStep, query: string): boolean {
	if (query.length === 0) return true;
	const needle = query.toLowerCase();
	return [summarizeTraceStep(step), step.args ?? "", step.result ?? ""].some((text) =>
		text.toLowerCase().includes(needle),
	);
}

/** 把文本里的搜索词标亮，命中片段包在 mark 里；无搜索词时原样返回。 */
function highlight(text: string, query: string): JSX.Element {
	if (query.length === 0) return <>{text}</>;
	const lower = text.toLowerCase();
	const needle = query.toLowerCase();
	const parts: JSX.Element[] = [];
	let from = 0;
	let at = lower.indexOf(needle, from);
	while (at >= 0) {
		if (at > from) parts.push(<span key={`t${from}`}>{text.slice(from, at)}</span>);
		parts.push(<mark key={`m${at}`}>{text.slice(at, at + needle.length)}</mark>);
		from = at + needle.length;
		at = lower.indexOf(needle, from);
	}
	if (from < text.length) parts.push(<span key={`t${from}`}>{text.slice(from)}</span>);
	return <>{parts}</>;
}

export function TracePage({
	embedded = false,
	active = true,
	summaryRequest,
	onToggleFullscreen,
	onLocateInConversation,
}: {
	readonly embedded?: boolean;
	readonly active?: boolean;
	readonly summaryRequest?: SummaryDetailRequest | undefined;
	/** 嵌入工作台时由宿主切换工作台全屏，而不是跳全页轨迹。 */
	readonly onToggleFullscreen?: () => void;
	/** 定位到对话后执行（如收起工作台以露出目标回合）。 */
	readonly onLocateInConversation?: () => void;
} = {}): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const current = state.current;
	const [turns, setTurns] = useState<readonly TraceTurn[]>([]);
	const [selection, setSelection] = useState<Selection | undefined>(undefined);
	const [error, setError] = useState<string | undefined>(undefined);
	const [version, setVersion] = useState(0);
	const [viewMode, setViewMode] = useState<"graph" | "list">("graph");
	const [filter, setFilter] = useState<TraceFilter>("all");
	const [query, setQuery] = useState("");
	// 窄面板里列表与详情互斥：选中步骤后展示详情，返回再回到列表。全屏页保持左右分栏。
	const [detailOpen, setDetailOpen] = useState(false);
	const [summarySingle, setSummarySingle] = useState(false);
	const [loading, setLoading] = useState(false);
	const pendingSelection = useRef<{ readonly turnId: string; readonly stepId: string } | undefined>(undefined);
	const lastSummaryNonce = useRef<number | undefined>(undefined);
	const searchOpen = query.trim().length > 0;
	const chooseStep = (turn: TraceTurn, step: TraceStep): void => {
		setSelection({ turn, step });
		if (embedded) setDetailOpen(true);
	};
	const lastSeq = current === undefined ? 0 : (state.eventCursors[current.meta.id]?.lastSeq ?? 0);
	// 事件流稳定 300ms 后再重读轨迹，避免每个工具事件都全量扫描历史。
	const debouncedSeq = useDebouncedValue(lastSeq, 300);

	// 切换会话时先清掉上一条会话的轨迹，避免新会话加载期间显示旧步骤。
	useEffect(() => {
		setTurns([]);
		setSelection(undefined);
		setDetailOpen(false);
		setSummarySingle(false);
	}, [current?.meta.id]);

	// 摘要请求：all 展示完整轨迹，single 直接定位到对应步骤。
	useEffect(() => {
		if (!embedded || summaryRequest === undefined) return;
		if (lastSummaryNonce.current === summaryRequest.nonce) return;
		lastSummaryNonce.current = summaryRequest.nonce;
		if (summaryRequest.mode === "single") {
			const target = parseTraceTarget(summaryRequest.target);
			if (target !== undefined) pendingSelection.current = target;
			setSummarySingle(true);
			setDetailOpen(true);
			setSelection(undefined);
			return;
		}
		setSummarySingle(false);
		setDetailOpen(false);
	}, [embedded, summaryRequest]);

	useEffect(() => {
		if (!summarySingle) return;
		const pending = pendingSelection.current;
		if (pending === undefined) return;
		const turn = turns.find((entry) => entry.id === pending.turnId);
		const step = turn?.steps.find((entry) => entry.id === pending.stepId);
		if (turn === undefined || step === undefined) return;
		pendingSelection.current = undefined;
		setSelection({ turn, step });
	}, [summarySingle, turns]);

	// 全页模式从嵌入面板进入全屏时恢复筛选等；嵌入工作台不消费全局 pendingFocus。
	useEffect(() => {
		if (embedded) return;
		const focus = state.pendingFocus;
		if (focus?.kind !== "trace") return;
		setFilter(focus.filter as TraceFilter);
		setQuery(focus.query);
		setViewMode(focus.viewMode);
		pendingSelection.current =
			focus.turnId !== undefined && focus.stepId !== undefined
				? { turnId: focus.turnId, stepId: focus.stepId }
				: undefined;
		dispatch({ type: "focus-consumed" });
	}, [embedded, state.pendingFocus, dispatch]);

	useEffect(() => {
		if (!active) return;
		if (current === undefined) {
			setTurns([]);
			setLoading(false);
			return;
		}
		setLoading(true);
		let cancelled = false;
		void (async () => {
			try {
				const result = await call(window.moros.traceGet(current.meta.id));
				if (cancelled) return;
				setTurns(result);
				setSelection((existing) => {
					const pending = pendingSelection.current;
					if (pending !== undefined) {
						pendingSelection.current = undefined;
						const turn = result.find((entry) => entry.id === pending.turnId);
						const step = turn?.steps.find((entry) => entry.id === pending.stepId);
						if (turn !== undefined && step !== undefined) return { turn, step };
					}
					if (existing !== undefined) {
						const turn = result.find((entry) => entry.id === existing.turn.id);
						const step = turn?.steps.find((entry) => entry.id === existing.step.id);
						if (turn !== undefined && step !== undefined) return { turn, step };
					}
					for (const turn of result) {
						const step = turn.steps[0];
						if (step !== undefined) return { turn, step };
					}
					return undefined;
				});
				setError(undefined);
			} catch (loadError) {
				if (!cancelled) setError(errorMessage(loadError));
			} finally {
				if (!cancelled) setLoading(false);
			}
		})();
		return () => {
			cancelled = true;
		};
	}, [current?.meta.id, debouncedSeq, version, active]);

	const needle = query.trim();
	// 过滤只影响展示：保留回合壳，去掉不匹配的步，避免用户丢失回合上下文。
	const filteredTurns = useMemo(() => {
		if (filter === "all" && needle.length === 0) return turns;
		return turns
			.map((turn) => ({
				...turn,
				steps: turn.steps.filter((step) => matchesFilter(step, filter) && matchesQuery(step, needle)),
			}))
			.filter((turn) => turn.steps.length > 0);
	}, [turns, filter, needle]);
	const visibleSteps = filteredTurns.reduce((sum, turn) => sum + turn.steps.length, 0);

	if (current === undefined) {
		return (
			<div className={embedded ? "trace-embedded-empty" : "page-empty"}>
				<ListTreeIcon size={22} />
				<p>{t("先打开一个会话")}</p>
			</div>
		);
	}

	const statsText = t("{turns} 回合 · {steps} 步", {
		turns: filteredTurns.length,
		steps: visibleSteps,
	});

	const viewToggle = (
		<div className="view-toggle">
			<button className={viewMode === "graph" ? "is-active" : ""} onClick={() => setViewMode("graph")}>
				{t("图谱")}
			</button>
			<button className={viewMode === "list" ? "is-active" : ""} onClick={() => setViewMode("list")}>
				{t("列表")}
			</button>
		</div>
	);

	const refreshButton = (
		<button
			className="icon-button"
			data-tooltip={t("刷新")}
			aria-label={t("刷新")}
			onClick={() => setVersion((value) => value + 1)}
		>
			<RefreshIcon size={16} />
		</button>
	);

	const fullScreenButton = (
		<button
			className="icon-button"
			data-tooltip={t("全屏查看")}
			aria-label={t("全屏查看")}
			onClick={() => {
				if (onToggleFullscreen !== undefined) {
					onToggleFullscreen();
					return;
				}
				dispatch({
					type: "page",
					page: "trace",
					focus: {
						kind: "trace",
						filter,
						query,
						viewMode,
						...(selection === undefined ? {} : { turnId: selection.turn.id, stepId: selection.step.id }),
					},
				});
			}}
		>
			<MaximizeIcon size={15} />
		</button>
	);

	const toolbar = (
		<div className="trace-toolbar">
			<div className="trace-filters">
				{TRACE_FILTERS.map((item) => (
					<button
						type="button"
						key={item}
						className={`filter-chip ${filter === item ? "is-active" : ""}`}
						onClick={() => setFilter(item)}
					>
						{t(FILTER_LABELS[item])}
					</button>
				))}
			</div>
			<div className="trace-search">
				<input
					type="search"
					value={query}
					placeholder={t("搜索步骤、参数或结果")}
					aria-label={t("搜索轨迹")}
					onChange={(event) => setQuery(event.target.value)}
				/>
				{searchOpen ? (
					<button
						type="button"
						className="icon-button icon-close"
						aria-label={t("清除搜索")}
						onClick={() => setQuery("")}
					>
						<XIcon size={13} />
					</button>
				) : null}
			</div>
		</div>
	);

	const notice = error !== undefined ? <div className="inline-notice notice-error">{error}</div> : null;

	const listBody = (
		<div className="trace-list">
			{loading && turns.length === 0 ? <div className="side-empty">{t("正在载入轨迹…")}</div> : null}
			{!loading && turns.length === 0 ? <div className="side-empty">{t("当前会话还没有可展示的轨迹")}</div> : null}
			{!loading && turns.length > 0 && filteredTurns.length === 0 ? (
				<div className="side-empty">{t("没有匹配的轨迹步骤")}</div>
			) : null}
			{filteredTurns.map((turn) => (
				<div className="trace-turn" key={turn.id}>
					<div className="trace-turn-head">
						<span className="turn-index">{t("第 {index} 轮", { index: turn.index })}</span>
						<span className="turn-prompt">{firstLine(turn.prompt || t("(无输入)"), 90)}</span>
						<small>{relativeTime(turn.startedAt)}</small>
					</div>
					{viewMode === "graph" ? (
						<TraceGraph turn={turn} selection={selection} query={needle} onSelect={(step) => chooseStep(turn, step)} />
					) : (
						<div className="trace-steps">
							{turn.steps.map((step) => (
								<StepRow
									key={step.id}
									step={step}
									query={needle}
									selected={selection?.step.id === step.id && selection.turn.id === turn.id}
									onSelect={() => chooseStep(turn, step)}
								/>
							))}
						</div>
					)}
				</div>
			))}
		</div>
	);

	const detailBody = (
		<div className="trace-detail">
			{selection === undefined ? (
				<div className="page-empty">
					<ListTreeIcon size={20} />
					<p>{t("选择一步查看详情")}</p>
				</div>
			) : (
				<>
					<div className="trace-detail-head">
						{embedded ? (
							<button
								type="button"
								className="ghost-button small trace-back"
								onClick={() => {
									if (summarySingle) {
										setSummarySingle(false);
										setDetailOpen(false);
									} else {
										setDetailOpen(false);
									}
								}}
							>
								<ChevronLeftIcon size={14} />
								{summarySingle ? t("查看全部") : t("返回列表")}
							</button>
						) : null}
						<span className={`trace-tag lane-${laneOf(selection.step.kind)}`}>{tagOf(selection.step.kind)}</span>
						<h3>{highlight(summarizeTraceStep(selection.step), needle)}</h3>
						<span className={`status-pill status-${selection.step.status}`}>{statusLabel(selection.step.status)}</span>
						{selection.turn.anchorSeq !== undefined ? (
							<button
								type="button"
								className="ghost-button small"
								data-tooltip={t("跳到对话中这一回合")}
								onClick={() => {
									onLocateInConversation?.();
									dispatch({
										type: "page",
										page: "chat",
										focus: {
											kind: "turn",
											sessionId: current.meta.id,
											turnKey: `turn-${selection.turn.anchorSeq}`,
										},
									});
								}}
							>
								{t("定位到对话")}
							</button>
						) : null}
					</div>
					<div className="trace-meta">
						<span>{t("第 {index} 轮", { index: selection.turn.index })}</span>
						{selection.step.tool !== undefined ? <span>{selection.step.tool}</span> : null}
						{selection.step.risk !== undefined ? <span>{riskText(selection.step.risk)}</span> : null}
						{selection.step.ts !== undefined ? (
							<span>{new Date(selection.step.ts).toLocaleString(currentLocale())}</span>
						) : null}
						{selection.step.durationMs !== undefined ? <span>{formatDuration(selection.step.durationMs)}</span> : null}
					</div>
					{selection.step.args !== undefined ? (
						<div className="detail-block">
							<div className="detail-label">{t("输入")}</div>
							<pre>{highlight(selection.step.args, needle)}</pre>
						</div>
					) : null}
					{selection.step.result !== undefined ? (
						<div className="detail-block">
							<div className="detail-label">{t("输出")}</div>
							<pre className={selection.step.status === "error" ? "is-error" : ""}>
								{highlight(selection.step.result, needle)}
							</pre>
						</div>
					) : null}
				</>
			)}
		</div>
	);

	// 面板窄屏：紧凑头部 + 单栏列表/详情切换，避免左右分栏挤压可读性。
	if (embedded) {
		return (
			<div className="trace-page is-embedded">
				<div className="trace-embedded-head">
					{detailOpen ? (
						<span className="trace-embedded-title">{t("步骤详情")}</span>
					) : (
						<>
							{viewToggle}
							<span className="trace-stats">{statsText}</span>
						</>
					)}
					<span className="trace-embedded-tools">
						{refreshButton}
						{fullScreenButton}
					</span>
				</div>
				{notice}
				{summarySingle ? null : toolbar}
				<div className="trace-body">{detailOpen ? detailBody : listBody}</div>
			</div>
		);
	}

	return (
		<div className="trace-page">
			<PageHeader
				title={t("执行轨迹")}
				subtitle={t("按回合展开模型请求、工具调用、审批与文件变更；事件流是唯一事实源。")}
				actions={
					<>
						{viewToggle}
						<span className="trace-stats">{statsText}</span>
						{refreshButton}
					</>
				}
			/>
			{notice}
			{toolbar}
			<div className="trace-body">
				{listBody}
				{detailBody}
			</div>
		</div>
	);
}

/** 列表视图的单步行。 */
function StepRow({
	step,
	query,
	selected,
	onSelect,
}: {
	readonly step: TraceStep;
	readonly query: string;
	readonly selected: boolean;
	readonly onSelect: () => void;
}): JSX.Element {
	return (
		<button className={`trace-step lane-${laneOf(step.kind)} ${selected ? "is-selected" : ""}`} onClick={onSelect}>
			<span className={`trace-dot status-${step.status}`} />
			<span className="trace-tag">{tagOf(step.kind)}</span>
			<span className="trace-title">{highlight(summarizeTraceStep(step), query)}</span>
			{step.durationMs !== undefined ? <small>{formatDuration(step.durationMs)}</small> : null}
		</button>
	);
}

/**
 * 图谱视图：把一个回合的步骤渲染为带连接线的流程链。
 * 节点按 lane 分色，tool/approval/subagent 等归入工具泳道，自上而下按时间顺序串联。
 * 无图库依赖，连线由 CSS 绘制。
 */
function TraceGraph({
	turn,
	selection,
	query,
	onSelect,
}: {
	readonly turn: TraceTurn;
	readonly selection: Selection | undefined;
	readonly query: string;
	readonly onSelect: (step: TraceStep) => void;
}): JSX.Element {
	if (turn.steps.length === 0) return <div className="trace-graph-empty">{tr("本回合没有步骤")}</div>;
	return (
		<div className="trace-graph">
			{turn.steps.map((step, index) => {
				const selected = selection?.step.id === step.id && selection.turn.id === turn.id;
				return (
					<div className="graph-row" key={step.id}>
						<div className={`graph-lane lane-${laneOf(step.kind)}`}>{tagOf(step.kind)}</div>
						<div className="graph-connector" aria-hidden="true">
							<span className={`trace-dot status-${step.status}`} />
							{index < turn.steps.length - 1 ? <span className="graph-line" /> : null}
						</div>
						<button className={`graph-node ${selected ? "is-selected" : ""}`} onClick={() => onSelect(step)}>
							<span className="graph-node-title">{highlight(summarizeTraceStep(step), query)}</span>
							<span className="graph-node-meta">
								{step.tool !== undefined ? <span className="graph-tool">{step.tool}</span> : null}
								{step.status !== "ok" ? (
									<span className={`status-pill status-${step.status}`}>{statusLabel(step.status)}</span>
								) : null}
								{step.durationMs !== undefined ? <small>{formatDuration(step.durationMs)}</small> : null}
							</span>
						</button>
					</div>
				);
			})}
		</div>
	);
}

function tagOf(kind: TraceStep["kind"]): string {
	switch (kind) {
		case "llm":
			return tr("模型");
		case "tool":
			return tr("工具");
		case "approval":
			return tr("审批");
		case "subagent":
			return tr("任务");
		case "file":
			return tr("文件");
		case "compaction":
			return tr("上下文");
		case "error":
			return tr("错误");
		case "system":
			return tr("系统");
	}
}

function statusLabel(status: TraceStep["status"]): string {
	switch (status) {
		case "ok":
			return tr("成功");
		case "error":
			return tr("失败");
		case "blocked":
			return tr("已拦截");
		case "running":
			return tr("运行中");
		case "pending":
			return tr("等待中");
	}
}

function laneOf(kind: TraceStep["kind"]): "input" | "model" | "tools" | "system" {
	if (kind === "llm") return "model";
	if (kind === "tool" || kind === "subagent" || kind === "approval") return "tools";
	if (kind === "file" || kind === "compaction") return "input";
	return "system";
}
