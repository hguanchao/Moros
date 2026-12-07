import { useEffect, useRef, useState, type JSX } from "react";

/**
 * 固定宽度的单行标题：溢出时悬停 0.5 秒后循环向左滚动（跑马灯）。
 * 侧栏会话标题与对话区顶栏共用；宽度由使用方的 className 决定。
 */
export function MarqueeTitle({
	title,
	className,
}: {
	readonly title: string;
	readonly className?: string;
}): JSX.Element {
	const containerRef = useRef<HTMLSpanElement>(null);
	const [overflowing, setOverflowing] = useState(false);
	const [scrolling, setScrolling] = useState(false);
	const timer = useRef<number | undefined>(undefined);

	useEffect(() => {
		const container = containerRef.current;
		const text = container?.querySelector<HTMLElement>(".session-title-text");
		if (container === null || text === undefined || text === null) return;
		// 内层文本自适应内容宽度，用它的宽度与可见容器比较判断是否溢出。
		const measure = (): void => setOverflowing(text.scrollWidth > container.clientWidth + 1);
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(container);
		return () => observer.disconnect();
	}, [title]);

	// 悬停 0.5 秒后开始滚动；移出立即停止。
	const onEnter = (): void => {
		if (!overflowing) return;
		timer.current = window.setTimeout(() => setScrolling(true), 500);
	};
	const onLeave = (): void => {
		if (timer.current !== undefined) window.clearTimeout(timer.current);
		setScrolling(false);
	};
	useEffect(
		() => () => {
			if (timer.current !== undefined) window.clearTimeout(timer.current);
		},
		[],
	);

	return (
		<span
			ref={containerRef}
			className={`session-title ${className ?? ""} ${overflowing ? "is-marquee" : ""} ${
				scrolling ? "is-scrolling" : ""
			}`}
			onMouseEnter={onEnter}
			onMouseLeave={onLeave}
		>
			<span className="session-title-track">
				<span className="session-title-text">{title}</span>
				{overflowing ? (
					<span className="session-title-text" aria-hidden="true">
						{title}
					</span>
				) : null}
			</span>
		</span>
	);
}
