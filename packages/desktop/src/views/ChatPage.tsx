import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type Dispatch,
	type JSX,
	type PointerEvent as ReactPointerEvent,
} from "react";

import { MAX_PANEL_WIDTH, MIN_PANEL_WIDTH, type ApprovalCard } from "../shared/contract.ts";
import type { EventRecord } from "@moros/core/events/schema.ts";
import { call, errorMessage } from "../api/api.ts";
import { Composer } from "../components/Composer.tsx";
import { EmptyBrand } from "../components/EmptyBrand.tsx";
import { workspaceTarget, workspaceTargetsMatch } from "../utils/workspace.ts";
import { displayPath, fileName } from "../utils/format.ts";
import { approvalReasonText, displaySessionTitle, riskText } from "../utils/labels.ts";
import { resolveFeedbacks } from "../utils/message-actions.ts";
import { prepareUserMessageImages, type HistoricalUserMessage } from "../utils/user-message-edit.ts";
import { parseUserPrompt } from "../utils/user-prompt.ts";
import { useExitingItems } from "../hooks/use-exiting.ts";
import {
	ArrowDownIcon,
	CircleAlertIcon,
	CircleQuestionIcon,
	ChevronDownIcon,
	PanelRightIcon,
	SearchIcon,
	SparklesIcon,
	XIcon,
} from "../components/Icons.tsx";
import { Markdown } from "../components/Markdown.tsx";
import { ConversationPanel } from "../components/ConversationPanel.tsx";
import { ConversationSearch } from "../components/ConversationSearch.tsx";
import { canEditUserMessages, useApp, type Action } from "../store/state.tsx";
import type { DraftQuote } from "../store/draft.ts";
import { useDesktopActions } from "../hooks/actions.ts";
import {
	applyLiveState,
	buildTimelineBase,
	currentSubagentGroup,
	currentTodoView,
	Transcript,
	type WorkStepsConfig,
} from "../components/Transcript.tsx";
import { TURN_WINDOW_INITIAL, TURN_WINDOW_STEP, windowSizeForTurn, windowTurns } from "../utils/turn-window.ts";
import { SubagentCapsule } from "../components/SubagentCapsule.tsx";
import { TodoPanel } from "../components/TodoPanel.tsx";
import { SelectionQuote } from "../components/SelectionQuote.tsx";
import { clampPanelToViewport } from "../utils/layout.ts";
import { useT } from "../i18n/index.tsx";

const IMPLEMENTATION_PREFIX = "Implement this plan:\n\n";
const IMPLEMENTATION_SUFFIX = "\n\nRe-read the files you need before changing them.";

/** 距底部多少像素内算「贴底」：进入该范围恢复自动跟随，超出则不再把视图拽回底部。 */
const STICK_THRESHOLD_PX = 80;
/** 滚动到距顶部多少像素内时自动加载更早的回合。 */
const LOAD_EARLIER_THRESHOLD_PX = 240;

/** 最近一条 user.input 的 seq：发送新消息时据此强制回到底部（事件可能成批到达）。 */
function lastUserInputSeqOf(events: readonly EventRecord[]): number | undefined {
	for (let index = events.length - 1; index >= 0; index -= 1) {
		const event = events[index];
		if (event !== undefined && event.type === "user.input") return event.seq;
	}
	return undefined;
}

export function ChatPage(): JSX.Element {
	const { state, dispatch } = useApp();
	const actions = useDesktopActions();
	const t = useT();
	const current = state.current;
	const project = state.project;
	const scrollRef = useRef<HTMLDivElement | null>(null);
	const stickToBottom = useRef(true);
	/** 上次贴底时的 scrollTop：用来区分「用户在往上翻」和「内容变高把底部推远了」。 */
	const pinnedTop = useRef(0);
	/** 已经为用户发送而强制贴过底的事件 seq，避免同一事件在增量重渲染里反复强制。 */
	const forcedSeq = useRef<number | undefined>(undefined);
	/** 滚动事件的 rAF 合并句柄；每帧最多处理一次。 */
	const scrollFrame = useRef<number | undefined>(undefined);
	/** 用户向上滚动离开底部时显示「回到底部」按钮。 */
	const [showScrollBottom, setShowScrollBottom] = useState(false);
	/** 当前渲染的回合窗口大小：只渲染最近 N 轮，向上滚动时分批放量。 */
	const [turnWindow, setTurnWindow] = useState(TURN_WINDOW_INITIAL);
	/** 窗口提交后要做的一次性动作：恢复视口锚点，或跳转到搜索目标。 */
	const pendingWindow = useRef<{ readonly anchor?: number; readonly jump?: string } | undefined>(undefined);
	/** 更早事件是否正在加载，避免同一帧的多次滚动重复请求。 */
	const olderLoading = useRef(false);
	/** 上一次滚动位置：只在用户向上滚动时自动加窗，避免“回到底部”的平滑滚动触发加载。 */
	const lastScrollTop = useRef(0);
	/** 标题栏：对话搜索与右侧面板的开合状态。 */
	const [searchOpen, setSearchOpen] = useState(false);
	const [searchQuery, setSearchQuery] = useState("");
	const [panelOpen, setPanelOpen] = useState(false);

	// 窗口收窄时自动收窄右侧面板，与侧栏一起为对话区保底；放大不自动放宽。
	useEffect(() => {
		const apply = (): void => {
			const next = clampPanelToViewport(
				state.panelWidth,
				window.innerWidth,
				panelOpen,
				state.sidebarWidth,
				state.sidebarOpen,
			);
			if (next === undefined) return;
			dispatch({ type: "panel-width", width: next });
			void call(window.moros.panelSetWidth(next)).catch((error: unknown) => {
				console.warn(`[moros] 无法保存面板宽度：${errorMessage(error)}`);
			});
		};
		apply();
		window.addEventListener("resize", apply);
		return () => window.removeEventListener("resize", apply);
	}, [state.panelWidth, state.sidebarWidth, state.sidebarOpen, panelOpen, dispatch]);

	const events = current === undefined ? [] : (state.events[current.meta.id] ?? []);
	const oldestEventSeq = events[0]?.seq;
	const hasOlderEvents = current !== undefined && (state.eventCursors[current.meta.id]?.hasOlder ?? false);
	const lastEventSeq = events.at(-1)?.seq;
	/** 最近一条用户输入：发出新消息时据此强制回到底部。 */
	const lastUserInputSeq = lastUserInputSeqOf(events);
	const live = current === undefined ? undefined : (state.live[current.meta.id] ?? current.live);
	const subagents = current === undefined ? {} : (state.subagents[current.meta.id] ?? {});
	const inlineNotices = current === undefined ? [] : (state.inlineNotices[current.meta.id] ?? []);
	// 工作步骤展示设置来自全局 ui 配置；缺省值由 Transcript 的 DEFAULT_WORK_STEPS 兜底。
	// 必须 memo：对象每次新建会让 memo 化的回合在无关重渲染时全部失效。
	const uiConfig = state.settings?.config.ui;
	const workSteps = useMemo<WorkStepsConfig | undefined>(
		() =>
			uiConfig === undefined
				? undefined
				: {
						detailLevel: uiConfig.workStepDetail,
						collapseTiming: uiConfig.collapseTiming,
						collapsedReplies: uiConfig.collapsedReplies,
					},
		[uiConfig?.workStepDetail, uiConfig?.collapseTiming, uiConfig?.collapsedReplies],
	);
	// 已完成回合只随事件流重建；流式增量只克隆受影响的最后一条回合与工具块。
	const baseTurns = useMemo(() => buildTimelineBase(events, t), [events, t]);
	const turns = useMemo(
		() => (live === undefined ? baseTurns : applyLiveState(baseTurns, live, subagents)),
		[baseTurns, live, subagents],
	);
	// 只渲染最近 N 轮：长会话的 DOM/React 工作量不随历史线性增长；
	// 向上滚到顶或点按钮时按 TURN_WINDOW_STEP 放量，并保持视口位置。
	const visibleTurns = useMemo(() => windowTurns(turns, turnWindow), [turns, turnWindow]);
	const hasEarlierTurns = visibleTurns.length < turns.length;
	// 当前未收尾任务列表（底部常驻面板）；已收尾的由 TodoCard 落入对话流。
	const currentTodo = useMemo(() => currentTodoView(turns), [turns]);
	// 当前轮仍在运行的子代理组（胶囊显示）；已收尾的由对话流 SubagentGroupView 接手。
	const currentSubagent = useMemo(() => currentSubagentGroup(turns), [turns]);
	// 反馈状态由事件流还原（唯一事实源），随事件推送自动刷新。
	const feedbacks = useMemo(() => resolveFeedbacks(events), [events]);
	const handleQuote = useCallback(
		(text: string, span?: { start: number; end: number; sourceSeq?: number }): void => {
			// 登记引用 chip（编辑器会把 draft.quotes 重建为真正的 chip 节点，正文不含显示文字）。
			const display = t("引用：{text}", { text: text.replace(/\s+/g, " ").trim().slice(0, 10) });
			dispatch({
				type: "draft-quote-added",
				quote: {
					id: crypto.randomUUID(),
					text,
					display,
					...(span?.sourceSeq === undefined ? {} : { sourceSeq: span.sourceSeq }),
				},
			});
			document.querySelector<HTMLElement>(".composer .composer-input")?.focus();
		},
		[dispatch, t],
	);
	// 会话视图对象在流式输出时每个 token 都会换新（current.live 更新），
	// 依赖 current 的回调必须走稳定包装，否则 memo 化的历史回合会被全部重新渲染。
	const handleFeedback = useStableCallback((seq: number, rating: "up" | "down" | "none"): void => {
		if (current === undefined) return;
		void call(window.moros.messageFeedback(current.meta.id, seq, rating)).catch((error: unknown) =>
			console.error(errorMessage(error)),
		);
	});
	const exitingApprovals = useExitingItems(state.approvals, approvalKey);
	const approvalSlots = [
		...state.approvals.map((card) => ({ card, leaving: false })),
		...exitingApprovals.map((card) => ({ card, leaving: true })),
	];
	const isDraftPrepared =
		state.draftWorkspace !== undefined &&
		workspaceTargetsMatch(state.draftWorkspace, workspaceTarget(state.draft.project), state.app?.platform ?? "win32");
	const trustBlocked =
		(current !== undefined || isDraftPrepared) && project?.trust.required === true && project.trust.decision === null;
	// 只从后往前找最后一张计划卡：flatMap/filter 会在每个流式 token 上重建整份块数组。
	const activePlan = useMemo(() => {
		for (let turnIndex = turns.length - 1; turnIndex >= 0; turnIndex -= 1) {
			const blocks = turns[turnIndex]!.blocks;
			for (let blockIndex = blocks.length - 1; blockIndex >= 0; blockIndex -= 1) {
				const block = blocks[blockIndex]!;
				if (block.kind === "plan") return block.text;
			}
		}
		return undefined;
	}, [turns]);

	useEffect(() => {
		stickToBottom.current = true;
		pinnedTop.current = 0;
		forcedSeq.current = undefined;
		pendingWindow.current = undefined;
		lastScrollTop.current = 0;
		setShowScrollBottom(false);
		setTurnWindow(TURN_WINDOW_INITIAL);
	}, [current?.meta.id]);

	useEffect(() => {
		const element = scrollRef.current;
		if (element === null) return undefined;
		// 自己刚发出一条消息：无条件回到底部（哪怕正在翻历史），否则新内容会落在视口下方
		if (lastUserInputSeq !== undefined && forcedSeq.current !== lastUserInputSeq) {
			forcedSeq.current = lastUserInputSeq;
			stickToBottom.current = true;
			setShowScrollBottom(false);
			const frame = requestAnimationFrame(() => {
				element.scrollTop = element.scrollHeight;
				pinnedTop.current = element.scrollTop;
			});
			return () => cancelAnimationFrame(frame);
		}
		if (!stickToBottom.current) return undefined;
		// 标记可能过期：内容变高（展开工具详情、代码块、图片解码）也会让「离底部距离」变大，
		// 但那不代表用户离开了底部。只有滚动位置确实比上次贴底时更靠上，才判定为用户在翻历史。
		if (element.scrollTop < pinnedTop.current - STICK_THRESHOLD_PX) {
			stickToBottom.current = false;
			setShowScrollBottom(true);
			return undefined;
		}
		const frame = requestAnimationFrame(() => {
			element.scrollTop = element.scrollHeight;
			pinnedTop.current = element.scrollTop;
		});
		return () => cancelAnimationFrame(frame);
	}, [lastEventSeq, lastUserInputSeq, live?.text, live?.reasoning, current?.meta.id]);

	/** 扩窗：记录提交后要做的动作，渲染完成再统一恢复视口或定位搜索目标。 */
	const growWindow = useCallback(
		(size: number, jump?: string): void => {
			const next = Math.min(turns.length, size);
			if (next <= turnWindow) return;
			const element = scrollRef.current;
			const anchor = jump === undefined && element !== null ? element.scrollHeight - element.scrollTop : undefined;
			pendingWindow.current = { ...(anchor === undefined ? {} : { anchor }), ...(jump === undefined ? {} : { jump }) };
			setTurnWindow(next);
		},
		[turnWindow, turns.length],
	);

	/** 向上加载一批更早的回合。 */
	const expandTurnWindow = useCallback((): void => {
		growWindow(turnWindow + TURN_WINDOW_STEP);
	}, [growWindow, turnWindow]);

	/** 窗口已覆盖全部已加载回合时，继续向后端取更早的一页事件。 */
	const loadOlder = useCallback((): void => {
		if (olderLoading.current || !hasOlderEvents || current === undefined || oldestEventSeq === undefined) return;
		const element = scrollRef.current;
		if (element === null) return;
		olderLoading.current = true;
		pendingWindow.current = { anchor: element.scrollHeight - element.scrollTop };
		void actions
			.loadOlderEvents(current.meta.id, oldestEventSeq)
			.catch((error: unknown) => {
				pendingWindow.current = undefined;
				console.error(`[moros] 无法加载更早消息：${errorMessage(error)}`);
			})
			.finally(() => {
				olderLoading.current = false;
				// 新回合插在时间线头部，窗口同步放宽才能看到它们。
				setTurnWindow((size) => size + TURN_WINDOW_STEP);
			});
	}, [actions, current, hasOlderEvents, oldestEventSeq]);

	useLayoutEffect(() => {
		const action = pendingWindow.current;
		if (action === undefined) return;
		pendingWindow.current = undefined;
		if (action.jump !== undefined) {
			scrollToTurn(action.jump);
			return;
		}
		const element = scrollRef.current;
		if (element === null || action.anchor === undefined) return;
		element.scrollTop = element.scrollHeight - action.anchor;
		pinnedTop.current = element.scrollTop;
	}, [turnWindow, oldestEventSeq]);

	// 窗口没填满视口时滚不到顶：先放窗口，窗口已全开则继续向后端取更早事件。
	useEffect(() => {
		const element = scrollRef.current;
		if (element === null) return;
		if (element.scrollHeight > element.clientHeight + 1) return;
		if (hasEarlierTurns) expandTurnWindow();
		else loadOlder();
	}, [hasEarlierTurns, turns.length, turnWindow, expandTurnWindow, loadOlder]);

	// 滚动事件每帧都会来：合并到下一帧再读布局，避免长会话里每来一个滚动事件
	// 都同步读 scrollHeight/clientHeight 并触发 setState。
	const handleScroll = useCallback((): void => {
		if (scrollFrame.current !== undefined) return;
		scrollFrame.current = requestAnimationFrame(() => {
			scrollFrame.current = undefined;
			const element = scrollRef.current;
			if (element === null) return;
			const atBottom = element.scrollHeight - element.scrollTop - element.clientHeight < STICK_THRESHOLD_PX;
			stickToBottom.current = atBottom;
			if (atBottom) pinnedTop.current = element.scrollTop;
			// 只在向上滚动时报到：点击「回到底部」的平滑滚动是向下滚，若按「不在底部」显示，
			// 按钮会在动画第一帧重新冒出来、滚到底又消失，表现为闪烁。
			const scrolledUp = element.scrollTop < lastScrollTop.current;
			lastScrollTop.current = element.scrollTop;
			if (atBottom) setShowScrollBottom(false);
			else if (scrolledUp) setShowScrollBottom(true);
			// 只在用户向上滚动到顶部附近时自动放量；平滑滚到底部（scrollTop 增大）不触发。
			if (scrolledUp && element.scrollTop < LOAD_EARLIER_THRESHOLD_PX) {
				if (hasEarlierTurns) expandTurnWindow();
				else loadOlder();
			}
		});
	}, [expandTurnWindow, hasEarlierTurns, loadOlder]);
	useEffect(
		() => () => {
			if (scrollFrame.current !== undefined) cancelAnimationFrame(scrollFrame.current);
		},
		[],
	);

	/** 动画滚动遵从系统的「减少动态效果」偏好。 */
	const scrollBehavior = (): ScrollBehavior =>
		window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";

	const scrollToBottom = (): void => {
		const element = scrollRef.current;
		if (element === null) return;
		element.scrollTo({ top: element.scrollHeight, behavior: scrollBehavior() });
		// 贴底基准取当前位置：动画途中若有新内容到达，不会因为「离 pinnedTop 很远」被误判成用户上翻。
		pinnedTop.current = element.scrollTop;
		stickToBottom.current = true;
		setShowScrollBottom(false);
	};

	/** 滚动到指定回合并短暂高亮。 */
	const scrollToTurn = (turnKey: string): void => {
		const target = document.getElementById(turnKey);
		if (target === null) return;
		target.scrollIntoView({ behavior: scrollBehavior(), block: "center" });
		target.classList.add("is-search-hit");
		window.setTimeout(() => target.classList.remove("is-search-hit"), 1600);
	};

	/** 搜索结果定位：目标在窗口外时先放量渲染，再滚动过去。 */
	const jumpToTurn = (turnKey: string): void => {
		const index = turns.findIndex((turn) => turn.key === turnKey);
		if (index < 0) return;
		const required = windowSizeForTurn(turns.length, index, turnWindow);
		if (required > turnWindow) {
			growWindow(required, turnKey);
			return;
		}
		scrollToTurn(turnKey);
	};

	const report = (error: unknown): void => {
		// 会话相关操作失败内联到当前会话对话流，不再弹浮动提示。
		if (current !== undefined) {
			dispatch({ type: "inline-notice", sessionId: current.meta.id, tone: "error", text: errorMessage(error) });
		} else {
			console.error(`[moros] ${errorMessage(error)}`);
		}
	};

	const approvePlan = useStableCallback((plan: string): void => {
		if (current === undefined) return;
		void (async () => {
			try {
				await call(window.moros.sessionSetPlan(false));
				await call(
					window.moros.chatSend({
						sessionId: current.meta.id,
						text: `${IMPLEMENTATION_PREFIX}${plan.trim()}${IMPLEMENTATION_SUFFIX}`,
					}),
				);
			} catch (error) {
				report(error);
			}
		})();
	});

	/** 继续修改计划：焦点回到输入框即可，草稿内容由用户自己编辑。 */
	const revisePlan = useStableCallback((): void => {
		if (activePlan === undefined) return;
		document.querySelector<HTMLElement>(".composer .composer-input")?.focus();
	});

	const beginMessageEdit = async (input: HistoricalUserMessage): Promise<void> => {
		if (current === undefined || state.messageEdit !== undefined || !canEditUserMessages(state)) return;
		const source = { sessionId: current.meta.id, inputSeq: input.inputSeq };
		const generation = state.draftGeneration + 1;
		dispatch({ type: "message-edit-start", source, generation: state.draftGeneration });
		try {
			const images =
				input.images.length === 0 ? [] : await prepareUserMessageImages(window.moros, source.sessionId, input.images);
			// 引用在历史里是协议文本，回填时还原成 chip，保证编辑框和当初输入时一致
			const prompt = parseUserPrompt(input.text);
			const quotes: DraftQuote[] = prompt.quotes.map((text) => ({
				id: crypto.randomUUID(),
				text,
				display: t("引用：{text}", { text: text.replace(/\s+/g, " ").trim().slice(0, 10) }),
			}));
			dispatch({ type: "message-edit-ready", text: prompt.text, images, quotes, generation });
		} catch (error) {
			dispatch({ type: "message-edit-cancel", generation, error: errorMessage(error) });
		}
	};
	const handleEditUserMessage = useStableCallback((input: HistoricalUserMessage): void => {
		void beginMessageEdit(input);
	});
	// 布尔值而不是回调：可编辑性每秒都在变（草稿、队列），回调换引用会让所有历史回合重渲染。
	const canEditUserMessage = state.messageEdit === undefined && canEditUserMessages(state);

	const dock = (
		<div className="composer-dock">
			{approvalSlots.map((slot) => (
				<ApprovalSlot key={slot.card.id} card={slot.card} leaving={slot.leaving} currentSessionId={current?.meta.id} />
			))}
			<div className="composer-capsules">
				<div className="composer-capsules-inner">
					<SubagentCapsule group={currentSubagent} running={current?.running === true} />
					<TodoPanel view={currentTodo} running={current?.running === true} />
					{showScrollBottom ? (
						<button
							className={`scroll-bottom-button ${current?.running === true ? "is-running" : ""}`}
							aria-label={t("回到底部")}
							data-tooltip={t("回到底部")}
							onClick={scrollToBottom}
						>
							<ArrowDownIcon size={17} />
						</button>
					) : null}
				</div>
			</div>
			<Composer key={state.draftGeneration} />
			{state.review !== undefined ? <ReviewModal /> : null}
		</div>
	);

	return (
		<div className={`chat-page ${current === undefined ? "is-new-task" : ""}`}>
			{current === undefined ? (
				<div className="new-task-stage">
					{state.loadError !== undefined ? (
						<div className="load-error" role="alert">
							<CircleAlertIcon size={16} />
							<span>{state.loadError}</span>
							<button className="ghost-button small" onClick={() => window.location.reload()}>
								{t("重试")}
							</button>
						</div>
					) : null}
					<EmptyBrand
						onExample={(text) => {
							dispatch({ type: "draft-text", text });
							document.querySelector<HTMLElement>(".composer .composer-input")?.focus();
						}}
					/>
					{dock}
				</div>
			) : (
				<div className="chat-stage">
					<div className="chat-column">
						<header className="main-bar">
							<div className="main-bar-inner">
								<div className="main-bar-left">
									<span className="conversation-title">{displaySessionTitle(current.meta.title)}</span>
									{current.readOnly === true ? <span className="pill warn">{t("只读")}</span> : null}
									{current.metrics.contextUsed > 0 ? (
										<span
											className="pill usage-pill"
											data-tooltip={t("上下文 {used} tokens · 缓存命中 {rate}% · 输入 {input} / 输出 {output}", {
												used: current.metrics.contextUsed.toLocaleString(),
												rate: (current.metrics.cacheHitRate * 100).toFixed(0),
												input: current.metrics.inputTokens.toLocaleString(),
												output: current.metrics.outputTokens.toLocaleString(),
											})}
										>
											{current.metrics.contextUsed.toLocaleString()} tok ·{" "}
											{t("{rate}% 缓存", { rate: (current.metrics.cacheHitRate * 100).toFixed(0) })}
										</span>
									) : null}
								</div>
								<div className="main-bar-right">
									<button
										className={`icon-button ${searchOpen ? "is-active" : ""}`}
										aria-label={t("搜索对话")}
										data-tooltip={t("搜索对话")}
										onClick={() => {
											setSearchOpen((open) => !open);
											setPanelOpen(false);
										}}
									>
										<SearchIcon size={16} />
									</button>
									<button
										className={`icon-button ${panelOpen ? "is-active" : ""}`}
										aria-label={t("会话面板")}
										data-tooltip={t("会话面板")}
										onClick={() => {
											setPanelOpen((open) => !open);
											setSearchOpen(false);
										}}
									>
										<PanelRightIcon size={16} />
									</button>
									{searchOpen ? (
										<div className="conversation-search-popover">
											<ConversationSearch
												events={events}
												query={searchQuery}
												onQueryChange={setSearchQuery}
												onJump={jumpToTurn}
												onClose={() => setSearchOpen(false)}
											/>
										</div>
									) : null}
								</div>
							</div>
						</header>
						<div className="conversation-shell">
							<div
								className="conversation"
								ref={scrollRef}
								onWheel={(event) => {
									// 用户主动上翻就立刻停止跟随：scroll 事件要晚一帧，期间正文增量
									// 触发的贴底会把刚翻上去的视图拽回去
									if (event.deltaY < 0 && event.currentTarget.scrollTop > 0) stickToBottom.current = false;
								}}
								onScroll={handleScroll}
							>
								<SelectionQuote onQuote={handleQuote}>
									<div className="transcript">
										{state.loadError !== undefined ? (
											<div className="load-error">
												<CircleAlertIcon size={16} />
												<span>{state.loadError}</span>
											</div>
										) : null}
										{hasEarlierTurns || hasOlderEvents ? (
											<div className="load-earlier">
												<button
													type="button"
													className="ghost-button small"
													onClick={hasEarlierTurns ? expandTurnWindow : loadOlder}
												>
													{t("加载更早的对话")}
												</button>
											</div>
										) : null}
										<Transcript
											turns={visibleTurns}
											sessionId={current.meta.id}
											inlineNotices={inlineNotices}
											planning={current.plan === true}
											running={current.running === true}
											approvalPending={state.approvals.some((card) => card.sessionId === current.meta.id)}
											{...(workSteps === undefined ? {} : { workSteps })}
											feedbacks={feedbacks}
											onFeedback={handleFeedback}
											{...(project === undefined ? {} : { projectRoot: project.root })}
											onApprovePlan={approvePlan}
											onRevisePlan={revisePlan}
											onEditUserMessage={handleEditUserMessage}
											canEditUserMessage={canEditUserMessage}
										/>
									</div>
								</SelectionQuote>
							</div>
						</div>
						{dock}
					</div>
					{panelOpen ? <PanelResizeHandle width={state.panelWidth} dispatch={dispatch} /> : null}
					<ConversationPanel current={current} events={events} open={panelOpen} onClose={() => setPanelOpen(false)} />
				</div>
			)}

			{trustBlocked && project !== undefined ? <TrustGate /> : null}
			{state.isNavigating ? (
				<div className="chat-loading" role="status">
					{t("正在打开会话…")}
				</div>
			) : null}
		</div>
	);
}

const approvalKey = (card: ApprovalCard): string => card.id;

/** 审批卡槽位：入场/离场用 grid-rows 折叠过渡，卡片出现与消失时 dock 内容不跳变。 */
function ApprovalSlot({
	card,
	leaving,
	currentSessionId,
}: {
	readonly card: ApprovalCard;
	readonly leaving: boolean;
	readonly currentSessionId: string | undefined;
}): JSX.Element {
	const [entered, setEntered] = useState(false);
	useEffect(() => {
		const frame = requestAnimationFrame(() => setEntered(true));
		return () => cancelAnimationFrame(frame);
	}, []);
	return (
		<div className={`approval-slot ${leaving ? "is-leaving" : entered ? "" : "is-entering"}`}>
			<div className="approval-slot-inner">
				<ApprovalPanel card={card} currentSessionId={currentSessionId} />
			</div>
		</div>
	);
}

function ApprovalPanel({
	card,
	currentSessionId,
}: {
	readonly card: ApprovalCard;
	readonly currentSessionId: string | undefined;
}): JSX.Element {
	const { dispatch } = useApp();
	const t = useT();
	const [expanded, setExpanded] = useState(false);
	const [busy, setBusy] = useState(false);
	const reason = approvalReasonText(card.reason);

	const respond = async (decision: "allow" | "deny" | "allow-session"): Promise<void> => {
		if (busy) return;
		setBusy(true);
		try {
			await call(window.moros.approvalRespond(card.id, decision));
		} catch (error) {
			if (currentSessionId !== undefined) {
				dispatch({ type: "inline-notice", sessionId: currentSessionId, tone: "error", text: errorMessage(error) });
			} else {
				console.error(`[moros] ${errorMessage(error)}`);
			}
		} finally {
			setBusy(false);
		}
	};
	return (
		<div className={`approval-card risk-${card.risk}`}>
			<div className="approval-head">
				<CircleQuestionIcon size={16} />
				<span className="approval-title">{t("需要审批 · {tool}", { tool: card.tool })}</span>
				<span className={`risk-badge risk-${card.risk}`}>{riskText(card.risk)}</span>
				{card.sessionId !== currentSessionId ? <span className="pill">{t("来自另一个会话")}</span> : null}
			</div>
			<div className="approval-reason">{reason}</div>
			<div className="approval-summary">{card.summary}</div>
			<button className="approval-expand" onClick={() => setExpanded(!expanded)}>
				{expanded ? t("收起参数") : t("查看参数")}
				<ChevronDownIcon size={13} />
			</button>
			{expanded ? <pre className="approval-preview">{card.preview}</pre> : null}
			<div className="approval-actions">
				<button className="primary-button" disabled={busy} onClick={() => void respond("allow")}>
					{t("允许一次")}
				</button>
				{card.saveShort !== undefined ? (
					<button
						className="ghost-button"
						disabled={busy}
						data-tooltip={t("本会话允许 {label}", { label: card.saveShort })}
						onClick={() => void respond("allow-session")}
					>
						{t("本会话允许")}
					</button>
				) : null}
				<button className="danger-button" disabled={busy} onClick={() => void respond("deny")}>
					<XIcon size={14} />
					{t("拒绝")}
				</button>
			</div>
		</div>
	);
}

function TrustGate(): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const project = state.project;
	const cardRef = useRef<HTMLDivElement | null>(null);
	const primaryRef = useRef<HTMLButtonElement | null>(null);

	// 安全决策弹窗：打开即聚焦主操作，Tab 在三个选项间循环，Escape 视为不信任。
	useEffect(() => {
		if (project === undefined) return;
		primaryRef.current?.focus();
		const previous = document.activeElement as HTMLElement | null;
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") {
				event.preventDefault();
				void deny();
				return;
			}
			if (event.key !== "Tab" || cardRef.current === null) return;
			const items = [...cardRef.current.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
			if (items.length === 0) return;
			const index = items.indexOf(document.activeElement as HTMLButtonElement);
			const next = event.shiftKey ? (index <= 0 ? items.length - 1 : index - 1) : (index + 1) % items.length;
			event.preventDefault();
			items[next]?.focus();
		};
		window.addEventListener("keydown", onKeyDown);
		return () => {
			window.removeEventListener("keydown", onKeyDown);
			previous?.focus();
		};
	}, [project]);
	if (project === undefined) return <></>;
	const accept = async (remember: boolean): Promise<void> => {
		try {
			const trust = await call(window.moros.trustAccept(remember));
			dispatch({ type: "trust", trust });
			const models = await call(window.moros.modelsList());
			dispatch({ type: "models", models });
		} catch (error) {
			console.error(`[moros] ${errorMessage(error)}`);
		}
	};
	const deny = async (): Promise<void> => {
		try {
			const trust = await call(window.moros.trustDeny());
			dispatch({ type: "trust", trust });
			const models = await call(window.moros.modelsList());
			dispatch({ type: "models", models });
		} catch (error) {
			console.error(`[moros] ${errorMessage(error)}`);
		}
	};
	return (
		<div className="trust-overlay">
			<div className="trust-card" role="dialog" aria-modal="true" aria-label={t("信任这个工作区")} ref={cardRef}>
				<div className="modal-head trust-heading">
					<span className="trust-icon">
						<SparklesIcon size={22} />
					</span>
					<h2>{t("信任这个工作区？")}</h2>
				</div>
				<p>{t("项目配置、项目技能与 AGENTS.md 会在信任后生效；未信任时只加载全局配置。")}</p>
				<div className="trust-workspace">{project.root}</div>
				{project.trust.files.length > 0 ? (
					<ul className="trust-files">
						{project.trust.files.map((file) => (
							<li key={file} title={file}>
								{fileName(displayPath(file))}
							</li>
						))}
					</ul>
				) : null}
				<div className="trust-actions">
					<button className="primary-button" ref={primaryRef} onClick={() => void accept(true)}>
						{t("信任并记住")}
					</button>
					<button className="ghost-button" onClick={() => void accept(false)}>
						{t("仅本次信任")}
					</button>
					<button className="danger-button" onClick={() => void deny()}>
						{t("不信任")}
					</button>
				</div>
			</div>
		</div>
	);
}

function ReviewModal(): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const review = state.review;
	if (review === undefined) return <></>;
	return (
		<div className="modal-backdrop" onClick={() => dispatch({ type: "clear-review" })}>
			<div className="modal review-modal" onClick={(event) => event.stopPropagation()}>
				<div className="modal-head">
					<h2>{t("只读审查")}</h2>
					<button className="icon-button" aria-label={t("关闭")} onClick={() => dispatch({ type: "clear-review" })}>
						<XIcon size={16} />
					</button>
				</div>
				{review.state === "running" ? (
					<div className="review-running">
						<span className="spinner" />
						<span>{t("审查子代理运行中…")}</span>
					</div>
				) : review.state === "error" ? (
					<div className="inline-notice notice-error">{review.error}</div>
				) : (
					<Markdown text={review.report ?? ""} />
				)}
			</div>
		</div>
	);
}

/** 右侧面板左缘拖拽手柄：拖动即时更新宽度，松手时持久化（与侧栏手柄行为一致）。 */
function PanelResizeHandle({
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
		document.documentElement.classList.add("is-resizing-panel");
	};

	const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (!dragging) return;
		// 面板在右侧：向左拖（clientX 减小）应加宽，故用差值取反。
		const next = Math.max(
			MIN_PANEL_WIDTH,
			Math.min(MAX_PANEL_WIDTH, startWidth.current - (event.clientX - startX.current)),
		);
		latestWidth.current = next;
		dispatch({ type: "panel-width", width: next });
	};

	const finish = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (!dragging) return;
		event.currentTarget.releasePointerCapture(event.pointerId);
		setDragging(false);
		document.documentElement.classList.remove("is-resizing-panel");
		void call(window.moros.panelSetWidth(latestWidth.current)).catch((error: unknown) => {
			console.warn(`[moros] 无法保存面板宽度：${errorMessage(error)}`);
		});
	};

	return (
		<div
			className={`panel-resize-handle ${dragging ? "is-dragging" : ""}`}
			role="separator"
			aria-orientation="vertical"
			aria-label={t("调整面板宽度")}
			onPointerDown={onPointerDown}
			onPointerMove={onPointerMove}
			onPointerUp={finish}
			onPointerCancel={finish}
		/>
	);
}

/**
 * 稳定回调：每次渲染把最新闭包写进 ref，对外始终返回同一个函数引用。
 *
 * 会话视图对象在流式输出时每个 token 都会换新，依赖它的回调若用 useCallback([current])
 * 会同步换引用，让 memo 化的历史回合全部失效；这里只让真正调用时读到最新值。
 */
function useStableCallback<Args extends readonly unknown[], Result>(
	callback: (...args: Args) => Result,
): (...args: Args) => Result {
	const latest = useRef(callback);
	useEffect(() => {
		latest.current = callback;
	});
	return useCallback((...args: Args) => latest.current(...args), []);
}
