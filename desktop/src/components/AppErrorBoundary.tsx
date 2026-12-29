import { Component, type ErrorInfo, type ReactNode } from "react";

import { currentLocale, translate } from "../i18n/index.tsx";

interface AppErrorBoundaryProps {
	readonly children: ReactNode;
}

interface AppErrorBoundaryState {
	readonly error: Error | undefined;
}

/** 渲染层未捕获异常兜底：避免整窗白屏，只保留错误说明与重新加载入口。 */
export class AppErrorBoundary extends Component<AppErrorBoundaryProps, AppErrorBoundaryState> {
	override state: AppErrorBoundaryState = { error: undefined };

	static getDerivedStateFromError(error: unknown): AppErrorBoundaryState {
		return { error: error instanceof Error ? error : new Error(String(error)) };
	}

	override componentDidCatch(error: Error, info: ErrorInfo): void {
		console.error("[moros] renderer error boundary", error, info.componentStack);
	}

	override render(): ReactNode {
		const { error } = this.state;
		if (error === undefined) return this.props.children;
		const locale = currentLocale();
		return (
			<div className="app-error-fallback" role="alert">
				<h1>{translate(locale, "界面出现错误")}</h1>
				<p>{translate(locale, "请重新加载应用。如果问题持续出现，请重启应用。")}</p>
				{error.message.length > 0 ? <pre className="app-error-detail">{error.message}</pre> : null}
				<button type="button" className="ghost-button" onClick={() => window.location.reload()}>
					{translate(locale, "重新加载")}
				</button>
			</div>
		);
	}
}

export type { AppErrorBoundaryProps as ErrorBoundaryProps };
