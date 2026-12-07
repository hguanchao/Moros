import type { JSX } from "react";

import { CircleAlertIcon, XIcon } from "./Icons.tsx";
import { useT } from "../i18n/index.tsx";
import type { InlineNotice, RunError } from "../store/state.tsx";

/**
 * 输入框上方的提示区：会话警告 + 最近一次运行错误条。
 * 运行错误的动作按钮按类型显隐（瞬时错误可重试，模型绑定错误引导切换模型）。
 */
export function NoticeBar({
	error,
	notices,
	onRetry,
	onSwitchModel,
	onDismissError,
}: {
	readonly error: RunError | undefined;
	readonly notices: readonly InlineNotice[];
	readonly onRetry: () => void;
	readonly onSwitchModel: () => void;
	readonly onDismissError: () => void;
}): JSX.Element | null {
	const t = useT();
	if (error === undefined && notices.length === 0) return null;
	return (
		<div className="notice-bar">
			{notices.map((notice, index) => (
				<div className={`inline-notice notice-${notice.tone}`} key={`notice-${index}`}>
					<CircleAlertIcon size={13} />
					<span>{notice.text}</span>
				</div>
			))}
			{error === undefined ? null : (
				<div className="inline-notice notice-error" role="alert">
					<CircleAlertIcon size={13} />
					<span className="notice-bar-text">{error.text}</span>
					{error.retry || error.switchModel ? (
						<div className="notice-bar-actions">
							{error.retry ? (
								<button type="button" className="ghost-button small" onClick={onRetry}>
									{t("重试")}
								</button>
							) : null}
							{error.switchModel ? (
								<button type="button" className="ghost-button small" onClick={onSwitchModel}>
									{t("切换模型")}
								</button>
							) : null}
						</div>
					) : null}
					<button type="button" className="icon-button" aria-label={t("关闭错误提示")} onClick={onDismissError}>
						<XIcon size={12} />
					</button>
				</div>
			)}
		</div>
	);
}
