import { createRoot } from "react-dom/client";

import { App } from "./App.tsx";
import { AppErrorBoundary } from "./components/AppErrorBoundary.tsx";
import { installTauriBridge } from "./bridge/tauri.ts";
import { AppProvider, useApp } from "./store/state.tsx";
import { ConfirmProvider } from "./components/ConfirmDialog.tsx";
import { I18nProvider } from "./i18n/index.tsx";
import "./assets/styles/styles.css";

installTauriBridge();

const container = document.getElementById("root");
if (container === null) throw new Error("Renderer root element is missing");

/** 语言来自全局设置；设置加载前按 auto 跟随系统。 */
function Root() {
	const { state } = useApp();
	return (
		<I18nProvider choice={state.settings?.config.ui.language ?? "auto"}>
			<ConfirmProvider>
				<App />
			</ConfirmProvider>
		</I18nProvider>
	);
}

// 不用 StrictMode：开发态的双重 effect 会重复调用主进程的初始化与事件订阅。
createRoot(container).render(
	<AppErrorBoundary>
		<AppProvider>
			<Root />
		</AppProvider>
	</AppErrorBoundary>,
);
