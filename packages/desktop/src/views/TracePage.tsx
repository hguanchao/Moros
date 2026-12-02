import { useEffect, useState, type JSX } from "react";

import type { TraceStep, TraceTurn } from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { firstLine, formatDuration, relativeTime } from "../utils/format.ts";
import { riskText } from "../utils/labels.ts";
import { ListTreeIcon, RefreshIcon } from "../components/Icons.tsx";
import { PageHeader } from "../components/PageHeader.tsx";
import { useApp } from "../store/state.tsx";
import { useDebouncedValue } from "../hooks/use-debounced.ts";
import { useT, t as tr, currentLocale } from "../i18n/index.tsx";

interface Selection {
	readonly turn: TraceTurn;
	readonly step: TraceStep;
}

export function TracePage(): JSX.Element {
	const { state } = useApp();
	const t = useT();
	const current = state.current;
	const [turns, setTurns] = useState<readonly TraceTurn[]>([]);
	const [selection, setSelection] = useState<Selection | undefined>(undefined);
	const [error, setError] = useState<string | undefined>(undefined);
	const [version, setVersion] = useState(0);
	const [viewMode, setViewMode] = useState<"graph" | "list">("graph");
	const eventCount = current === undefined ? 0 : (state.events[current.meta.id]?.length ?? 0);
	// 事件流稳定 300ms 后再重读轨迹，避免每个工具事件都全量扫描历史。
	const debouncedEventCount = useDebouncedValue(eventCount, 300);

	useEffect(() => {
		if (current === undefined) {
			setTurns([]);
			return;
		}
		let cancelled = false;
		void (async () => {
			try {
				const result = await call(window.moros.traceGet(current.meta.id));
				if (cancelled) return;
				setTurns(result);
				setSelection((existing) => {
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
			}
		})();
		return () => {
			cancelled = true;
		};
	}, [current?.meta.id, debouncedEventCount, version]);

	if (current === undefined) {
		return (
			<div className="page-empty">
				<ListTreeIcon size={22} />
				<p>{t("先打开一个会话")}</p>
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
						<div className="view-toggle">
							<button className={viewMode === "graph" ? "is-active" : ""} onClick={() => setViewMode("graph")}>
								{t("图谱")}
							</button>
							<button className={viewMode === "list" ? "is-active" : ""} onClick={() => setViewMode("list")}>
								{t("列表")}
							</button>
						</div>
						<span className="trace-stats">
							{t("{turns} 回合 · {steps} 步", {
								turns: turns.length,
								steps: turns.reduce((sum, turn) => sum + turn.steps.length, 0),
							})}
						</span>
						<button
							className="icon-button"
							data-tooltip={t("刷新")}
							aria-label={t("刷新")}
							onClick={() => setVersion((value) => value + 1)}
						>
							<RefreshIcon size={16} />
						</button>
					</>
				}
			/>
			{error !== undefined ? <div className="inline-notice notice-error">{error}</div> : null}
			<div className="trace-body">
				<div className="trace-list">
					{turns.length === 0 ? <div className="side-empty">{t("当前会话还没有可展示的轨迹")}</div> : null}
					{turns.map((turn) => (
						<div className="trace-turn" key={turn.id}>
							<div className="trace-turn-head">
								<span className="turn-index">Turn {turn.index}</span>
								<span className="turn-prompt">{firstLine(turn.prompt || t("(无输入)"), 90)}</span>
								<small>{relativeTime(turn.startedAt)}</small>
							</div>
							{viewMode === "graph" ? (
								<TraceGraph turn={turn} selection={selection} onSelect={(step) => setSelection({ turn, step })} />
							) : (
								<div className="trace-steps">
									{turn.steps.map((step) => (
										<StepRow
											key={step.id}
											step={step}
											selected={selection?.step.id === step.id && selection.turn.id === turn.id}
											onSelect={() => setSelection({ turn, step })}
										/>
									))}
								</div>
							)}
						</div>
					))}
				</div>
				<div className="trace-detail">
					{selection === undefined ? (
						<div className="page-empty">
							<ListTreeIcon size={20} />
							<p>{t("选择一步查看详情")}</p>
						</div>
					) : (
						<>
							<div className="trace-detail-head">
								<span className={`trace-tag lane-${laneOf(selection.step.kind)}`}>{tagOf(selection.step.kind)}</span>
								<h3>{selection.step.title}</h3>
								<span className={`status-pill status-${selection.step.status}`}>{selection.step.status}</span>
							</div>
							<div className="trace-meta">
								<span>Turn {selection.turn.index}</span>
								{selection.step.tool !== undefined ? <span>{selection.step.tool}</span> : null}
								{selection.step.risk !== undefined ? <span>{riskText(selection.step.risk)}</span> : null}
								{selection.step.ts !== undefined ? (
									<span>{new Date(selection.step.ts).toLocaleString(currentLocale())}</span>
								) : null}
								{selection.step.durationMs !== undefined ? (
									<span>{formatDuration(selection.step.durationMs)}</span>
								) : null}
							</div>
							{selection.step.args !== undefined ? (
								<div className="detail-block">
									<div className="detail-label">{t("输入")}</div>
									<pre>{selection.step.args}</pre>
								</div>
							) : null}
							{selection.step.result !== undefined ? (
								<div className="detail-block">
									<div className="detail-label">{t("输出")}</div>
									<pre className={selection.step.status === "error" ? "is-error" : ""}>{selection.step.result}</pre>
								</div>
							) : null}
						</>
					)}
				</div>
			</div>
		</div>
	);
}

/** 列表视图的单步行。 */
function StepRow({
	step,
	selected,
	onSelect,
}: {
	readonly step: TraceStep;
	readonly selected: boolean;
	readonly onSelect: () => void;
}): JSX.Element {
	return (
		<button className={`trace-step lane-${laneOf(step.kind)} ${selected ? "is-selected" : ""}`} onClick={onSelect}>
			<span className={`trace-dot status-${step.status}`} />
			<span className="trace-tag">{tagOf(step.kind)}</span>
			<span className="trace-title">{step.title}</span>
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
	onSelect,
}: {
	readonly turn: TraceTurn;
	readonly selection: Selection | undefined;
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
							<span className="graph-node-title">{step.title}</span>
							<span className="graph-node-meta">
								{step.tool !== undefined ? <span className="graph-tool">{step.tool}</span> : null}
								{step.status !== "ok" ? (
									<span className={`status-pill status-${step.status}`}>{step.status}</span>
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
			return "MODEL";
		case "tool":
			return "TOOL";
		case "approval":
			return "APPROVAL";
		case "subagent":
			return "TASK";
		case "file":
			return "FILE";
		case "compaction":
			return "CONTEXT";
		case "error":
			return "ERROR";
		case "system":
			return "SYSTEM";
	}
}

function laneOf(kind: TraceStep["kind"]): "input" | "model" | "tools" | "system" {
	if (kind === "llm") return "model";
	if (kind === "tool" || kind === "subagent" || kind === "approval") return "tools";
	if (kind === "file" || kind === "compaction") return "input";
	return "system";
}
