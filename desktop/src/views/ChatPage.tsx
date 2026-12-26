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

import {
	MAX_PANEL_WIDTH,
	MIN_PANEL_WIDTH,
	type ApprovalCard,
	type PlanPreviewInput,
	type QuestionCard,
} from "../shared/contract.ts";
import type { EventRecord } from "@moros/core/events/schema.ts";
import { call, errorMessage } from "../api/api.ts";
import { Composer } from "../components/Composer.tsx";
import { EmptyBrand } from "../components/EmptyBrand.tsx";
import { MarqueeTitle } from "../components/MarqueeTitle.tsx";
import { NoticeBar } from "../components/NoticeBar.tsx";
import { displayPath, fileName } from "../utils/format.ts";
import { approvalReasonText, displaySessionTitle } from "../utils/labels.ts";
import { resolveFeedbacks } from "../utils/message-actions.ts";
import { prepareUserMessageImages, type HistoricalUserMessage } from "../utils/user-message-edit.ts";
import { parseUserPrompt } from "../utils/user-prompt.ts";
import { useExitingItems } from "../hooks/use-exiting.ts";
import { useDialogPresence } from "../hooks/use-dialog-presence.ts";
import {
	ArrowDownIcon,
	ArrowRightIcon,
	ArrowUpIcon,
	CircleAlertIcon,
	CircleCheckIcon,
	ChevronDownIcon,
	ChevronLeftIcon,
	ChevronRightIcon,
	FolderIcon,
	PanelRightCloseIcon,
	PanelRightOpenIcon,
	SearchIcon,
	ShieldAlertIcon,
	XIcon,
} from "../components/Icons.tsx";
import { Markdown } from "../components/Markdown.tsx";
import { Modal } from "../components/Modal.tsx";
import { SessionInfoPopover } from "../components/SessionInfoPopover.tsx";
import { ConversationPanel, type ConversationPanelHandle } from "../components/ConversationPanel.tsx";
import { ConversationSearch } from "../components/ConversationSearch.tsx";
import { canEditUserMessages, partitionNotices, useApp, type Action } from "../store/state.tsx";
import { useLiveText } from "../store/live.ts";
import type { DraftQuote } from "../store/draft.ts";
import { useDesktopActions } from "../hooks/actions.ts";
import { useMenuPresence } from "../hooks/use-menu-presence.ts";
import {
	applyLiveState,
	buildTimelineBase,
	currentSubagentGroup,
	currentTodoView,
	latestSubagentGroup,
	Transcript,
	type PlanBlock,
	type WorkStepsConfig,
} from "../components/Transcript.tsx";
import { TURN_WINDOW_INITIAL, TURN_WINDOW_STEP, windowSizeForTurn, windowTurns } from "../utils/turn-window.ts";
import { SubagentCapsule } from "../components/SubagentCapsule.tsx";
import { TodoPanel } from "../components/TodoPanel.tsx";
import { SelectionQuote } from "../components/SelectionQuote.tsx";
import { canSplitWorkbench, clampPanelToViewport, maxSplitPanelWidth } from "../utils/layout.ts";
import { loadWorkbenchState, saveWorkbenchState, toggleOpen, type WorkbenchState } from "../utils/workbench.ts";
import { needsWorkspaceTrust } from "../utils/trust.ts";
import { planDocumentParts } from "../utils/plan.ts";
import { contextPercent, contextTone, formatTokenCount, resolveContextWindow } from "../utils/context-window.ts";
import { useT } from "../i18n/index.tsx";

/** 距底部多少像素内算「贴底」：进入该范围恢复自动跟随，超出则不再把视图拽回底部。 */
const STICK_THRESHOLD_PX = 80;
/** 滚动到距顶部多少像素内时自动加载更早的回合。 */
const LOAD_EARLIER_THRESHOLD_PX = 240;
/** 平滑回底动画的保护窗：期间不判定上翻、不干预滚动，避免逐 token 的跟随打断动画。 */
const SMOOTH_SCROLL_MS = 500;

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
	/** 已经为用户发送而强制回过底的事件 seq，避免同一事件在增量重渲染里反复回底。 */
	const forcedSeq = useRef<number | undefined>(undefined);
	/** 会话切换后待定位：事件加载就绪时瞬时贴在最新消息，不走平滑动画保护窗。 */
	const pendingSessionScroll = useRef(false);
	/** 滚动事件的 rAF 合并句柄；每帧最多处理一次。 */
	const scrollFrame = useRef<number | undefined>(undefined);
	/** 平滑回底动画的截止时间戳：期间跳过逐 token 的瞬时跟随，避免打断过渡。 */
	const smoothUntil = useRef(0);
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
	const [infoOpen, setInfoOpen] = useState(false);
	const infoTriggerRef = useRef<HTMLButtonElement | null>(null);
	const { mounted: searchMounted, closing: searchClosing } = useMenuPresence(searchOpen);
	const [searchQuery, setSearchQuery] = useState("");
	const [searchActiveIndex, setSearchActiveIndex] = useState(-1);
	const [searchMatchTurnKeys, setSearchMatchTurnKeys] = useState<readonly string[]>([]);
	const sessionId = current?.meta.id ?? "";
	const [workbenchSlot, setWorkbenchSlot] = useState<{ id: string; state: WorkbenchState }>(() => ({
		id: sessionId,
		state: loadWorkbenchState(sessionId),
	}));
	const workbench: WorkbenchState =
		workbenchSlot.id === sessionId ? workbenchSlot.state : loadWorkbenchState(sessionId);
	const workbenchRef = useRef<{ id: string; state: WorkbenchState }>({ id: sessionId, state: workbench });
	workbenchRef.current = { id: sessionId, state: workbench };
	const [fullscreenLock, setFullscreenLock] = useState(false);
	const [viewportWidth, setViewportWidth] = useState(() => window.innerWidth);
	const panelRef = useRef<ConversationPanelHandle | null>(null);
	const handleSearchActiveIndexChange = useCallback((index: number): void => setSearchActiveIndex(index), []);

	const commitWorkbench = useCallback(
		(next: WorkbenchState): void => {
			saveWorkbenchState(sessionId, next);
			workbenchRef.current = { id: sessionId, state: next };
			setWorkbenchSlot({ id: sessionId, state: next });
		},
		[sessionId],
	);
	const updateWorkbench = useCallback(
		(updater: (prev: WorkbenchState) => WorkbenchState): void => {
			const prev = workbenchRef.current.id === sessionId ? workbenchRef.current.state : loadWorkbenchState(sessionId);
			commitWorkbench(updater(prev));
		},
		[sessionId, commitWorkbench],
	);
	const closeWorkbench = useCallback((): void => {
		setFullscreenLock(false);
		updateWorkbench((prev) => ({ ...prev, open: false }));
	}, [updateWorkbench]);

	// 切会话先加载该会话状态，并重置不持久化的临时全屏锁定（4.4）。
	useEffect(() => {
		const stored = loadWorkbenchState(sessionId);
		workbenchRef.current = { id: sessionId, state: stored };
		setWorkbenchSlot({ id: sessionId, state: stored });
		setFullscreenLock(false);
		setInfoOpen(false);
	}, [sessionId]);

	// 同窗口多标签页/外部修改 localStorage 时同步当前会话工作台状态。
	useEffect(() => {
		const onStorage = (event: StorageEvent): void => {
			if (event.key !== null && event.key !== `moros.workbench.v1.${sessionId}`) return;
			const stored = loadWorkbenchState(sessionId);
			workbenchRef.current = { id: sessionId, state: stored };
			setWorkbenchSlot({ id: sessionId, state: stored });
		};
		window.addEventListener("storage", onStorage);
		return () => window.removeEventListener("storage", onStorage);
	}, [sessionId]);

	useEffect(() => {
		const onResize = (): void => setViewportWidth(window.innerWidth);
		window.addEventListener("resize", onResize);
		return () => window.removeEventListener("resize", onResize);
	}, []);

	const canSplit = canSplitWorkbench({
		viewportWidth,
		sidebarWidth: state.sidebarWidth,
		sidebarOpen: state.sidebarOpen,
	});
	const panelOpen = workbench.open;
	const isWorkbenchFullscreen = panelOpen && (fullscreenLock || !canSplit);

	const toggleWorkbench = (): void => {
		setInfoOpen(false);
		closeSearch();
		if (panelOpen) setFullscreenLock(false);
		updateWorkbench((prev) => toggleOpen(prev));
	};

	const handleToggleFullscreen = useCallback((): void => {
		if (fullscreenLock) {
			setFullscreenLock(false);
			return;
		}
		if (!canSplit) {
			// 窄屏自动全屏下点“还原/退出全屏”收起工作台，之后拖宽也不自动重新展开（与桌面版一致）。
			closeWorkbench();
			return;
		}
		setFullscreenLock(true);
	}, [canSplit, fullscreenLock, closeWorkbench]);

	const openSearch = useCallback((): void => {
		setInfoOpen(false);
		setSearchOpen(true);
		updateWorkbench((prev) => (prev.open ? { ...prev, open: false } : prev));
	}, [updateWorkbench]);
	const closeSearch = useCallback((): void => {
		setSearchOpen(false);
	}, []);
	const closeInfo = useCallback((): void => {
		setInfoOpen(false);
	}, []);

	useEffect(() => {
		const onKeyDown = (event: KeyboardEvent): void => {
			if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "f") {
				event.preventDefault();
				openSearch();
				document.querySelector<HTMLInputElement>(".conv-search-box input")?.focus();
				return;
			}
			if (event.key === "Escape" && searchOpen) {
				event.preventDefault();
				closeSearch();
			}
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, [searchOpen, openSearch, closeSearch]);

	// 拆分态下窗口收窄时只收窄工作台宽度为对话保底 480px；不满足拆分条件时走全屏覆盖，不关闭工作台。
	useEffect(() => {
		const apply = (): void => {
			const next = clampPanelToViewport(
				state.panelWidth,
				window.innerWidth,
				panelOpen && !isWorkbenchFullscreen,
				state.sidebarWidth,
				state.sidebarOpen,
			);
			if (next === undefined || next === state.panelWidth) return;
			dispatch({ type: "panel-width", width: next });
			void call(window.moros.panelSetWidth(next)).catch((error: unknown) => {
				console.warn(`[moros] 无法保存面板宽度：${errorMessage(error)}`);
			});
		};
		apply();
		window.addEventListener("resize", apply);
		return () => window.removeEventListener("resize", apply);
	}, [state.panelWidth, state.sidebarWidth, state.sidebarOpen, panelOpen, isWorkbenchFullscreen, dispatch]);

	const events = current === undefined ? [] : (state.events[current.meta.id] ?? []);
	const oldestEventSeq = events[0]?.seq;
	const hasOlderEvents = current !== undefined && (state.eventCursors[current.meta.id]?.hasOlder ?? false);
	const lastEventSeq = events.at(-1)?.seq;
	/** 最近一条用户输入：发出新消息时据此强制回到底部。 */
	const lastUserInputSeq = lastUserInputSeqOf(events);
	// 正文来自独立存储（每 40ms 更新），运行状态/队列仍走全局 state；合并后交给时间线。
	const liveText = useLiveText(current?.meta.id);
	const live = useMemo(() => {
		if (current === undefined) return undefined;
		const base = state.live[current.meta.id] ?? current.live;
		return { ...base, text: liveText.text, reasoning: liveText.reasoning, toolOutputs: liveText.toolOutputs };
	}, [current, state.live, liveText]);
	const subagents = current === undefined ? {} : (state.subagents[current.meta.id] ?? {});
	const inlineNotices = current === undefined ? [] : (state.inlineNotices[current.meta.id] ?? []);
	// 显示分区：错误贴输入框，过程性警告留在对话流末尾；同一条只出现一处。
	const { errors: errorNotices, flow: flowNotices } = partitionNotices(inlineNotices);
	const runError = current === undefined ? undefined : state.runErrors[current.meta.id];
	// 错误详情展示失败请求的路由信息：取最近一条 llm.request，和实际发出的请求一致。
	const lastRequest = useMemo(() => {
		for (let index = events.length - 1; index >= 0; index -= 1) {
			const event = events[index];
			if (event?.type !== "llm.request") continue;
			return {
				model: event.payload.model,
				endpoint: event.payload.endpoint,
				...(event.payload.provider === undefined ? {} : { provider: event.payload.provider }),
			};
		}
		return undefined;
	}, [events]);
	// 工作步骤展示设置来自全局 ui 配置；缺省值由 Transcript 的 DEFAULT_WORK_STEPS 兜底。
	// 必须 memo：对象每次新建会让 memo 化的回合在无关重渲染时全部失效。
	const uiConfig = state.settings?.config.ui;

	/** 计划卡 / 记录卡的虚线框：打开右侧面板的计划 MD 预览。 */
	const openPlanPreview = useStableCallback((input: PlanPreviewInput): void => {
		closeSearch();
		panelRef.current?.openPlanTab(input);
	});
	const workSteps = useMemo<WorkStepsConfig | undefined>(
		() =>
			uiConfig === undefined
				? undefined
				: {
						detailLevel: uiConfig.workStepDetail,
						collapseTiming: "afterAnswer",
						collapsedReplies: "all",
						codeWorkspace: true,
					},
		[uiConfig?.workStepDetail],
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
	// 用 CSS Custom Highlight 直接在对话流文本节点上标记匹配，不改动 Markdown 渲染结果。
	// 计数和跳转也以这里实际可见的匹配为准，避免和事件层统计不一致。
	useEffect(() => {
		setSearchMatchTurnKeys([]);
		if (typeof CSS === "undefined") return;
		const registry = (CSS as typeof CSS & { highlights?: Map<string, unknown> }).highlights;
		const HighlightCtor = (window as Window & { Highlight?: new (...ranges: Range[]) => unknown }).Highlight;
		if (registry === undefined || HighlightCtor === undefined) return;
		const key = "moros-search";
		const activeKey = "moros-search-active";
		registry.delete(key);
		registry.delete(activeKey);
		const needle = searchQuery.trim().toLowerCase();
		const root = document.querySelector<HTMLElement>(".conversation");
		if (!searchOpen || needle.length === 0 || root === null) return;

		const matches: Range[] = [];
		const turnKeys: string[] = [];
		const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
		let node = walker.nextNode();
		while (node !== null) {
			const parent = node.parentElement;
			if (parent === null || parent.offsetParent === null) {
				node = walker.nextNode();
				continue;
			}
			const turn = parent.closest<HTMLElement>('[id^="turn-"]');
			const text = node.textContent ?? "";
			const lower = text.toLowerCase();
			let from = 0;
			while (from < text.length) {
				const index = lower.indexOf(needle, from);
				if (index === -1) break;
				if (turn !== null) {
					const range = document.createRange();
					range.setStart(node, index);
					range.setEnd(node, index + needle.length);
					matches.push(range);
					turnKeys.push(turn.id);
				}
				from = index + needle.length;
			}
			node = walker.nextNode();
		}
		setSearchMatchTurnKeys(turnKeys);
		if (matches.length > 0) {
			registry.set(key, new HighlightCtor(...matches));
			const active = matches[searchActiveIndex];
			if (active !== undefined) {
				registry.set(activeKey, new HighlightCtor(active));
				const rect = active.getBoundingClientRect();
				const containerRect = root.getBoundingClientRect();
				if (rect.height > 0) {
					const top = rect.top - containerRect.top + root.scrollTop - (containerRect.height - rect.height) / 2;
					root.scrollTo({ top, behavior: scrollBehavior() });
				}
			}
		}
		return () => {
			registry.delete(key);
			registry.delete(activeKey);
		};
	}, [searchOpen, searchQuery, searchActiveIndex, visibleTurns]);
	const hasEarlierTurns = visibleTurns.length < turns.length;
	// 当前未收尾任务列表（底部常驻面板）；已收尾的由 TodoCard 落入对话流。
	const currentTodo = useMemo(() => currentTodoView(turns), [turns]);
	// 当前轮仍在运行的子代理组（胶囊显示）；已收尾的由对话流 SubagentGroupView 接手。
	const currentSubagent = useMemo(() => currentSubagentGroup(turns), [turns]);
	// 会话信息 popover 汇总最后一轮全部子代理（含已完成/失败）。
	const sessionSubagents = useMemo(() => latestSubagentGroup(turns), [turns]);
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
	/** 错误条重试：不追加用户输入，由主进程恢复上下文重发请求。 */
	const handleRetryRun = useStableCallback((): void => {
		if (current === undefined) return;
		const sessionId = current.meta.id;
		void call(window.moros.chatRetry()).catch((error: unknown) => {
			dispatch({ type: "inline-notice", sessionId, tone: "error", text: errorMessage(error) });
		});
	});
	const handleDismissRunError = useStableCallback((): void => {
		if (current === undefined) return;
		dispatch({ type: "run-error-dismiss", sessionId: current.meta.id });
	});
	/** 复用输入栏的模型菜单：错误条不维护第二份模型选择状态。 */
	const handleSwitchModel = useStableCallback((): void => {
		document.querySelector<HTMLButtonElement>(".composer .model-picker .dropdown-trigger")?.click();
	});
	const exitingApprovals = useExitingItems(state.approvals, approvalKey);
	const approvalSlots = [
		...state.approvals.map((card) => ({ card, leaving: false })),
		...exitingApprovals.map((card) => ({ card, leaving: true })),
	];
	const exitingQuestions = useExitingItems(state.questions, questionKey);
	const questionSlots = [
		...state.questions.map((card) => ({ card, leaving: false })),
		...exitingQuestions.map((card) => ({ card, leaving: true })),
	];
	// 打开/添加工作区即询问信任（与主流 agent 一致）；只有带工作区配置、工作区技能或 AGENTS.md 的工作区才需要决策。
	const trustBlocked = needsWorkspaceTrust(project?.trust);
	// 只从后往前找最后一张计划卡：flatMap/filter 会在每个流式 token 上重建整份块数组。
	// 只认进入计划模式之后提交的计划，避免重新进入计划模式时把旧计划当成待批准项。
	const activePlan = useMemo<PlanBlock | undefined>(() => {
		const sinceSeq = current?.planSinceSeq ?? 0;
		for (let turnIndex = turns.length - 1; turnIndex >= 0; turnIndex -= 1) {
			const blocks = turns[turnIndex]!.blocks;
			for (let blockIndex = blocks.length - 1; blockIndex >= 0; blockIndex -= 1) {
				const block = blocks[blockIndex]!;
				if (block.kind === "plan" && block.seq >= sinceSeq) return block;
			}
		}
		return undefined;
	}, [turns, current?.planSinceSeq]);
	/** 待批准计划：只在计划模式中、且尚未批准时显示在输入框位置。 */
	const pendingPlan =
		current?.plan === true && activePlan !== undefined && activePlan.approvedPath === undefined
			? activePlan
			: undefined;
	const activePlanSeq = pendingPlan?.seq;

	// Esc 非编辑态退出全屏或收起工作台；严格避让审批/问卷/计划确认卡、搜索、菜单、弹窗、输入态与已处理按键。
	const workbenchEscBlocked =
		approvalSlots.length > 0 ||
		questionSlots.length > 0 ||
		pendingPlan !== undefined ||
		trustBlocked ||
		searchOpen ||
		infoOpen;
	useEffect(() => {
		if (!panelOpen || workbenchEscBlocked) return;
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key !== "Escape" || event.defaultPrevented) return;
			const target = event.target instanceof Element ? event.target : document.activeElement;
			if (
				target !== null &&
				target.closest('input, textarea, select, [contenteditable="true"], [contenteditable=""], [role="textbox"]') !==
					null
			) {
				return;
			}
			if (document.querySelector('[role="dialog"], [role="menu"], .menu-portal') !== null) return;
			event.preventDefault();
			if (isWorkbenchFullscreen && fullscreenLock && canSplit) {
				setFullscreenLock(false);
				return;
			}
			closeWorkbench();
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, [panelOpen, workbenchEscBlocked, isWorkbenchFullscreen, fullscreenLock, canSplit, closeWorkbench]);

	// 当前阶段最后一份规格提交的 seq：只有它显示批准/修改按钮；与 Core「批准最新提交」语义对齐。
	const activeSpecSeq = useMemo(() => {
		const stage = current?.spec?.stage;
		if (stage === undefined) return undefined;
		for (let turnIndex = turns.length - 1; turnIndex >= 0; turnIndex -= 1) {
			const blocks = turns[turnIndex]!.blocks;
			for (let blockIndex = blocks.length - 1; blockIndex >= 0; blockIndex -= 1) {
				const block = blocks[blockIndex]!;
				if (block.kind === "spec" && block.stage === stage) return block.seq;
			}
		}
		return undefined;
	}, [turns, current?.spec?.stage]);

	// 用 layout effect 而不是被动 effect：切换到一个事件已缓存的会话时，lastUserInputSeq 在
	// 同一帧就有值，必须先于下面的回底 effect 置好标记，避免被误判成「刚发了消息」。
	useLayoutEffect(() => {
		stickToBottom.current = true;
		pinnedTop.current = 0;
		forcedSeq.current = undefined;
		pendingWindow.current = undefined;
		lastScrollTop.current = 0;
		smoothUntil.current = 0;
		pendingSessionScroll.current = true;
		setShowScrollBottom(false);
		setTurnWindow(TURN_WINDOW_INITIAL);
	}, [current?.meta.id]);

	// 发出新消息后回到底部：独立成只依赖 lastUserInputSeq 的 layout effect，
	// 与逐 token 重跑的跟随 effect 解耦，避免回底动作被 token 更新的 cleanup 取消或覆盖。
	useLayoutEffect(() => {
		if (lastUserInputSeq === undefined || forcedSeq.current === lastUserInputSeq) return;
		forcedSeq.current = lastUserInputSeq;
		// 上翻历史会留下视口锚点，发消息时作废：异步加载更早消息完成后的 useLayoutEffect
		// 会拿旧锚点把视图拉回历史位置。
		pendingWindow.current = undefined;
		if (pendingSessionScroll.current) {
			// 打开/切换会话后事件首次落地：瞬时贴到底部，且不设 smoothUntil 冻结窗。
			// 若走平滑动画，正文在动画期间变高就再没有跟随触发点，视图会停在中段。
			pendingSessionScroll.current = false;
			const element = scrollRef.current;
			if (element !== null) {
				element.scrollTop = element.scrollHeight;
				pinnedTop.current = element.scrollTop;
			}
			stickToBottom.current = true;
			setShowScrollBottom(false);
			return;
		}
		// 走与点击「回到底部」相同的平滑滚动路径，过渡效果一致。
		scrollToBottom();
	}, [lastUserInputSeq, current?.meta.id]);

	useEffect(() => {
		const element = scrollRef.current;
		if (element === null) return undefined;
		// 平滑回底动画期间不伸手干预：否则逐 token 的瞬时定位会把动画打断、变成直接跳。
		if (Date.now() < smoothUntil.current) {
			pinnedTop.current = element.scrollHeight;
			return undefined;
		}
		if (!stickToBottom.current) return undefined;
		// 标记可能过期：内容变高（展开工具详情、代码块、图片解码）也会让「离底部距离」变大，
		// 但那不代表用户离开了底部。只有滚动位置确实比上次贴底时更靠上，才判定为用户在翻历史。
		if (element.scrollTop < pinnedTop.current - STICK_THRESHOLD_PX) {
			stickToBottom.current = false;
			// 内容变矮（卡片折叠等）也会让 scrollTop 被浏览器压小、显得像上翻；
			// 只有内容确实溢出视口时「回到底部」才有意义。
			if (element.scrollHeight > element.clientHeight + 1) setShowScrollBottom(true);
			return undefined;
		}
		const frame = requestAnimationFrame(() => {
			element.scrollTop = element.scrollHeight;
			pinnedTop.current = element.scrollTop;
		});
		return () => cancelAnimationFrame(frame);
	}, [lastEventSeq, live?.text, live?.reasoning, current?.meta.id]);

	// 首帧布局后，markdown 表格/代码块、图片解码、字体加载还会把正文撑高；这类布局变化
	// 不走 React state，跟随 effect 没有触发点，切回会话时视图就停在中段。观察正文高度，
	// 贴底模式下持续跟住内容底部。
	useEffect(() => {
		const transcript = scrollRef.current?.querySelector<HTMLElement>(".transcript");
		if (transcript === null || transcript === undefined || typeof ResizeObserver === "undefined") return undefined;
		const observer = new ResizeObserver(() => {
			const element = scrollRef.current;
			// smooth 动画期间、加载更早消息的锚点恢复期间都不要插手。
			if (element === null || !stickToBottom.current || pendingWindow.current !== undefined) return;
			if (Date.now() < smoothUntil.current) return;
			element.scrollTop = element.scrollHeight;
			pinnedTop.current = element.scrollTop;
		});
		observer.observe(transcript);
		return () => observer.disconnect();
	}, [current?.meta.id]);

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
				dispatch({
					type: "inline-notice",
					sessionId: current.meta.id,
					tone: "error",
					text: t("加载更早消息失败：{message}", { message: errorMessage(error) }),
				});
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
	// 内容变化导致不再溢出时同步收起「回到底部」按钮，避免内容变矮后按钮残留。
	useEffect(() => {
		const element = scrollRef.current;
		if (element === null) return;
		if (element.scrollHeight > element.clientHeight + 1) return;
		setShowScrollBottom(false);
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
			// 平滑回底动画期间：scrollTop 尚未到目标，别当成用户上翻去弹按钮或加载更早。
			if (Date.now() < smoothUntil.current) {
				lastScrollTop.current = element.scrollTop;
				return;
			}
			const atBottom = element.scrollHeight - element.scrollTop - element.clientHeight < STICK_THRESHOLD_PX;
			stickToBottom.current = atBottom;
			if (atBottom) pinnedTop.current = element.scrollTop;
			// 只在向上滚动时报到：点击「回到底部」的平滑滚动是向下滚，若按「不在底部」显示，
			// 按钮会在动画第一帧重新冒出来、滚到底又消失，表现为闪烁。
			const scrolledUp = element.scrollTop < lastScrollTop.current;
			lastScrollTop.current = element.scrollTop;
			// 内容没溢出时没有「底部」可回：内容变矮引发的 scrollTop 变化不应让按钮冒出来。
			const scrollable = element.scrollHeight > element.clientHeight + 1;
			if (atBottom || !scrollable) setShowScrollBottom(false);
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
		const behavior = scrollBehavior();
		// reduce-motion 下是瞬时滚动，无需保护窗；平滑滚动期间冻结判定，防止后续 token 打断动画。
		smoothUntil.current = behavior === "smooth" ? Date.now() + SMOOTH_SCROLL_MS : 0;
		element.scrollTo({ top: element.scrollHeight, behavior });
		// 贴底基准取当前位置：动画途中若有新内容到达，不会因为「离 pinnedTop 很远」被误判成用户上翻。
		pinnedTop.current = element.scrollTop;
		stickToBottom.current = true;
		setShowScrollBottom(false);
	};

	/** 滚动到指定回合。 */
	const scrollToTurn = (turnKey: string): void => {
		const target = document.getElementById(turnKey);
		if (target === null) return;
		target.scrollIntoView({ behavior: scrollBehavior(), block: "center" });
	};

	/** 搜索定位：目标在窗口外时只放量渲染，精确滚动交给当前匹配高亮处理。 */
	const revealTurnWindow = (turnKey: string): void => {
		const index = turns.findIndex((turn) => turn.key === turnKey);
		if (index < 0) return;
		const required = windowSizeForTurn(turns.length, index, turnWindow);
		if (required > turnWindow) growWindow(required, turnKey);
	};

	// 执行轨迹点「定位到对话」后从 trace 页切回，跳到对应回合。
	// 跳转后关掉贴底跟随，否则正文继续渲染变高会把视图重新拉回底部。
	useEffect(() => {
		const pending = state.pendingFocus;
		if (pending?.kind !== "turn") return;
		if (current === undefined || pending.sessionId !== current.meta.id) return;
		const index = turns.findIndex((turn) => turn.key === pending.turnKey);
		if (index >= 0) {
			stickToBottom.current = false;
			pendingSessionScroll.current = false;
			// 目标在渲染窗口外时先放量，由 pendingWindow 的 jump 落地；在窗口内则直接滚动。
			revealTurnWindow(pending.turnKey);
			scrollToTurn(pending.turnKey);
		}
		dispatch({ type: "focus-consumed" });
	}, [state.pendingFocus, current?.meta.id, turns, dispatch, revealTurnWindow, scrollToTurn]);

	const report = (error: unknown): void => {
		// 会话相关操作失败内联到当前会话对话流，不再弹浮动提示。
		if (current !== undefined) {
			dispatch({ type: "inline-notice", sessionId: current.meta.id, tone: "error", text: errorMessage(error) });
		} else {
			console.error(`[moros] ${errorMessage(error)}`);
		}
	};

	/** 批准计划：内核落盘为 Markdown 并退出计划模式，返回的实现指令作为下一条用户消息发出。 */
	const approvePlan = useStableCallback(async (): Promise<void> => {
		if (current === undefined) return;
		try {
			const result = await call(window.moros.sessionPlanApprove());
			await call(window.moros.chatSend({ sessionId: current.meta.id, text: result.prompt }));
		} catch (error) {
			report(error);
		}
	});

	/** 继续修改计划：把卡片内输入直接发给模型，保持计划模式等待新的计划。 */
	const revisePlan = useStableCallback(async (text: string): Promise<void> => {
		if (current === undefined) return;
		try {
			await call(window.moros.chatSend({ sessionId: current.meta.id, text }));
		} catch (error) {
			report(error);
		}
	});

	/** 批准当前规格阶段：内核落盘并推进；返回的继续指令作为下一条用户消息发出。 */
	const approveSpec = useStableCallback((): void => {
		if (current === undefined) return;
		void (async () => {
			try {
				const result = await call(window.moros.sessionSpecApprove());
				await call(window.moros.chatSend({ sessionId: current.meta.id, text: result.prompt }));
			} catch (error) {
				report(error);
			}
		})();
	});

	/** 继续修改规格：焦点回到输入框即可，草稿内容由用户自己编辑。 */
	const reviseSpec = useStableCallback((): void => {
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
	/** 非当前会话的审批/提问标注来源，避免并行会话时不知道正在处理谁。 */
	const decisionSessionName = (sessionId: string): string | undefined => {
		if (current?.meta.id === sessionId) return undefined;
		const meta = state.sessions.find((entry) => entry.id === sessionId);
		return meta === undefined ? t("其他会话") : displaySessionTitle(meta.title);
	};

	const dock = (
		<div className="composer-dock">
			{/* 胶囊锚点始终排在卡片与输入框之前：其负边距负责抵消 dock 的 28px 上留白，
			    放后面会让卡片比输入框低 8px。 */}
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
			{approvalSlots.length > 0 || questionSlots.length > 0 || pendingPlan !== undefined ? (
				<div className="decision-slots">
					{approvalSlots.map((slot) => (
						<ApprovalSlot
							key={slot.card.id}
							card={slot.card}
							leaving={slot.leaving}
							currentSessionId={current?.meta.id}
							sessionName={decisionSessionName(slot.card.sessionId)}
						/>
					))}
					{questionSlots.map((slot) => (
						<QuestionSlot
							key={slot.card.id}
							card={slot.card}
							leaving={slot.leaving}
							currentSessionId={current?.meta.id}
							sessionName={decisionSessionName(slot.card.sessionId)}
						/>
					))}
					{pendingPlan === undefined ? null : (
						<PlanSlot
							key={`plan-${pendingPlan.seq}`}
							plan={pendingPlan}
							running={current?.running === true}
							onApprove={approvePlan}
							onRevise={revisePlan}
							onOpenPlan={openPlanPreview}
						/>
					)}
				</div>
			) : null}
			{/* 操作错误与运行错误固定贴在输入框上方：下一步动作就在视线焦点处；警告走对话流留档。 */}
			<NoticeBar
				error={runError}
				notices={errorNotices}
				request={lastRequest}
				onRetry={handleRetryRun}
				onSwitchModel={handleSwitchModel}
				onDismissError={handleDismissRunError}
				onDismissNotice={(text) => {
					if (current !== undefined) dispatch({ type: "inline-notice-dismiss", sessionId: current.meta.id, text });
				}}
			/>
			{/* 输入框常驻：卡片绝对定位覆盖其上，出现/消失都不影响输入框存在。 */}
			<Composer key={state.draftGeneration} />
			{state.review !== undefined ? <ReviewModal /> : null}
		</div>
	);

	const workspaceRoot = project?.root ?? current?.meta.workspaceRoot ?? current?.meta.projectRoot ?? "";
	const workspaceName =
		project?.name ?? (workspaceRoot.length > 0 ? fileName(displayPath(workspaceRoot)) || workspaceRoot : "");
	const contextWindow = resolveContextWindow(state.models, current?.model);
	const contextPercentValue =
		current === undefined ? undefined : contextPercent(current.metrics.contextUsed, contextWindow);
	const ringPercent = contextPercentValue ?? 0;
	const ringTone = contextTone(ringPercent);
	const ringTooltip =
		contextWindow !== undefined && contextPercentValue !== undefined
			? t("上下文已用 {percent}%（{used} / {window} tokens）", {
					percent: contextPercentValue,
					used: formatTokenCount(current?.metrics.contextUsed ?? 0),
					window: formatTokenCount(contextWindow),
				})
			: t("上下文已用 {used} tokens", { used: formatTokenCount(current?.metrics.contextUsed ?? 0) });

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
				<div className={`chat-stage ${panelOpen && isWorkbenchFullscreen ? "is-workbench-fullscreen" : ""}`}>
					<header className="main-bar">
						<div className="main-bar-inner">
							<div className="main-bar-left">
								<MarqueeTitle title={displaySessionTitle(current.meta.title)} className="conversation-title" />
							</div>
							<div className="main-bar-right">
								<button
									className={`icon-button ${searchOpen ? "is-active" : ""}`}
									aria-label={t("搜索对话")}
									data-tooltip={t("搜索对话")}
									onClick={() => {
										if (searchOpen) closeSearch();
										else openSearch();
									}}
								>
									<SearchIcon size={16} />
								</button>
								<button
									ref={infoTriggerRef}
									type="button"
									className={`icon-button context-ring-trigger ${infoOpen ? "is-active" : ""}`}
									aria-label={ringTooltip}
									aria-haspopup="dialog"
									aria-expanded={infoOpen}
									data-tooltip={ringTooltip}
									onPointerDown={(event) => event.stopPropagation()}
									onClick={() => {
										if (infoOpen) {
											setInfoOpen(false);
										} else {
											closeSearch();
											setInfoOpen(true);
										}
									}}
								>
									<svg className="context-ring" width="20" height="20" viewBox="0 0 20 20" aria-hidden="true">
										<circle className="context-ring-track" cx="10" cy="10" r="8" fill="none" strokeWidth="2" />
										{contextWindow === undefined ? null : (
											<circle
												className={`context-ring-fill tone-${ringTone}`}
												cx="10"
												cy="10"
												r="8"
												fill="none"
												strokeWidth="2"
												pathLength={100}
												strokeDasharray="100"
												strokeDashoffset={100 - Math.min(100, Math.max(0, ringPercent))}
												transform="rotate(-90 10 10)"
											/>
										)}
									</svg>
								</button>
								<button
									type="button"
									className={`icon-button ${panelOpen ? "is-active" : ""}`}
									aria-label={t("工作台")}
									data-tooltip={t("工作台")}
									aria-pressed={panelOpen}
									onClick={toggleWorkbench}
								>
									{panelOpen ? <PanelRightCloseIcon size={16} /> : <PanelRightOpenIcon size={16} />}
								</button>
							</div>
						</div>
					</header>
					{infoOpen ? (
						<SessionInfoPopover
							triggerRef={infoTriggerRef}
							onClose={closeInfo}
							workspaceName={workspaceName}
							workspaceRoot={workspaceRoot}
							sessionId={current.meta.id}
							readOnly={current.readOnly === true}
							metrics={current.metrics}
							contextWindow={contextWindow}
							running={current.running === true}
							todo={currentTodo}
							subagents={sessionSubagents}
							runError={runError}
						/>
					) : null}
					<div className="chat-stage-body">
						<div className="chat-column">
							<div className="conversation-shell">
								{searchMounted ? (
									<div
										className={`conversation-search-slot menu-surface ${searchClosing ? "is-closing" : ""}`}
										data-menu-direction="down"
									>
										<ConversationSearch
											matchTurnKeys={searchMatchTurnKeys}
											query={searchQuery}

											onQueryChange={setSearchQuery}
											onJump={revealTurnWindow}
											onClose={closeSearch}
											onActiveIndexChange={handleSearchActiveIndexChange}
										/>
									</div>
								) : null}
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
												notices={flowNotices}
												onRetry={handleRetryRun}
												planning={current.plan === true}
												activePlanSeq={activePlanSeq}
												specStage={current.spec?.stage}
												specSeq={activeSpecSeq}
												running={current.running === true}
												approvalPending={state.approvals.some((card) => card.sessionId === current.meta.id)}
												{...(workSteps === undefined ? {} : { workSteps })}
												feedbacks={feedbacks}
												onFeedback={handleFeedback}
												{...(project === undefined ? {} : { projectRoot: project.root })}
												onOpenPlan={openPlanPreview}
												onApproveSpec={approveSpec}
												onReviseSpec={reviseSpec}
												onEditUserMessage={handleEditUserMessage}
												canEditUserMessage={canEditUserMessage}
											/>
										</div>
									</SelectionQuote>
								</div>
							</div>
							{dock}
						</div>
						{panelOpen && !isWorkbenchFullscreen ? (
							<PanelResizeHandle
								width={state.panelWidth}
								dispatch={dispatch}
								maxWidth={maxSplitPanelWidth(viewportWidth, state.sidebarWidth, state.sidebarOpen)}
							/>
						) : null}
						<ConversationPanel
							ref={panelRef}
							current={current}
							events={events}
							workbench={workbench}
							onWorkbenchChange={commitWorkbench}
							isFullscreen={isWorkbenchFullscreen}
							onToggleFullscreen={handleToggleFullscreen}
							onClose={closeWorkbench}
						/>
					</div>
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
const questionKey = (card: QuestionCard): string => card.id;

/** 审批卡槽位：入场先渲染折叠态，下一帧切展开触发高度过渡；离场反向收起。 */
function ApprovalSlot({
	card,
	leaving,
	currentSessionId,
	sessionName,
}: {
	readonly card: ApprovalCard;
	readonly leaving: boolean;
	readonly currentSessionId: string | undefined;
	readonly sessionName: string | undefined;
}): JSX.Element {
	const [entered, setEntered] = useState(false);
	useEffect(() => {
		const frame = requestAnimationFrame(() => setEntered(true));
		return () => cancelAnimationFrame(frame);
	}, []);
	return (
		<div className={`approval-slot ${leaving ? "is-leaving" : entered ? "" : "is-entering"}`}>
			<div className="approval-slot-inner">
				<ApprovalPanel card={card} currentSessionId={currentSessionId} sessionName={sessionName} />
			</div>
		</div>
	);
}

function ApprovalPanel({
	card,
	currentSessionId,
	sessionName,
}: {
	readonly card: ApprovalCard;
	readonly currentSessionId: string | undefined;
	readonly sessionName: string | undefined;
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
		<div className="decision-card approval-card">
			<div className="card-head">
				<div className="card-title">
					{sessionName === undefined ? null : (
						<span className="decision-session">{t("来自：{name}", { name: sessionName })}</span>
					)}
					{t("需要审批 · {tool}", { tool: card.tool })}
					<small>{reason}</small>
				</div>
			</div>
			<div className="card-body approval-body">
				<pre className="cmd-block">{card.summary}</pre>
				{expanded ? <pre className="cmd-block">{card.preview}</pre> : null}
				<button className="cmd-toggle" onClick={() => setExpanded(!expanded)}>
					{expanded ? t("收起参数") : t("查看参数")}
					<ChevronDownIcon size={12} />
				</button>
			</div>
			<div className="card-actions">
				<button className="act primary" disabled={busy} onClick={() => void respond("allow")}>
					{t("允许一次")}
				</button>
				{card.saveShort !== undefined ? (
					<button className="act" disabled={busy} onClick={() => void respond("allow-session")}>
						{t("本会话允许")}
					</button>
				) : null}
				<button className="act danger" disabled={busy} onClick={() => void respond("deny")}>
					{t("拒绝")}
				</button>
			</div>
		</div>
	);
}

/** 单题的作答状态：选项 label 集合 + Other 自由文本。 */
interface QuestionDraft {
	readonly selected: readonly string[];
	readonly custom: string;
}

/**
 * 提问卡槽位：入场先渲染折叠态，下一帧切展开触发高度过渡；离场反向收起。
 * 用户回答后通过 RPC 回灌 Core，等待工具结果，不作为 user.input 落盘。
 */
function QuestionSlot({
	card,
	leaving,
	currentSessionId,
	sessionName,
}: {
	readonly card: QuestionCard;
	readonly leaving: boolean;
	readonly currentSessionId: string | undefined;
	readonly sessionName: string | undefined;
}): JSX.Element {
	const [entered, setEntered] = useState(false);
	useEffect(() => {
		const frame = requestAnimationFrame(() => setEntered(true));
		return () => cancelAnimationFrame(frame);
	}, []);
	return (
		<div className={`approval-slot ${leaving ? "is-leaving" : entered ? "" : "is-entering"}`}>
			<div className="approval-slot-inner">
				<QuestionPanel card={card} currentSessionId={currentSessionId} sessionName={sessionName} />
			</div>
		</div>
	);
}

/** 待批准计划槽位：与提问/审批卡同一套入场动画，占据输入框位置。 */
function PlanSlot({
	plan,
	running,
	onApprove,
	onRevise,
	onOpenPlan,
}: {
	readonly plan: PlanBlock;
	readonly running: boolean;
	readonly onApprove: () => Promise<void>;
	readonly onRevise: (text: string) => Promise<void>;
	readonly onOpenPlan: (input: PlanPreviewInput) => void;
}): JSX.Element {
	const [entered, setEntered] = useState(false);
	useEffect(() => {
		const frame = requestAnimationFrame(() => setEntered(true));
		return () => cancelAnimationFrame(frame);
	}, []);
	return (
		<div className={`approval-slot ${entered ? "" : "is-entering"}`}>
			<div className="approval-slot-inner">
				<PlanPanel plan={plan} running={running} onApprove={onApprove} onRevise={onRevise} onOpenPlan={onOpenPlan} />
			</div>
		</div>
	);
}

function PlanPanel({
	plan,
	running,
	onApprove,
	onRevise,
	onOpenPlan,
}: {
	readonly plan: PlanBlock;
	readonly running: boolean;
	readonly onApprove: () => Promise<void>;
	readonly onRevise: (text: string) => Promise<void>;
	readonly onOpenPlan: (input: PlanPreviewInput) => void;
}): JSX.Element {
	const t = useT();
	const { heading, body } = planDocumentParts(plan.text);
	const [revision, setRevision] = useState("");
	const [busy, setBusy] = useState(false);
	const inputRef = useRef<HTMLTextAreaElement | null>(null);
	const canSubmit = revision.trim().length > 0 && !busy && !running;

	const approve = async (): Promise<void> => {
		if (busy || running) return;
		setBusy(true);
		try {
			await onApprove();
		} finally {
			setBusy(false);
		}
	};

	const submitRevision = async (): Promise<void> => {
		if (!canSubmit) return;
		setBusy(true);
		try {
			await onRevise(revision.trim());
			setRevision("");
		} finally {
			setBusy(false);
		}
	};

	const open = (): void => onOpenPlan({ text: plan.text });

	return (
		<div className="decision-card plan-card">
			<div className="card-head">
				<div className="card-title">{heading.length > 0 ? heading : t("实施计划")}</div>
				<span className="plan-status is-pending">{t("待批准")}</span>
				<button
					className="card-close"
					aria-label={t("继续修改计划")}
					data-tooltip={t("继续修改计划")}
					onClick={() => inputRef.current?.focus()}
				>
					<XIcon size={14} />
				</button>
			</div>
			<div className="card-body">
				<div
					className="plan-steps is-preview"
					role="button"
					tabIndex={0}
					onClick={open}
					onKeyDown={(event) => {
						if (event.key !== "Enter" && event.key !== " ") return;
						event.preventDefault();
						open();
					}}
				>
					<Markdown text={body.trim()} />
				</div>
				<div className="plan-verify">
					<CircleCheckIcon size={14} />
					<span>{t("批准后按此计划执行；步骤可在对话中继续修改。")}</span>
				</div>
				<div className="plan-actions">
					<button className="opt-row" disabled={busy || running} onClick={() => void approve()}>
						<span className="opt-num">1</span>
						<span className="opt-label">{t("批准并实施")}</span>
						<span className="opt-desc">{t("按此计划开始执行")}</span>
						<ArrowRightIcon size={16} className="opt-arrow" />
					</button>
					<div className="other-row">
						<span className="opt-num">2</span>
						<textarea
							ref={inputRef}
							className="custom-input"
							rows={1}
							value={revision}
							disabled={busy || running}
							placeholder={t("继续修改计划：说明要调整的地方…")}
							onChange={(event) => setRevision(event.target.value)}
							onKeyDown={(event) => {
								// 与提问卡一致：Enter 发送，Shift+Enter 换行，输入法合成期间不拦截。
								if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
								event.preventDefault();
								void submitRevision();
							}}
						/>
					</div>
				</div>
				<div className="card-actions">
					<button className="act primary next-button" disabled={!canSubmit} onClick={() => void submitRevision()}>
						{t("发送")}
						<ArrowUpIcon size={14} />
					</button>
				</div>
			</div>
		</div>
	);
}

function QuestionPanel({
	card,
	currentSessionId,
	sessionName,
}: {
	readonly card: QuestionCard;
	readonly currentSessionId: string | undefined;
	readonly sessionName: string | undefined;
}): JSX.Element {
	const { dispatch } = useApp();
	const t = useT();
	const [drafts, setDrafts] = useState<readonly QuestionDraft[]>(() =>
		card.questions.map(() => ({ selected: [], custom: "" })),
	);
	const [busy, setBusy] = useState(false);
	const [page, setPage] = useState(0);

	/**
	 * 应答失败：贴到当前查看的会话（与审批卡失败同一约定），失败原因不静默。
	 * 没有可见会话时退回控制台——那种情况下界面里没有承载提示的位置。
	 */
	const report = (error: unknown): void => {
		if (currentSessionId !== undefined) {
			dispatch({ type: "inline-notice", sessionId: currentSessionId, tone: "error", text: errorMessage(error) });
		} else {
			console.error(`[moros] ${errorMessage(error)}`);
		}
	};

	const toggle = (questionIndex: number, label: string, multiSelect: boolean): void => {
		setDrafts((current) =>
			current.map((draft, index) => {
				if (index !== questionIndex) return draft;
				if (!multiSelect) return { ...draft, selected: draft.selected.includes(label) ? [] : [label] };
				return {
					...draft,
					selected: draft.selected.includes(label)
						? draft.selected.filter((entry) => entry !== label)
						: [...draft.selected, label],
				};
			}),
		);
	};

	const submit = async (): Promise<void> => {
		if (busy) return;
		setBusy(true);
		try {
			// 只提交真正作答的题：跳过的题不出现在 answers 里，模型能看出哪些题没答。
			const answers = card.questions.flatMap((question, index) => {
				const draft = drafts[index];
				if (draft === undefined) return [];
				const custom = draft.custom.trim();
				const selected = [...draft.selected, ...(custom.length > 0 ? [t("其他")] : [])];
				if (selected.length === 0) return [];
				return [
					{
						question: question.question,
						selected,
						...(custom.length > 0 ? { custom } : {}),
					},
				];
			});
			await call(window.moros.userQuestionRespond(card.id, answers));
		} catch (error) {
			report(error);
			setBusy(false);
		}
	};

	const last = page === card.questions.length - 1;
	const currentDraft = drafts[page];
	const hasAnswer =
		currentDraft !== undefined && (currentDraft.selected.length > 0 || currentDraft.custom.trim().length > 0);

	/** 跳过当前题：清空本题草稿后进入下一题；最后一题没有跳过（只能发送或整份不作答）。 */
	const skipCurrent = (): void => {
		if (busy || last) return;
		setDrafts((current) => current.map((draft, index) => (index === page ? { selected: [], custom: "" } : draft)));
		setPage((current) => Math.min(card.questions.length - 1, current + 1));
	};

	const nextPage = (): void => {
		if (busy || !hasAnswer || last) return;
		setPage((current) => Math.min(card.questions.length - 1, current + 1));
	};

	const decline = async (): Promise<void> => {
		if (busy) return;
		setBusy(true);
		try {
			await call(window.moros.userQuestionDecline(card.id));
		} catch (error) {
			report(error);
			setBusy(false);
		}
	};

	return (
		<div className="decision-card question-card">
			<div className="card-head">
				<div className="card-title">
					{sessionName === undefined ? null : (
						<span className="decision-session">{t("来自：{name}", { name: sessionName })}</span>
					)}
					{card.questions[page]?.question ?? t("请选择以下问题的答案")}
				</div>
				{card.questions.length > 1 ? (
					<div className="card-nav">
						<button
							disabled={page === 0}
							aria-label={t("上一题")}
							onClick={() => setPage((current) => Math.max(0, current - 1))}
						>
							<ChevronLeftIcon size={14} />
						</button>
						<span>
							{page + 1}/{card.questions.length}
						</span>
						<button
							disabled={page === card.questions.length - 1}
							aria-label={t("下一题")}
							onClick={() => setPage((current) => Math.min(card.questions.length - 1, current + 1))}
						>
							<ChevronRightIcon size={14} />
						</button>
					</div>
				) : null}
				<button
					className="card-close"
					aria-label={t("不作答")}
					data-tooltip={t("不作答")}
					onClick={() => void decline()}
				>
					<XIcon size={14} />
				</button>
			</div>
			<div className="card-body">
				{(() => {
					const question = card.questions[page];
					const draft = drafts[page];
					if (question === undefined || draft === undefined) return null;
					return question.options.map((option, index) => {
						const checked = draft.selected.includes(option.label);
						return (
							<button
								className={`opt-row ${checked ? "is-selected" : ""}`}
								key={option.label}
								disabled={busy}
								onClick={() => {
									// 选项只记录选择；翻页/提交由底部「下一步」「发送」触发。
									toggle(page, option.label, question.multiSelect);
								}}
							>
								<span className="opt-num">{index + 1}</span>
								<span className="opt-label">{option.label}</span>
								{option.description === undefined ? null : (
									<span className="opt-desc" title={option.description}>
										{option.description}
									</span>
								)}
								<ArrowRightIcon size={16} className="opt-arrow" />
							</button>
						);
					});
				})()}
				{(() => {
					const question = card.questions[page];
					const draft = drafts[page];
					if (question === undefined || draft === undefined) return null;
					return (
						<div className="other-row">
							<span className="opt-num">{question.options.length + 1}</span>
							<textarea
								className="custom-input"
								value={draft.custom}
								disabled={busy}
								rows={1}
								placeholder={t("其他补充…")}
								onChange={(event) =>
									setDrafts((current) =>
										current.map((entry, i) => (i === page ? { ...entry, custom: event.target.value } : entry)),
									)
								}
								onKeyDown={(event) => {
									// 与主输入框一致：Enter 发送/进入下一题，Shift+Enter 换行；输入法合成期间不拦截。
									if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
									event.preventDefault();
									if (last) {
										if (hasAnswer) void submit();
									} else {
										nextPage();
									}
								}}
							/>
						</div>
					);
				})()}
				<div className="card-actions">
					{last ? null : (
						<button className="act" disabled={busy} onClick={skipCurrent}>
							{t("跳过")}
						</button>
					)}
					{last ? (
						<button className="act primary next-button" disabled={busy || !hasAnswer} onClick={() => void submit()}>
							{t("发送")}
							<ArrowUpIcon size={14} />
						</button>
					) : (
						<button className="act primary next-button" disabled={busy || !hasAnswer} onClick={nextPage}>
							{t("下一步")}
							<ArrowRightIcon size={14} />
						</button>
					)}
				</div>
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
	const [error, setError] = useState<string | undefined>(undefined);
	const { closing, requestClose } = useDialogPresence(() => undefined);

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
	/** 信任操作失败显示在卡片内：信任门是模态遮罩，会话提示会被它挡住。 */
	const accept = async (remember: boolean): Promise<void> => {
		setError(undefined);
		try {
			const trust = await call(window.moros.trustAccept(remember));
			requestClose(() => {
				dispatch({ type: "trust", trust });
				void call(window.moros.modelsList()).then((models) => dispatch({ type: "models", models }));
			});
		} catch (cause) {
			setError(errorMessage(cause));
		}
	};
	const deny = async (): Promise<void> => {
		setError(undefined);
		try {
			const trust = await call(window.moros.trustDeny());
			requestClose(() => {
				dispatch({ type: "trust", trust });
				void call(window.moros.modelsList()).then((models) => dispatch({ type: "models", models }));
			});
		} catch (cause) {
			setError(errorMessage(cause));
		}
	};
	return (
		<div className={`trust-overlay ${closing ? "is-closing" : ""}`}>
			<div
				className={`trust-card ${closing ? "is-closing" : ""}`}
				role="dialog"
				aria-modal="true"
				aria-label={t("信任此文件夹？")}
				ref={cardRef}
			>
				<div className="modal-head trust-heading">
					<span className="trust-icon">
						<ShieldAlertIcon size={20} />
					</span>
					<h2>{t("信任此文件夹？")}</h2>
				</div>
				<p className="trust-intro">
					{t("Moros 和已启用的技能可以读写所列文件夹，并运行相关代码和命令。请仅信任来源可靠的文件夹。")}
				</p>
				<div className="trust-path">
					<FolderIcon size={15} />
					<span>{project.root}</span>
				</div>
				{project.trust.files.length > 0 ? (
					<>
						<div className="trust-files-hint">{t("将加载的工作区文件")}</div>
						<ul className="trust-files">
							{project.trust.files.map((file) => (
								<li key={file} title={file}>
									{fileName(displayPath(file))}
								</li>
							))}
						</ul>
					</>
				) : null}
				<p className="trust-warning">
					{t(
						"信任后，工作区配置、工作区技能与 AGENTS.md 会生效；具体操作仍受审批档位与策略约束。可随时在设置中取消信任。",
					)}
				</p>
				{error !== undefined ? (
					<div className="inline-notice notice-error" role="alert">
						<CircleAlertIcon size={13} />
						<span>{error}</span>
					</div>
				) : null}
				<div className="trust-actions">
					<button className="primary-button" ref={primaryRef} onClick={() => void accept(true)}>
						{t("信任并继续")}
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
		<Modal className="review-modal" title={t("只读审查")} onClose={() => dispatch({ type: "clear-review" })}>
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
		</Modal>
	);
}

/** 右侧面板左缘拖拽手柄：拖动即时更新宽度，松手时持久化（与侧栏手柄行为一致）。 */
function PanelResizeHandle({
	width,
	dispatch,
	maxWidth = MAX_PANEL_WIDTH,
}: {
	readonly width: number;
	readonly dispatch: Dispatch<Action>;
	readonly maxWidth?: number;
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
			Math.min(Math.max(MIN_PANEL_WIDTH, maxWidth), startWidth.current - (event.clientX - startX.current)),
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
