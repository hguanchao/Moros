import { memo, type JSX } from "react";

import type { SpecStage } from "@moros/core";
import type { PlanPreviewInput } from "../shared/contract.ts";
import type { HistoricalUserMessage } from "../utils/user-message-edit.ts";
import type { FeedbackRating } from "../utils/message-actions.ts";
import type { InlineNotice } from "../store/state.tsx";
import { CircleAlertIcon, ClockIcon } from "./Icons.tsx";
import { EmptyBrand } from "./EmptyBrand.tsx";
import { useI18n } from "../i18n/index.tsx";
import type { TurnView, WorkStepsConfig } from "../utils/transcript-timeline.ts";
import { BlockList, UserMessage } from "./TranscriptBlocks.tsx";

export * from "../utils/transcript-timeline.ts";

export interface TranscriptProps {
	readonly turns: readonly TurnView[];
	/** 当前会话 id，用于按需读取历史图片附件。 */
	readonly sessionId?: string;
	readonly planning: boolean;
	/** 当前待批准计划的 seq：它在输入框位置显示，不在对话流重复渲染。 */
	readonly activePlanSeq?: number | undefined;
	/** 进行中 spec 的当前阶段；没有 spec 时为 undefined。 */
	readonly specStage?: SpecStage | undefined;
	/** 当前阶段最后一份提交的 seq；只有它显示批准/修改按钮。 */
	readonly specSeq?: number | undefined;
	readonly running: boolean;
	/** 当前会话是否有待处理的审批卡：运行状态行据此显示「等待批准」而不是「正在调用工具」。 */
	readonly approvalPending?: boolean;
	/** 工作步骤展示与折叠设置；缺省时按默认值渲染。 */
	readonly workSteps?: WorkStepsConfig;
	/** 每条消息的当前反馈（按 llm.response 的 seq 索引）。 */
	readonly feedbacks?: Readonly<Record<number, FeedbackRating>>;
	readonly onFeedback?: (seq: number, rating: "up" | "down" | "none") => void;
	/** 当前工作区根，用于拼接文件完整路径的悬停提示。 */
	readonly projectRoot?: string;
	/** 点击计划卡 / 计划记录的虚线框：在右侧面板打开 Markdown 预览。 */
	readonly onOpenPlan?: (input: PlanPreviewInput) => void;
	/** 点击回答下方的来源卡：在右侧工作台「来源」页定位到该来源。 */
	readonly onOpenSource?: (sourceId: string) => void;
	/** 点击变更卡的 Review：在右侧工作台打开「变更」页。 */
	readonly onOpenChanges?: () => void;
	/** 批准当前规格阶段：内核落盘并推进，指令由宿主作为下一条用户消息发出。 */
	readonly onApproveSpec: () => void;
	readonly onReviseSpec: () => void;
	/** 将历史输入回填到底部 Composer。 */
	readonly onEditUserMessage?: ((input: HistoricalUserMessage) => void) | undefined;
	/** 当前是否允许编辑历史输入（会话空闲且无排队消息）；false 时不显示编辑入口。 */
	readonly canEditUserMessage?: boolean;
	/** 会话级提示（过程性警告），与消息条同源：只在这里留档，错误走输入框上方的消息条。 */
	readonly notices?: readonly InlineNotice[];
	/** 被停止回合的「继续」入口：由宿主恢复上下文重发请求，不追加新输入。 */
	readonly onRetry?: (() => void) | undefined;
}

/** 工作步骤设置的默认值，与 core 的 ConfigSchema.ui 默认值一致。 */
const DEFAULT_WORK_STEPS: WorkStepsConfig = {
	detailLevel: "standard",
	collapseTiming: "afterAnswer",
	collapsedReplies: "all",
	codeWorkspace: true,
};

interface TurnProps {
	readonly turn: TurnView;
	readonly sessionId: string | undefined;
	/** 是否最后一个且会话运行中：过程平铺、状态行只在这一轮显示。 */
	readonly active: boolean;
	/** 当前是否最后一个回合：中止分隔线的「继续」入口只在最后一轮有效。 */
	readonly last: boolean;
	readonly running: boolean;
	readonly planning: boolean;
	/** 当前待批准计划的 seq；它在输入框位置显示，不在对话流重复渲染。 */
	readonly activePlanSeq: number | undefined;
	/** 进行中 spec 的当前阶段；没有 spec 时为 undefined。 */
	readonly specStage: SpecStage | undefined;
	/** 当前阶段最后一份提交的 seq；只有它显示批准/修改按钮。 */
	readonly specSeq: number | undefined;
	readonly approvalPending: boolean;
	readonly workSteps: WorkStepsConfig;
	readonly feedbacks: Readonly<Record<number, FeedbackRating>>;
	readonly projectRoot: string | undefined;
	readonly onFeedback: ((seq: number, rating: "up" | "down" | "none") => void) | undefined;
	readonly onOpenPlan: ((input: PlanPreviewInput) => void) | undefined;
	readonly onOpenSource: ((sourceId: string) => void) | undefined;
	readonly onOpenChanges: (() => void) | undefined;
	readonly onApproveSpec: () => void;
	readonly onReviseSpec: () => void;
	readonly onEditUserMessage: ((input: HistoricalUserMessage) => void) | undefined;
	readonly canEditUserMessage: boolean;
	readonly onRetry?: (() => void) | undefined;
}

/**
 * 单个回合。memo 让已完成回合在流式增量、输入框编辑和滚动状态变化时跳过重渲染，
 * 长会话下只有变化中的最后一轮需要重新构建 BlockList。
 *
 * 内部订阅一次语言 context：`tr` 是模块级函数，memo 会挡住父级重渲染，
 * 语言切换必须由 context 直接触发本组件重渲染才能更新文案。
 */
const Turn = memo(function Turn({
	turn,
	sessionId,
	active,
	last,
	running,
	planning,
	activePlanSeq,
	specStage,
	specSeq,
	approvalPending,
	workSteps,
	feedbacks,
	projectRoot,
	onFeedback,
	onOpenPlan,
	onOpenSource,
	onOpenChanges,
	onApproveSpec,
	onReviseSpec,
	onEditUserMessage,
	canEditUserMessage,
	onRetry,
}: TurnProps): JSX.Element {
	useI18n();
	return (
		<div className={`turn${turn.blocks.length === 0 ? " is-unanswered" : ""}`} id={turn.key}>
			{turn.prompt.length > 0 || turn.images > 0 ? (
				<UserMessage turn={turn} sessionId={sessionId} onEdit={onEditUserMessage} canEdit={canEditUserMessage} />
			) : null}
			<div className="assistant-column">
				<BlockList
					blocks={turn.blocks}
					sessionId={sessionId}
					{...(turn.durationMs === undefined ? {} : { durationMs: turn.durationMs })}
					{...(turn.startedTs === undefined ? {} : { startedTs: turn.startedTs })}
					planning={planning}
					activePlanSeq={activePlanSeq}
					specStage={specStage}
					specSeq={specSeq}
					running={running}
					workSteps={workSteps}
					feedbacks={feedbacks}
					{...(onFeedback === undefined ? {} : { onFeedback })}
					{...(projectRoot === undefined ? {} : { projectRoot })}
					isActive={active}
					runningHint={active}
					last={last}
					onRetry={onRetry}
					compacting={turn.compacting === true}
					approvalPending={approvalPending}
					{...(onOpenPlan === undefined ? {} : { onOpenPlan })}
					{...(onOpenSource === undefined ? {} : { onOpenSource })}
					{...(onOpenChanges === undefined ? {} : { onOpenChanges })}
					onApproveSpec={onApproveSpec}
					onReviseSpec={onReviseSpec}
				/>
			</div>
		</div>
	);
});

export function Transcript({
	turns,
	sessionId,
	planning,
	activePlanSeq,
	specStage,
	specSeq,
	running,
	approvalPending = false,
	workSteps = DEFAULT_WORK_STEPS,
	feedbacks = {},
	onFeedback,
	projectRoot,
	onOpenPlan,
	onOpenSource,
	onOpenChanges,
	onApproveSpec,
	onReviseSpec,
	onEditUserMessage,
	canEditUserMessage = true,
	notices = [],
	onRetry,
}: TranscriptProps): JSX.Element {
	// 显示分区：对话流末尾只留过程性警告；操作错误与运行错误在输入框上方的消息条里处理。
	if (turns.length === 0) {
		return (
			<div className="chat-empty">
				<EmptyBrand />
			</div>
		);
	}
	// 最后一轮还没有助手内容时，用户消息下方的悬停操作按钮会落进底部渐隐区：
	// 补一段尾部留白，让按钮完整显示在渐隐上方。
	const tailSpacer = turns.at(-1)?.blocks.length === 0;
	return (
		<>
			<div className="turns">
				{turns.map((turn, index) => {
					const active = running && index === turns.length - 1;
					return (
						<Turn
							key={turn.key}
							turn={turn}
							sessionId={sessionId}
							active={active}
							last={index === turns.length - 1}
							running={running}
							planning={planning}
							activePlanSeq={activePlanSeq}
							specStage={specStage}
							specSeq={specSeq}
							// 审批状态只影响活跃回合的运行状态行；否则审批卡出现会让所有历史回合重渲染。
							approvalPending={active && approvalPending}
							workSteps={workSteps}
							feedbacks={feedbacks}
							projectRoot={projectRoot}
							onFeedback={onFeedback}
							onOpenPlan={onOpenPlan}
							onOpenSource={onOpenSource}
							onOpenChanges={onOpenChanges}
							onApproveSpec={onApproveSpec}
							onReviseSpec={onReviseSpec}
							onEditUserMessage={onEditUserMessage}
							canEditUserMessage={canEditUserMessage}
							onRetry={onRetry}
						/>
					);
				})}
				{notices.length === 0 ? null : (
					<div className="chat-notices">
						{notices.map((notice, index) => (
							<div className={`inline-notice notice-${notice.tone}`} key={`chat-notice-${index}`}>
								{notice.tone === "error" ? <CircleAlertIcon size={13} /> : <ClockIcon size={13} />}
								<span>{notice.text}</span>
							</div>
						))}
					</div>
				)}
			</div>
			{tailSpacer ? <div className="transcript-tail-spacer" aria-hidden="true" /> : null}
		</>
	);
}
