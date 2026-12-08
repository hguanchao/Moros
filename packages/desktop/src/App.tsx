import { useEffect, type JSX } from "react";

import { currentNavigationEpoch, useDesktopActions } from "./hooks/actions.ts";
import { call, errorMessage } from "./api/api.ts";
import { ChangesPage } from "./views/ChangesPage.tsx";
import { ChatPage } from "./views/ChatPage.tsx";
import { FilesPage } from "./views/FilesPage.tsx";
import { SettingsApp } from "./views/SettingsApp.tsx";
import { TracePage } from "./views/TracePage.tsx";
import { Sidebar } from "./components/Sidebar.tsx";
import { SidebarResizeHandle } from "./components/SidebarResizeHandle.tsx";
import { TitleBar } from "./components/TitleBar.tsx";
import { TooltipHost } from "./components/Tooltip.tsx";
import { applyStreamDelta, applyToolOutputDelta, resetLiveText } from "./store/live.ts";
import { useApp } from "./store/state.tsx";
import { t as tr } from "./i18n/index.tsx";
import { clampSidebarToViewport } from "./utils/layout.ts";

const isMac = navigator.platform.toLowerCase().includes("mac");
/** 主题切换颜色过渡时长；与 base.css 中 data-theme-transition 的过渡时长保持一致。 */
const THEME_TRANSITION_MS = 150;
/** 主题切换过渡类的清理定时器；连续切换时先清掉上一次。 */
let themeTransitionTimer: number | undefined;

export function App(): JSX.Element {
	const { state, dispatch } = useApp();
	const actions = useDesktopActions();

	useEffect(() => {
		let cancelled = false;
		const off = window.moros.onPush((message) => {
			// 流式增量只进正文存储：走 reducer 会让所有 useApp 消费者跟着 25Hz 重渲染
			if (message.type === "stream") {
				applyStreamDelta(message.sessionId, message.kind, message.delta);
				return;
			}
			if (message.type === "tool-output") {
				applyToolOutputDelta(message.sessionId, message.toolCallId, message.delta);
				return;
			}
			if (message.type === "retry") resetLiveText(message.sessionId);
			if (message.type === "run" && (message.state === "idle" || message.state === "error")) {
				resetLiveText(message.sessionId);
			}
			if (message.type === "session-cleared") resetLiveText(message.sessionId);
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
			void window.moros.windowSetTheme(resolved === "dark");
		};
		apply();
		if (state.theme !== "auto") return;
		query.addEventListener("change", apply);
		return () => query.removeEventListener("change", apply);
	}, [state.theme, dispatch]);

	// 侧栏与右侧面板宽度：渲染层即时应用，拖拽结束时由宿主持久化；覆盖 CSS 默认与响应式断点。
	useEffect(() => {
		document.documentElement.style.setProperty("--sidebar-width", `${state.sidebarWidth}px`);
	}, [state.sidebarWidth]);

	useEffect(() => {
		document.documentElement.style.setProperty("--panel-width", `${state.panelWidth}px`);
	}, [state.panelWidth]);

	// 窗口收窄时自动收窄侧栏，为内容区保底；窗口放大不自动放宽，避免覆盖用户设定。
	useEffect(() => {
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
	}, [state.sidebarWidth, state.sidebarOpen, dispatch]);

	// 界面字号：只缩放文字，图标与布局尺寸保持不变
	useEffect(() => {
		document.documentElement.style.setProperty("--ui-scale", String(state.uiFontSize / 14));
	}, [state.uiFontSize]);

	// 代码区设置：主题随当前生效的浅/深外观选择，字号/行号/换行以 CSS 变量与 data 属性下发。
	useEffect(() => {
		const ui = state.settings?.config.ui;
		if (ui === undefined) return;
		const root = document.documentElement;
		root.style.setProperty("--code-font-size", `${ui.codeFontSize}px`);
		root.dataset.codeLineNumbers = String(ui.codeLineNumbers);
		root.dataset.codeWrap = String(ui.codeWrap);
		root.dataset.codeTheme = state.resolvedTheme === "dark" ? ui.codeThemeDark : ui.codeThemeLight;
	}, [state.settings, state.resolvedTheme]);

	useEffect(() => {
		const onKeyDown = (event: KeyboardEvent): void => {
			const modifier = isMac ? event.metaKey : event.ctrlKey;
			if (!modifier) return;
			if (event.key.toLowerCase() === "b") {
				event.preventDefault();
				dispatch({ type: "sidebar", open: !state.sidebarOpen });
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
					console.error(`[moros] 打开项目失败：${errorMessage(error)}`);
					dispatch({ type: "error", message: tr("打开项目失败：{message}", { message: errorMessage(error) }) });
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
	}, [state.sidebarOpen, state.ready, actions, dispatch]);

	if (!state.ready) return <div className="app" aria-hidden="true" />;

	return (
		<div
			className="app"
			data-platform={state.app?.platform ?? (isMac ? "darwin" : "win32")}
			data-has-project={state.project?.target.kind === "project" ? "true" : "false"}
		>
			<TitleBar
				sidebarOpen={state.sidebarOpen}
				onToggleSidebar={() => dispatch({ type: "sidebar", open: !state.sidebarOpen })}
			/>
			{state.page === "settings" ? (
				<SettingsApp />
			) : (
				<div className="app-body">
					<Sidebar open={state.sidebarOpen} />
					{state.sidebarOpen ? <SidebarResizeHandle width={state.sidebarWidth} dispatch={dispatch} /> : null}
					<main className="main">
						{state.page === "chat" ? <ChatPage /> : null}
						{state.page === "files" ? <FilesPage /> : null}
						{state.page === "changes" ? <ChangesPage /> : null}
						{state.page === "trace" ? <TracePage /> : null}
					</main>
				</div>
			)}
			<TooltipHost />
		</div>
	);
}
