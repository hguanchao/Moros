import { lazy, Suspense, useCallback, useEffect, useRef, useState, type JSX } from "react";

import { currentNavigationEpoch, useDesktopActions } from "./hooks/actions.ts";
import { call, errorMessage } from "./api/api.ts";
import { ChangesPage } from "./views/ChangesPage.tsx";
import { ChatPage } from "./views/ChatPage.tsx";
import { FilesPage } from "./views/FilesPage.tsx";
import { TracePage } from "./views/TracePage.tsx";
import { Sidebar } from "./components/Sidebar.tsx";
import { SidebarResizeHandle } from "./components/SidebarResizeHandle.tsx";
import { WorkbenchShell } from "./components/WorkbenchShell.tsx";
import { QuickPicker } from "./components/QuickPicker.tsx";
import { TitleBar } from "./components/TitleBar.tsx";
import { TooltipHost } from "./components/Tooltip.tsx";
import { FocusRingHost } from "./components/FocusRingHost.tsx";
import { ToastHost } from "./components/ToastHost.tsx";
import { resetLiveText, routeLivePush } from "./store/live.ts";
import { useApp } from "./store/state.tsx";
import { t as tr } from "./i18n/index.tsx";
import { clampSidebarToViewport, isSidebarDrawer } from "./utils/layout.ts";

const isMac = navigator.platform.toLowerCase().includes("mac");
/** 设置页按需加载：主界面启动时不必解析设置页与提供商配置组件。 */
const SettingsApp = lazy(() => import("./views/SettingsApp.tsx").then((module) => ({ default: module.SettingsApp })));
/** 主题切换颜色过渡时长；与 base.css 中 data-theme-transition 的过渡时长保持一致。 */
const THEME_TRANSITION_MS = 360;
/** 主题切换过渡类的清理定时器；连续切换时先清掉上一次。 */
let themeTransitionTimer: number | undefined;

export function App(): JSX.Element {
	const { state, dispatch } = useApp();
	const actions = useDesktopActions();
	// 窄窗（<1024px）侧栏改为左侧临时抽屉：打开态不持久化，跨断点自动关闭。
	const [drawerMode, setDrawerMode] = useState(() => isSidebarDrawer(window.innerWidth));
	const [drawerOpen, setDrawerOpen] = useState(false);
	const [quickPickOpen, setQuickPickOpen] = useState(false);
	const sidebarToggleRef = useRef<HTMLButtonElement | null>(null);
	const drawerPage = drawerMode && state.page !== "settings";
	const openQuickPick = useCallback((): void => setQuickPickOpen(true), []);
	const closeQuickPick = useCallback((): void => setQuickPickOpen(false), []);

	const closeDrawer = useCallback((): void => {
		if (!drawerOpen) return;
		setDrawerOpen(false);
		sidebarToggleRef.current?.focus({ preventScroll: true });
	}, [drawerOpen]);

	const toggleSidebar = useCallback((): void => {
		// 设置页使用独立导航（沿用 sidebarOpen），不进入抽屉形态。
		if (drawerMode && state.page !== "settings") {
			if (drawerOpen) {
				setDrawerOpen(false);
				sidebarToggleRef.current?.focus({ preventScroll: true });
			} else {
				setDrawerOpen(true);
			}
			return;
		}
		dispatch({ type: "sidebar", open: !state.sidebarOpen });
	}, [drawerMode, drawerOpen, state.page, state.sidebarOpen, dispatch]);

	useEffect(() => {
		let cancelled = false;
		const off = window.moros.onPush((message) => {
			// 流式增量只进正文存储：走 reducer 会让所有 useApp 消费者跟着 25Hz 重渲染
			if (routeLivePush(message)) return;
			// 中止时的部分响应已经由事件流提供：清掉实时增量，避免同一段正文短暂出现两份。
			if (
				message.type === "event" &&
				message.event.type === "llm.response" &&
				message.event.payload.stopReason === "aborted"
			) {
				resetLiveText(message.sessionId);
			}
			dispatch({ type: "push", message });
			// 宿主删除当前会话后主动激活下一条：reducer 只设置了 current，
			// 事件流尚未加载，必须在这里 hydrate，否则对话区显示空态。
			if (message.type === "session-activated") {
				void actions.hydrate(message.view).catch((error: unknown) => {
					if (!cancelled) console.warn(`[moros] 无法加载切换后的会话：${errorMessage(error)}`);
				});
			}
			if (
				message.type !== "event" ||
				message.event.type !== "user.input" ||
				message.event.payload.replacesInputSeq === undefined
			) {
				return;
			}
			// 替换可能让此前不在最近一页里的前文重新可见。
			const { sessionId } = message;
			void call(window.moros.sessionsEvents(sessionId))
				.then((page) => {
					if (!cancelled) dispatch({ type: "events", sessionId, page });
				})
				.catch((error: unknown) => {
					if (!cancelled) console.warn(`[moros] 无法刷新已编辑的对话：${errorMessage(error)}`);
				});
		});
		const epoch = currentNavigationEpoch();
		void (async () => {
			try {
				const app = await call(window.moros.appState());
				const settings = await call(window.moros.settingsGet()).catch((error: unknown) => {
					console.warn(`[moros] 无法加载设置：${errorMessage(error)}`);
					return undefined;
				});
				if (cancelled) return;
				const shouldRestoreSession = epoch === currentNavigationEpoch();
				dispatch({ type: "init", app, shouldRestoreSession, ...(settings === undefined ? {} : { settings }) });
				if (shouldRestoreSession && app.project?.session !== undefined) {
					await actions.hydrate(app.project.session, epoch);
				}
			} catch (error) {
				if (!cancelled)
					dispatch({ type: "error", message: tr("无法加载工作区：{message}", { message: errorMessage(error) }) });
			}
		})();
		return () => {
			cancelled = true;
			off();
		};
	}, [dispatch, actions.hydrate]);

	useEffect(() => {
		if (!state.ready) return;
		void actions.refreshSessions().catch((error: unknown) => {
			console.warn(`[moros] 无法刷新会话列表：${errorMessage(error)}`);
		});
	}, [state.ready, state.sessionsVersion, actions.refreshSessions, dispatch]);

	useEffect(() => {
		const query = window.matchMedia("(prefers-color-scheme: dark)");
		const apply = (): void => {
			const resolved = state.theme === "auto" ? (query.matches ? "dark" : "light") : state.theme;
			// 切换瞬间临时挂上颜色过渡类，150ms 后移除，避免常驻 transition 干扰其它动效
			const root = document.documentElement;
			const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
			window.clearTimeout(themeTransitionTimer);
			if (!reducedMotion) root.dataset.themeTransition = "";
			root.dataset.theme = resolved;
			root.dataset.themeChoice = state.theme;
			if (!reducedMotion) {
				themeTransitionTimer = window.setTimeout(() => {
					delete root.dataset.themeTransition;
				}, THEME_TRANSITION_MS);
			}
			dispatch({ type: "resolved-theme", theme: resolved });
			// 强制主题会连带把 webview 的 prefers-color-scheme 钉在强制值上；「系统」必须交还控制权（null），
			// 否则切回「系统」时 query.matches 读到的仍是上次强制值，系统主题变化也收不到 change。
			void window.moros.windowSetTheme(state.theme === "auto" ? null : resolved === "dark");
		};
		apply();
		if (state.theme !== "auto") return;
		query.addEventListener("change", apply);
		return () => query.removeEventListener("change", apply);
	}, [state.theme, dispatch]);

	// 侧栏与右侧面板宽度：渲染层即时应用，拖拽结束时由宿主持久化；覆盖 CSS 默认与响应式断点。
	// 抽屉模式下侧栏不占文档流宽度：写 0px 让 --content-max 公式按无侧栏计算，且不改持久化宽度。
	useEffect(() => {
		document.documentElement.style.setProperty("--sidebar-width", drawerPage ? "0px" : `${state.sidebarWidth}px`);
	}, [state.sidebarWidth, drawerPage]);

	useEffect(() => {
		document.documentElement.style.setProperty("--panel-width", `${state.panelWidth}px`);
	}, [state.panelWidth]);

	// 断点监听：只在跨 1024px 时更新（同值 setState 不触发重渲染），跨断点自动关抽屉。
	useEffect(() => {
		const apply = (): void => setDrawerMode(isSidebarDrawer(window.innerWidth));
		apply();
		window.addEventListener("resize", apply);
		return () => window.removeEventListener("resize", apply);
	}, []);

	useEffect(() => {
		setDrawerOpen(false);
	}, [drawerMode]);

	// 抽屉打开时锁定页面滚动。
	useEffect(() => {
		const root = document.documentElement;
		root.classList.toggle("is-drawer-open", drawerPage && drawerOpen);
		return () => root.classList.remove("is-drawer-open");
	}, [drawerPage, drawerOpen]);

	// 窗口收窄时自动收窄侧栏，为内容区保底；抽屉模式不写回持久化宽度。
	useEffect(() => {
		if (drawerPage) return;
		const apply = (): void => {
			const next = clampSidebarToViewport(state.sidebarWidth, window.innerWidth, state.sidebarOpen);
			if (next === undefined) return;
			dispatch({ type: "sidebar-width", width: next });
			void call(window.moros.sidebarSetWidth(next)).catch((error: unknown) => {
				console.warn(`[moros] 无法保存侧栏宽度：${errorMessage(error)}`);
			});
		};
		apply();
		window.addEventListener("resize", apply);
		return () => window.removeEventListener("resize", apply);
	}, [drawerPage, state.sidebarWidth, state.sidebarOpen, dispatch]);

	// 界面字号：只缩放文字，图标与布局尺寸保持不变
	useEffect(() => {
		document.documentElement.style.setProperty("--ui-scale", String(state.uiFontSize / 14));
	}, [state.uiFontSize]);

	// 代码区样式：外观主题决定浅/深代码主题，字号/行号/换行读取外观设置
	const codeUi = state.settings?.config.ui;
	useEffect(() => {
		const root = document.documentElement;
		root.style.setProperty("--code-font-size", `${codeUi?.codeFontSize ?? 12}px`);
		root.dataset.codeLineNumbers = String(codeUi?.codeLineNumbers ?? true);
		root.dataset.codeWrap = String(codeUi?.codeWrap ?? true);
		const codeTheme =
			state.resolvedTheme === "dark"
				? (codeUi?.codeThemeDark ?? "github-dark")
				: (codeUi?.codeThemeLight ?? "github-light");
		root.dataset.codeTheme = codeTheme;
	}, [
		codeUi?.codeFontSize,
		codeUi?.codeLineNumbers,
		codeUi?.codeThemeDark,
		codeUi?.codeThemeLight,
		codeUi?.codeWrap,
		state.resolvedTheme,
	]);

	useEffect(() => {
		const onKeyDown = (event: KeyboardEvent): void => {
			const modifier = isMac ? event.metaKey : event.ctrlKey;
			if (!modifier) return;
			if (event.key.toLowerCase() === "k") {
				event.preventDefault();
				if (!event.repeat) setQuickPickOpen((open) => !open);
				return;
			}
			if (event.key.toLowerCase() === "b") {
				event.preventDefault();
				toggleSidebar();
				return;
			}
			if (event.key === ",") {
				event.preventDefault();
				dispatch({ type: "page", page: "settings" });
				return;
			}
			if (event.key.toLowerCase() === "o") {
				event.preventDefault();
				if (!state.ready) return;
				void actions.openProjectDialog().catch((error: unknown) => {
					console.error(`[moros] 打开工作区失败：${errorMessage(error)}`);
					dispatch({ type: "error", message: tr("打开工作区失败：{message}", { message: errorMessage(error) }) });
				});
				return;
			}
			if (event.key.toLowerCase() === "n") {
				event.preventDefault();
				actions.newTask();
			}
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, [state.ready, actions, dispatch, toggleSidebar]);

	if (!state.ready) return <div className="app" aria-hidden="true" />;

	return (
		<div
			className="app"
			data-platform={state.app?.platform ?? (isMac ? "darwin" : "win32")}
			data-has-project={state.project?.target.kind === "project" ? "true" : "false"}
		>
			<TitleBar
				sidebarOpen={drawerPage ? drawerOpen : state.sidebarOpen}
				onToggleSidebar={toggleSidebar}
				toggleRef={sidebarToggleRef}
				quickPickOpen={quickPickOpen}
				onOpenQuickPick={openQuickPick}
			/>
			{state.page === "settings" ? (
				<Suspense fallback={null}>
					<SettingsApp />
				</Suspense>
			) : (
				<div className="app-body" data-sidebar-drawer={drawerMode ? "true" : "false"}>
					{drawerMode && drawerOpen ? <div className="sidebar-scrim" aria-hidden="true" onClick={closeDrawer} /> : null}
					<Sidebar
						open={drawerMode ? drawerOpen : state.sidebarOpen}
						drawer={drawerMode}
						onClose={closeDrawer}
						onNavigate={closeDrawer}
					/>
					{!drawerMode && state.sidebarOpen ? (
						<SidebarResizeHandle width={state.sidebarWidth} dispatch={dispatch} />
					) : null}
					<main className="main">
						<WorkbenchShell>
							{state.page === "chat" ? <ChatPage /> : null}
							{state.page === "files" ? <FilesPage /> : null}
							{state.page === "changes" ? <ChangesPage /> : null}
							{state.page === "trace" ? <TracePage /> : null}
						</WorkbenchShell>
					</main>
				</div>
			)}
			<QuickPicker open={quickPickOpen} onClose={closeQuickPick} onToggleSidebar={toggleSidebar} />
			<TooltipHost />
			<FocusRingHost />
			<ToastHost />
		</div>
	);
}
