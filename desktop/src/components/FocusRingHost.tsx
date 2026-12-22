import { useEffect } from "react";

const WINDOW_MS = 200;

/**
 * 全局焦点框策略：只有用户主动用 Tab / 方向键导航时才显示 focus-visible 外框。
 * 鼠标点击、菜单打开时自动聚焦、Esc 关闭后归还焦点都属于程序性聚焦，统一抑制，
 * 避免界面上残留一个看起来像「被选中」的方框。
 */
export function FocusRingHost(): null {
	useEffect(() => {
		let allowUntil = 0;
		const onKeyDown = (event: KeyboardEvent): void => {
			if (["Tab", "ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight"].includes(event.key)) {
				allowUntil = Date.now() + WINDOW_MS;
			}
		};
		const onPointerDown = (): void => {
			allowUntil = 0;
		};
		const onFocusIn = (event: FocusEvent): void => {
			if (Date.now() < allowUntil) return;
			const target = event.target;
			if (!(target instanceof HTMLElement)) return;
			// 用 data 属性而非 className：React 重渲染不会把临时标记清掉。
			target.dataset.noFocusRing = "true";
			const clear = (): void => {
				delete target.dataset.noFocusRing;
				target.removeEventListener("blur", clear);
			};
			target.addEventListener("blur", clear);
		};
		document.addEventListener("keydown", onKeyDown, true);
		document.addEventListener("pointerdown", onPointerDown, true);
		document.addEventListener("focusin", onFocusIn, true);
		return () => {
			document.removeEventListener("keydown", onKeyDown, true);
			document.removeEventListener("pointerdown", onPointerDown, true);
			document.removeEventListener("focusin", onFocusIn, true);
		};
	}, []);
	return null;
}
