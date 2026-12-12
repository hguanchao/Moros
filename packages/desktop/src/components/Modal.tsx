import { useRef, type JSX, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";

import { useDialogPresence } from "../hooks/use-dialog-presence.ts";
import { useModalFocus } from "../hooks/use-modal-focus.ts";
import { XIcon } from "./Icons.tsx";
import { useT } from "../i18n/index.tsx";

/**
 * 应用内通用模态框：统一遮罩、卡片、标题栏、关闭按钮、焦点约束和进出动画。
 * 调用方只提供标题、内容和可选底部操作；尺寸/语义样式用 className 追加。
 */
export function Modal({
	title,
	onClose,
	children,
	footer,
	className,
	backdropClassName,
	headClassName,
	icon,
	ariaLabel,
	initialFocusRef,
	closeDisabled = false,
}: {
	readonly title: ReactNode;
	readonly onClose: () => void;
	readonly children: ReactNode;
	/** 底部操作；传函数可拿到 close()，便于“保存后关闭”。 */
	readonly footer?: ReactNode | ((close: () => void) => ReactNode);
	/** 追加到卡片的类名，如 confirm-modal / discover-modal / trust-card。 */
	readonly className?: string;
	/** 追加到遮罩的类名，如 trust-overlay。 */
	readonly backdropClassName?: string;
	readonly headClassName?: string;
	readonly icon?: ReactNode;
	readonly ariaLabel?: string;
	readonly initialFocusRef?: RefObject<HTMLElement | null>;
	/** 保存等忙碌场景下禁用遮罩/标题栏关闭，避免误关。 */
	readonly closeDisabled?: boolean;
}): JSX.Element {
	const t = useT();
	const cardRef = useRef<HTMLDivElement | null>(null);
	const { closing, requestClose } = useDialogPresence(onClose);
	useModalFocus(true, () => requestClose(), cardRef, initialFocusRef);
	const close = (): void => requestClose();

	const cardClass = ["modal", className, closing ? "is-closing" : ""].filter(Boolean).join(" ");
	const backdropClass = ["modal-backdrop", backdropClassName, closing ? "is-closing" : ""].filter(Boolean).join(" ");

	return createPortal(
		<div className={backdropClass} onClick={() => (closeDisabled ? undefined : requestClose())}>
			<div
				ref={cardRef}
				className={cardClass}
				role="dialog"
				aria-modal="true"
				aria-label={ariaLabel ?? (typeof title === "string" ? title : undefined)}
				onClick={(event) => event.stopPropagation()}
			>
				<div className={`modal-head ${headClassName ?? ""}`}>
					{icon === undefined ? null : icon}
					<h2>{title}</h2>
					<button
						type="button"
						className="icon-button icon-close"
						aria-label={t("关闭")}
						disabled={closeDisabled}
						onClick={() => requestClose()}
					>
						<XIcon size={16} />
					</button>
				</div>
				<div className="modal-content">{children}</div>
				{footer === undefined ? null : (
					<div className="modal-actions">{typeof footer === "function" ? footer(close) : footer}</div>
				)}
			</div>
		</div>,
		document.body,
	);
}
