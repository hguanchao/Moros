import { useEffect, useRef, useState } from "react";

/** 与 --duration-fast 保持一致：退场动画播完再卸载浮层菜单。 */
const EXIT_MS = 120;

/**
 * 浮层菜单的统一退场状态：open 变 false 后仍挂载一帧窗口并标记 closing，
 * 让 CSS 播放 menu-*-out；动画结束后再真正卸载。重新打开会取消退场。
 */
export function useMenuPresence(open: boolean): { readonly mounted: boolean; readonly closing: boolean } {
	const [mounted, setMounted] = useState(open);
	const [closing, setClosing] = useState(false);
	const timer = useRef<number | undefined>(undefined);

	useEffect(() => {
		if (open) {
			window.clearTimeout(timer.current);
			timer.current = undefined;
			setClosing(false);
			setMounted(true);
			return;
		}
		if (!mounted) return;
		setClosing(true);
		timer.current = window.setTimeout(() => {
			timer.current = undefined;
			setClosing(false);
			setMounted(false);
		}, EXIT_MS);
	}, [open, mounted]);

	useEffect(
		() => () => {
			window.clearTimeout(timer.current);
		},
		[],
	);

	return { mounted, closing };
}
