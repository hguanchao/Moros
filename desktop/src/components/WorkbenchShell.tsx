import {
	createContext,
	useCallback,
	useContext,
	useEffect,
	useMemo,
	useRef,
	useState,
	type JSX,
	type ReactNode,
} from "react";

import type { EventRecord } from "@moros/core";
import type { PlanPreviewInput } from "../shared/contract.ts";
import type { SummaryDetailRequest } from "../utils/summary.ts";
import { call, errorMessage } from "../api/api.ts";
import { ConversationPanel, type ConversationPanelHandle } from "./ConversationPanel.tsx";
import { PanelRightCloseIcon, PanelRightOpenIcon } from "./Icons.tsx";
import { PanelResizeHandle } from "../views/ChatPanels.tsx";
import { useApp } from "../store/state.tsx";
import { useT } from "../i18n/index.tsx";
import { canSplitWorkbench, clampPanelToViewport, maxSplitPanelWidth } from "../utils/layout.ts";
import {
	loadWorkbenchState,
	saveWorkbenchState,
	toggleOpen,
	WORKBENCH_STORAGE_PREFIX,
	type WorkbenchState,
} from "../utils/workbench.ts";

/** 无会话/无记录时用稳定空值：新数组会让下游 memo 和 effect 每帧重算。 */
const EMPTY_EVENTS: readonly EventRecord[] = [];

interface WorkbenchContextValue {
	readonly open: boolean;
	readonly toggle: () => void;
	readonly close: () => void;
	readonly openPlanTab: (input: PlanPreviewInput) => void;
	readonly openSummaryDetail: (input: Omit<SummaryDetailRequest, "nonce">) => void;
	/** 页面内占用 Esc 的界面状态（审批卡、问卷、搜索、弹层等）打开时，Esc 不处理工作台。 */
	readonly setEscBlocked: (blocked: boolean) => void;
}

const WorkbenchContext = createContext<WorkbenchContextValue | undefined>(undefined);

export function useWorkbench(): WorkbenchContextValue {
	const value = useContext(WorkbenchContext);
	if (value === undefined) throw new Error("useWorkbench 必须在 WorkbenchShell 内使用");
	return value;
}

/**
 * 全应用主区壳层：左侧页面内容列 + 拖拽条 + 右侧资源工作台。
 * 面板从标题栏下方贯穿到底，切换页面时常驻；状态按当前会话持久化，新建任务页也可展开显示启动器。
 */
export function WorkbenchShell({ children }: { readonly children: ReactNode }): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const current = state.current;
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
	const [escBlocked, setEscBlocked] = useState(false);
	const panelRef = useRef<ConversationPanelHandle | null>(null);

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

	// 切会话（含新建任务 ↔ 会话）先加载该会话状态，并重置不持久化的临时全屏锁定。
	useEffect(() => {
		const stored = loadWorkbenchState(sessionId);
		workbenchRef.current = { id: sessionId, state: stored };
		setWorkbenchSlot({ id: sessionId, state: stored });
		setFullscreenLock(false);
	}, [sessionId]);

	// 同窗口多标签页/外部修改 localStorage 时同步当前会话工作台状态。
	useEffect(() => {
		const onStorage = (event: StorageEvent): void => {
			if (event.key !== null && event.key !== `${WORKBENCH_STORAGE_PREFIX}${sessionId}`) return;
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

	const toggleWorkbench = useCallback((): void => {
		if (panelOpen) setFullscreenLock(false);
		updateWorkbench((prev) => toggleOpen(prev));
	}, [panelOpen, updateWorkbench]);

	const handleToggleFullscreen = useCallback((): void => {
		if (fullscreenLock) {
			setFullscreenLock(false);
			return;
		}
		if (!canSplit) {
			// 窄屏自动全屏下点“还原/退出全屏”收起工作台，之后拖宽也不自动重新展开。
			closeWorkbench();
			return;
		}
		setFullscreenLock(true);
	}, [canSplit, fullscreenLock, closeWorkbench]);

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

	// Esc 非编辑态退出全屏或收起工作台；严格避让弹窗、菜单、输入态与页面内已占用的 Esc。
	useEffect(() => {
		if (!panelOpen || escBlocked) return;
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
	}, [panelOpen, escBlocked, isWorkbenchFullscreen, fullscreenLock, canSplit, closeWorkbench]);

	const openPlanTab = useCallback((input: PlanPreviewInput): void => {
		panelRef.current?.openPlanTab(input);
	}, []);

	const openSummaryDetail = useCallback((input: Omit<SummaryDetailRequest, "nonce">): void => {
		panelRef.current?.openSummaryDetail(input);
	}, []);

	const events = current === undefined ? EMPTY_EVENTS : (state.events[current.meta.id] ?? EMPTY_EVENTS);

	// 对话页会话态有顶栏开关；新建任务页与其它页面没有对话顶栏，在主区右上角常驻「收起/展开右侧面板」按钮。
	const showPanelToggle = !(state.page === "chat" && current !== undefined);
	const panelToggleLabel = panelOpen ? t("收起右侧面板") : t("展开右侧面板");

	const contextValue = useMemo<WorkbenchContextValue>(
		() => ({
			open: panelOpen,
			toggle: toggleWorkbench,
			close: closeWorkbench,
			openPlanTab,
			openSummaryDetail,
			setEscBlocked,
		}),
		[panelOpen, toggleWorkbench, closeWorkbench, openPlanTab, openSummaryDetail],
	);

	return (
		<WorkbenchContext.Provider value={contextValue}>
			<div className={`main-body ${showPanelToggle ? "has-panel-toggle" : ""}`}>
				<div className="main-content">{children}</div>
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
				{showPanelToggle ? (
					<button
						type="button"
						className={`panel-reopen-button ${panelOpen ? "is-active" : ""}`}
						aria-label={panelToggleLabel}
						data-tooltip={panelToggleLabel}
						aria-pressed={panelOpen}
						onClick={toggleWorkbench}
					>
						{panelOpen ? <PanelRightCloseIcon size={15} /> : <PanelRightOpenIcon size={15} />}
					</button>
				) : null}
			</div>
		</WorkbenchContext.Provider>
	);
}
