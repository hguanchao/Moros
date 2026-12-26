import { useCallback, useEffect, useRef, useState } from "react";

/**
 * 观测面板内容容器宽度（用于工作台内嵌页面按容器宽度切单页/双栏，而非按窗口宽度）。
 * jsdom 无 ResizeObserver 时退回 initialWidth（测试中可通过参数指定初始容器宽）。
 */
export function useContainerWidth<T extends HTMLElement = HTMLDivElement>(initialWidth = 560) {
	const [width, setWidth] = useState(initialWidth);
	const observerRef = useRef<ResizeObserver | null>(null);
	const ref = useCallback((node: T | null) => {
		observerRef.current?.disconnect();
		observerRef.current = null;
		if (node === null) return;
		const measure = (): void => {
			if (node.clientWidth > 0) setWidth(node.clientWidth);
		};
		measure();
		if (typeof ResizeObserver !== "undefined") {
			const observer = new ResizeObserver((entries) => {
				const entry = entries[entries.length - 1];
				const nextWidth = entry?.contentRect.width ?? node.clientWidth;
				if (nextWidth > 0) setWidth(nextWidth);
			});
			observer.observe(node);
			observerRef.current = observer;
		}
	}, []);

	useEffect(() => () => observerRef.current?.disconnect(), []);
	return { ref, width } as const;
}
