import { useEffect, type JSX, type RefObject } from "react";

import { call, errorMessage } from "../api/api.ts";
import { useDesktopActions } from "../hooks/actions.ts";
import {
	ArrowLeftIcon,
	ArrowRightIcon,
	MaximizeIcon,
	MinusIcon,
	PanelLeftCloseIcon,
	PanelLeftOpenIcon,
	RestoreIcon,
	SearchIcon,
	XIcon,
} from "./Icons.tsx";
import { useApp } from "../store/state.tsx";
import { useT } from "../i18n/index.tsx";

export interface TitleBarProps {
	readonly sidebarOpen: boolean;
	readonly onToggleSidebar: () => void;
	/** 抽屉关闭后把焦点归还给侧栏开关按钮。 */
	readonly toggleRef?: RefObject<HTMLButtonElement | null>;
	readonly quickPickOpen: boolean;
	readonly onOpenQuickPick: () => void;
}

/** Windows 11 风格标题栏：左侧侧栏开关、全局搜索与前进/后退（设置页隐藏导航），右侧自绘窗口控制。 */
export function TitleBar({
	sidebarOpen,
	onToggleSidebar,
	toggleRef,
	quickPickOpen,
	onOpenQuickPick,
}: TitleBarProps): JSX.Element {
	const { state, dispatch } = useApp();
	const actions = useDesktopActions();
	const t = useT();
	const isMac = state.app?.platform === "darwin";
	// 设置页是独立视图，不参与历史导航，隐藏整组导航按钮。
	const inSettings = state.page === "settings";
	const canGoBack = state.historyIndex > 0;
	const canGoForward = state.historyIndex < state.history.length - 1;
	const report = (error: unknown): void => {
		console.error(`[moros] ${errorMessage(error)}`);
	};

	useEffect(() => {
		void call(window.moros.windowState())
			.then((windowState) => {
				dispatch({ type: "push", message: { type: "window-state", state: windowState } });
			})
			.catch(() => undefined);
	}, [dispatch]);

	return (
		<header
			className="titlebar"
			data-tauri-drag-region
			onDoubleClick={(event) => {
				if ((event.target as HTMLElement).closest("button") !== null) return;
				void window.moros.windowToggleMaximize();
			}}
		>
			<div className="titlebar-left">
				<button
					ref={toggleRef}
					className={`titlebar-toggle ${sidebarOpen ? "is-active" : ""}`}
					aria-label={sidebarOpen ? t("收起侧栏") : t("展开侧栏")}
					data-tooltip={sidebarOpen ? t("收起侧栏") : t("展开侧栏")}
					onClick={onToggleSidebar}
				>
					{sidebarOpen ? <PanelLeftCloseIcon size={16} /> : <PanelLeftOpenIcon size={16} />}
				</button>
				<button
					className={`titlebar-toggle titlebar-search-trigger ${quickPickOpen ? "is-active" : ""}`}
					aria-label={t("打开全局搜索")}
					aria-haspopup="dialog"
					aria-expanded={quickPickOpen}
					aria-keyshortcuts={isMac ? "Meta+K" : "Control+K"}
					data-tooltip={t("全局搜索（{shortcut}）", { shortcut: isMac ? "⌘K" : "Ctrl K" })}
					onClick={onOpenQuickPick}
				>
					<SearchIcon size={16} />
				</button>
				{inSettings ? null : (
					<div className="titlebar-nav">
						<button
							className="titlebar-action"
							aria-label={t("后退")}
							disabled={!canGoBack}
							onClick={() => void actions.goBack().catch(report)}
						>
							<ArrowLeftIcon size={16} />
						</button>
						<button
							className="titlebar-action"
							aria-label={t("前进")}
							disabled={!canGoForward}
							onClick={() => void actions.goForward().catch(report)}
						>
							<ArrowRightIcon size={16} />
						</button>
					</div>
				)}
			</div>
			{isMac ? null : (
				<div className="caption-group">
					<button className="caption" aria-label={t("最小化")} onClick={() => void window.moros.windowMinimize()}>
						<MinusIcon size={14} />
					</button>
					<button
						className="caption"
						aria-label={state.windowMaximized ? t("向下还原") : t("最大化")}
						onClick={() => void window.moros.windowToggleMaximize()}
					>
						{state.windowMaximized ? <RestoreIcon size={14} /> : <MaximizeIcon size={14} />}
					</button>
					<button
						className="caption caption-close"
						aria-label={t("关闭")}
						onClick={() => void window.moros.windowClose()}
					>
						<XIcon size={14} />
					</button>
				</div>
			)}
		</header>
	);
}
