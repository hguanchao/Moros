import { useEffect, useRef, type RefObject } from "react";

const FOCUSABLE =
	'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

/**
 * 模态弹窗的键盘约束：打开时把焦点移入卡片，Tab 在卡片内循环，Escape 关闭，
 * 关闭后把焦点还给打开前的元素。调用方只需把返回的 ref 挂到卡片上。
 */
export function useModalFocus(
	open: boolean,
	onClose: () => void,
	cardRef: RefObject<HTMLElement | null>,
	initialFocusRef?: RefObject<HTMLElement | null>,
): void {
	const closeRef = useRef(onClose);
	useEffect(() => {
		closeRef.current = onClose;
	}, [onClose]);

	useEffect(() => {
		if (!open) return;
		const previous = document.activeElement as HTMLElement | null;
		const card = cardRef.current;
		// 优先聚焦调用方指定的按钮；表单元素可能已经用 autoFocus 取得焦点，不要抢到关闭按钮上。
		if (initialFocusRef?.current != null) {
			initialFocusRef.current.focus();
		} else if (card !== null && !card.contains(document.activeElement)) {
			card.querySelector<HTMLElement>(FOCUSABLE)?.focus();
		}

		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") {
				event.preventDefault();
				closeRef.current();
				return;
			}
			if (event.key !== "Tab" || cardRef.current === null) return;
			const items = [...cardRef.current.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
				(element) => element.offsetParent !== null,
			);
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
	}, [open, cardRef, initialFocusRef]);
}
