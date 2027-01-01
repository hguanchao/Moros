import { useSyncExternalStore, type JSX } from "react";

import { dismissToast, subscribeToast, toastSnapshot } from "../utils/toast.ts";

/** 全局轻提示宿主：顶部居中白卡 + 状态点 + 可选的「撤销 / 查看」文字按钮。 */
export function ToastHost(): JSX.Element | null {
	const toast = useSyncExternalStore(subscribeToast, toastSnapshot, toastSnapshot);
	if (toast === undefined) return null;
	const runAction = (): void => {
		const action = toast.action;
		if (action === undefined) return;
		dismissToast(toast.id);
		void Promise.resolve()
			.then(() => action.run())
			.catch((error: unknown) => {
				console.error(`[moros] 轻提示操作失败：${String(error)}`);
			});
	};
	return (
		<div className="toast-host" role="status" aria-live="polite">
			<div className={`toast tone-${toast.tone}`} key={toast.id}>
				<span className="toast-dot" aria-hidden="true" />
				<span className="toast-message">{toast.message}</span>
				{toast.action === undefined ? null : (
					<button type="button" className="toast-action" onClick={runAction}>
						{toast.action.label}
					</button>
				)}
			</div>
		</div>
	);
}
