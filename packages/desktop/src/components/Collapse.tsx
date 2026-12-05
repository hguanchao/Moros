import { useEffect, useState, type JSX, type ReactNode } from "react";

import { ChevronRightIcon } from "./Icons.tsx";

/**
 * 折叠容器：展开与收起都走高度过渡，而不是直接挂载/卸载。
 *
 * 关闭后延迟卸载（过渡结束，或 260ms 兜底），既保证动画完整，也不让长会话把所有历史
 * 展开区都留在 DOM 里。高度由 grid-template-rows 0fr ↔ 1fr 驱动，内容高度未知也能过渡。
 */
export function Collapse({
	open,
	className,
	children,
}: {
	readonly open: boolean;
	readonly className?: string;
	readonly children: ReactNode;
}): JSX.Element | null {
	const [mounted, setMounted] = useState(open);
	const [expanded, setExpanded] = useState(open);

	useEffect(() => {
		if (!open) {
			setExpanded(false);
			return undefined;
		}
		setMounted(true);
		// 挂载与展开必须分两帧：同一帧里 0fr → 1fr 不会产生过渡
		const frame = requestAnimationFrame(() => setExpanded(true));
		return () => cancelAnimationFrame(frame);
	}, [open]);

	// 内容高度为 0 或用户开启 reduced-motion 时 transitionend 不会触发，用定时器兜底
	useEffect(() => {
		if (open || !mounted) return undefined;
		const timer = setTimeout(() => setMounted(false), 260);
		return () => clearTimeout(timer);
	}, [open, mounted]);

	if (!mounted) return null;
	const classes = ["collapse", expanded ? "is-open" : "", className ?? ""].filter((part) => part.length > 0).join(" ");
	return (
		<div
			className={classes}
			inert={!open}
			onTransitionEnd={(event) => {
				// 只看自身的高度过渡：嵌套折叠区的高度过渡也会冒泡上来
				if (!open && event.target === event.currentTarget && event.propertyName === "grid-template-rows") {
					setMounted(false);
				}
			}}
		>
			<div className="collapse-inner">{children}</div>
		</div>
	);
}

/** 折叠箭头：始终是右向箭头，展开时旋转 90°，避免展开瞬间换图标。 */
export function DisclosureChevron({
	open,
	size = 13,
}: {
	readonly open: boolean;
	readonly size?: number;
}): JSX.Element {
	return <ChevronRightIcon size={size} className={`disclosure-chevron ${open ? "is-open" : ""}`} />;
}
