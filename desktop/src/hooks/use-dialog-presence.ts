import { useCallback, useEffect, useRef, useState } from "react";

/** 与 --duration-modal-out 保持一致：关闭动画播完再卸载弹窗。 */
const EXIT_MS = 130;

/**
 * 统一弹窗退场：调用 requestClose 后给根节点加 is-closing，动画结束再执行真正关闭。
 * beforeClose 用于“确认后执行动作”，保证动作发生在退场动画之后。
 */
export function useDialogPresence(onClose: () => void): {
	readonly closing: boolean;
	readonly requestClose: (beforeClose?: () => void) => void;
	readonly reset: () => void;
} {
	const [closing, setClosing] = useState(false);
	const timer = useRef<number | undefined>(undefined);
	const onCloseRef = useRef(onClose);

	useEffect(() => {
		onCloseRef.current = onClose;
	}, [onClose]);

	useEffect(
		() => () => {
			window.clearTimeout(timer.current);
		},
		[],
	);

	const requestClose = useCallback((beforeClose?: () => void): void => {
		if (timer.current !== undefined) return;
		setClosing(true);
		timer.current = window.setTimeout(() => {
			timer.current = undefined;
			beforeClose?.();
			onCloseRef.current();
		}, EXIT_MS);
	}, []);

	const reset = useCallback((): void => {
		window.clearTimeout(timer.current);
		timer.current = undefined;
		setClosing(false);
	}, []);

	return { closing, requestClose, reset };
}
