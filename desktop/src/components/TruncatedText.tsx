import { useEffect, useRef, useState, type JSX } from "react";

/**
 * 单行省略文本：列宽固定，超长时省略，并在真的被截断时才挂气泡显示全文。
 * 宽度由外部 class 决定，组件只负责检测与提示——未截断时不出现与正文重复的提示。
 */
export function TruncatedText({
	text,
	className,
	strong = false,
}: {
	readonly text: string;
	readonly className?: string;
	/** 用 strong 渲染（模型 ID 等需要强调的字段）。 */
	readonly strong?: boolean;
}): JSX.Element {
	const elementRef = useRef<HTMLElement | null>(null);
	const [overflowing, setOverflowing] = useState(false);

	useEffect(() => {
		const element = elementRef.current;
		if (element === null) return;
		const measure = (): void => setOverflowing(element.scrollWidth > element.clientWidth + 1);
		measure();
		// 面板宽度可变：列宽变化后重新判断是否仍被截断。
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		return () => observer.disconnect();
	}, [text]);

	const attach = (element: HTMLElement | null): void => {
		elementRef.current = element;
	};
	const tooltip = overflowing ? text : undefined;

	return strong ? (
		<strong ref={attach} className={className} data-tooltip={tooltip}>
			{text}
		</strong>
	) : (
		<span ref={attach} className={className} data-tooltip={tooltip}>
			{text}
		</span>
	);
}
