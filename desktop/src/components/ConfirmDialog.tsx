import { createContext, useCallback, useContext, useEffect, useRef, useState, type JSX, type ReactNode } from "react";

import { XIcon } from "./Icons.tsx";
import { useDialogPresence } from "../hooks/use-dialog-presence.ts";
import { useT } from "../i18n/index.tsx";

/** 确认弹窗请求：标题 + 正文 + 确认按钮文案；danger 时确认按钮为危险样式。 */
export interface ConfirmRequest {
	readonly title: string;
	readonly message: string;
	/** 确认按钮文案；缺省为「确定」。 */
	readonly confirmLabel?: string;
	/** 危险操作（删除/回滚等）时确认按钮显示为危险样式。 */
	readonly danger?: boolean;
}

interface ConfirmContextValue {
	readonly confirm: (request: ConfirmRequest) => Promise<boolean>;
}

const ConfirmContext = createContext<ConfirmContextValue | undefined>(undefined);

/**
 * 统一确认弹窗：替代原生 window.confirm，与应用内模态共用一套样式。
 * `confirm()` 返回 Promise<boolean>——确认 true，取消/关闭/Esc false；未决期间再次调用时前者按取消结算。
 */
export function ConfirmProvider({ children }: { readonly children: ReactNode }): JSX.Element {
	const t = useT();
	const [request, setRequest] = useState<ConfirmRequest | undefined>(undefined);
	const resolver = useRef<((confirmed: boolean) => void) | undefined>(undefined);
	const cardRef = useRef<HTMLDivElement | null>(null);
	const cancelRef = useRef<HTMLButtonElement | null>(null);
	const confirmRef = useRef<HTMLButtonElement | null>(null);
	const { closing, requestClose, reset } = useDialogPresence(() => setRequest(undefined));

	const confirm = useCallback(
		(next: ConfirmRequest): Promise<boolean> => {
			reset();
			return new Promise<boolean>((resolve) => {
				resolver.current?.(false);
				resolver.current = resolve;
				setRequest(next);
			});
		},
		[reset],
	);

	const settle = useCallback(
		(confirmed: boolean): void => {
			resolver.current?.(confirmed);
			resolver.current = undefined;
			requestClose();
		},
		[requestClose],
	);

	useEffect(() => {
		if (request === undefined) return;
		const previous = document.activeElement as HTMLElement | null;
		// 危险操作默认聚焦取消，避免用户顺手按 Enter 直接删除。
		(request.danger === true ? cancelRef.current : confirmRef.current)?.focus();
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") {
				event.preventDefault();
				settle(false);
				return;
			}
			if (event.key !== "Tab" || cardRef.current === null) return;
			const items = [
				...cardRef.current.querySelectorAll<HTMLElement>(
					'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
				),
			].filter((element) => element.offsetParent !== null);
			if (items.length === 0) return;
			const first = items[0];
			const last = items.at(-1);
			if (first === undefined || last === undefined) return;
			if (!cardRef.current.contains(document.activeElement)) {
				event.preventDefault();
				first.focus();
				return;
			}
			if (event.shiftKey && document.activeElement === first) {
				event.preventDefault();
				last.focus();
			} else if (!event.shiftKey && document.activeElement === last) {
				event.preventDefault();
				first.focus();
			}
		};
		window.addEventListener("keydown", onKeyDown);
		return () => {
			window.removeEventListener("keydown", onKeyDown);
			previous?.focus();
		};
	}, [request, settle]);

	return (
		<ConfirmContext.Provider value={{ confirm }}>
			{children}
			{request === undefined ? null : (
				<div className={`modal-backdrop ${closing ? "is-closing" : ""}`} onClick={() => settle(false)}>
					<div
						ref={cardRef}
						className={`modal confirm-modal ${closing ? "is-closing" : ""}`}
						role="dialog"
						aria-modal="true"
						aria-label={request.title}
						onClick={(event) => event.stopPropagation()}
					>
						<div className="modal-head">
							<h2>{request.title}</h2>
							<button className="icon-button icon-close" aria-label={t("关闭")} onClick={() => settle(false)}>
								<XIcon size={16} />
							</button>
						</div>
						<p className="confirm-message">{request.message}</p>
						<div className="modal-actions">
							<button ref={cancelRef} className="ghost-button" onClick={() => settle(false)}>
								{t("取消")}
							</button>
							<button
								ref={confirmRef}
								className={request.danger === true ? "danger-button" : "primary-button"}
								onClick={() => settle(true)}
							>
								{request.confirmLabel ?? t("确定")}
							</button>
						</div>
					</div>
				</div>
			)}
		</ConfirmContext.Provider>
	);
}

/** 发起一次应用内确认弹窗；必须在 ConfirmProvider 内使用。 */
export function useConfirm(): ConfirmContextValue {
	const value = useContext(ConfirmContext);
	if (value === undefined) throw new Error("useConfirm must be used inside ConfirmProvider");
	return value;
}
