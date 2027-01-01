import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
	type CSSProperties,
	type JSX,
	type PointerEvent as ReactPointerEvent,
} from "react";
import { createPortal } from "react-dom";

import type { SessionView } from "../shared/contract.ts";
import { useT } from "../i18n/index.tsx";
import { effortText } from "../utils/labels.ts";

const STAR_COUNT = 850;

interface Placement {
	readonly left: number;
	readonly top: number;
	readonly origin: string;
	readonly side: "top" | "bottom";
}

interface DragState {
	readonly id: number;
	readonly left: number;
	readonly width: number;
	last: number;
	time: number;
}

/**
 * 与 demo 一致的确定性星点：850 颗白点，半径与亮度呈指数分布，形成「稀疏星轨」能量条底纹。
 * 画布只绘制一次，流光动效由 CSS 负责。
 */
function paintEffortStars(canvas: HTMLCanvasElement): void {
	if (typeof canvas.getContext !== "function") return;
	const ctx = canvas.getContext("2d");
	if (ctx === null) return;
	let seed = 27;
	const rand = (): number => {
		seed = (seed * 16807) % 2147483647;
		return seed / 2147483647;
	};
	const w = canvas.width;
	const h = canvas.height;
	ctx.clearRect(0, 0, w, h);
	for (let i = 0; i < STAR_COUNT; i += 1) {
		const x = rand() * w;
		const y = rand() * h;
		const r = rand();
		ctx.fillStyle = `rgba(255,255,255,${0.1 + Math.pow(r, 6) * 0.8})`;
		ctx.beginPath();
		ctx.arc(x, y, 0.35 + 1.3 * Math.pow(r, 9), 0, Math.PI * 2);
		ctx.fill();
	}
}

/** demo 的档位配色按 off / low / medium / high / xhigh 五档切换；最高档与极高共用玫红配色。 */
function visualLevel(effort: SessionView["effort"]): string {
	return effort === "max" ? "xhigh" : effort;
}

export interface EffortSliderButtonProps {
	readonly effort: SessionView["effort"];
	/** 当前模型支持的档位（从弱到强），少于两档时按 demo 规则隐藏入口。 */
	readonly steps: readonly SessionView["effort"][];
	readonly disabled: boolean;
	readonly onEffortChange: (value: SessionView["effort"]) => void;
}

/**
 * Loopline Effort Slider（1:1）：思考强度星轨滑条。
 * 触发按钮为蓝色 effort-pill；点击展开玻璃浮层，拖动 / 方向键在档位间吸附切换，
 * 能量条按档位切换色温并带流光与换色淡出过渡。
 */
export function EffortSliderButton({
	effort,
	steps,
	disabled,
	onEffortChange,
}: EffortSliderButtonProps): JSX.Element | null {
	const t = useT();
	const max = Math.max(0, steps.length - 1);
	const stepsKey = steps.join(",");
	const [open, setOpen] = useState(false);
	const [pending, setPending] = useState<SessionView["effort"] | undefined>(undefined);
	const [dragValue, setDragValue] = useState<number | undefined>(undefined);
	const [stretch, setStretch] = useState(0);
	const [dragging, setDragging] = useState(false);
	const [placement, setPlacement] = useState<Placement>({ left: 10, top: 10, origin: "50% 100%", side: "top" });

	const triggerRef = useRef<HTMLButtonElement | null>(null);
	const panelRef = useRef<HTMLDivElement | null>(null);
	const railRef = useRef<HTMLDivElement | null>(null);
	const energyRef = useRef<HTMLDivElement | null>(null);
	const fadeRef = useRef<HTMLSpanElement | null>(null);
	const canvasRef = useRef<HTMLCanvasElement | null>(null);
	const rangeRef = useRef<HTMLInputElement | null>(null);
	const dragRef = useRef<DragState | null>(null);
	const dragValueRef = useRef<number | undefined>(undefined);
	const relaxTimerRef = useRef<number | undefined>(undefined);
	const prevVisualRef = useRef<string | undefined>(undefined);

	// 外部生效档位变化（或换模型导致档位列表变化）后，结束本地待生效占位。
	useEffect(() => {
		setPending(undefined);
	}, [effort, stepsKey]);

	const activeKey = pending ?? effort;
	const resolvedIndex = steps.indexOf(activeKey);
	const currentIndex = resolvedIndex >= 0 ? resolvedIndex : Math.max(0, steps.indexOf(effort));
	const shownValue = dragValue ?? currentIndex;
	const shownKey = steps[Math.max(0, Math.min(max, Math.round(shownValue)))] ?? activeKey;
	const visual = visualLevel(shownKey);
	const label = effortText(shownKey);
	const pos = max > 0 ? `${(shownValue / max) * 100}%` : "0%";
	const trackPosition = max > 0 ? `${(currentIndex / max) * 100}%` : "0%";

	const place = useCallback((): void => {
		const button = triggerRef.current;
		const panel = panelRef.current;
		if (button === null || panel === null) return;
		const tr = button.getBoundingClientRect();
		const h = panel.offsetHeight;
		const w = panel.offsetWidth;
		const fitsAbove = tr.top >= h + 18;
		const above = fitsAbove || window.innerHeight - tr.bottom < h + 18;
		const top = above ? tr.top - h - 8 : tr.bottom + 8;
		// 浮层紧贴触发胶囊：纵向 8px 间距，横向围绕触发点居中，贴边时收拢进视口。
		const left = Math.max(10, Math.min(tr.left + tr.width / 2 - w / 2, window.innerWidth - w - 10));
		const ox = Math.min(Math.max(12, tr.left + tr.width / 2 - left), w - 12);
		setPlacement({
			left,
			top: Math.max(10, Math.min(top, window.innerHeight - h - 10)),
			origin: `${ox}px ${above ? "100%" : "0%"}`,
			side: above ? "top" : "bottom",
		});
	}, []);

	const openPanel = (): void => {
		prevVisualRef.current = visualLevel(activeKey);
		dragValueRef.current = undefined;
		setDragValue(undefined);
		setOpen(true);
	};

	useLayoutEffect(() => {
		if (!open) return;
		place();
		const canvas = canvasRef.current;
		if (canvas !== null) paintEffortStars(canvas);
		rangeRef.current?.focus({ preventScroll: true });
		window.addEventListener("resize", place);
		return () => window.removeEventListener("resize", place);
	}, [open, place]);

	useEffect(() => {
		if (!open) return;
		const onPointerDown = (event: PointerEvent): void => {
			const target = event.target as Node;
			if (panelRef.current?.contains(target) === true) return;
			if (triggerRef.current?.contains(target) === true) return;
			setOpen(false);
		};
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key !== "Escape") return;
			event.preventDefault();
			event.stopPropagation();
			setOpen(false);
			triggerRef.current?.focus();
		};
		window.addEventListener("pointerdown", onPointerDown, true);
		window.addEventListener("keydown", onKeyDown, true);
		return () => {
			window.removeEventListener("pointerdown", onPointerDown, true);
			window.removeEventListener("keydown", onKeyDown, true);
		};
	}, [open]);

	useEffect(() => {
		if (!open) {
			prevVisualRef.current = undefined;
			return;
		}
		const prev = prevVisualRef.current;
		prevVisualRef.current = visual;
		if (prev === undefined || prev === visual) return;
		const energy = energyRef.current;
		const fade = fadeRef.current;
		if (energy === null || fade === null) return;
		// 旧配色盖在上层淡出，底层新配色显露，实现档位换色过渡。
		const prevBg = getComputedStyle(energy).backgroundImage;
		if (prevBg === "" || prevBg === "none" || typeof fade.animate !== "function") return;
		fade.style.backgroundImage = prevBg;
		fade.style.opacity = "1";
		fade.animate([{ opacity: 1 }, { opacity: 0 }], {
			duration: 560,
			easing: "cubic-bezier(0.4, 0, 0.2, 1)",
			fill: "forwards",
		});
	}, [visual, open]);

	useEffect(() => {
		if (disabled && open) setOpen(false);
	}, [disabled, open]);

	const notify = (key: SessionView["effort"]): void => {
		if (key === activeKey) return;
		setPending(key);
		onEffortChange(key);
	};

	const updateDrag = (clientX: number, timeStamp: number): number => {
		const drag = dragRef.current;
		if (drag === null) return 0;
		const value = Math.max(0, Math.min(max, ((clientX - drag.left) * max) / drag.width));
		const speed = Math.abs(clientX - drag.last) / Math.max(1, timeStamp - drag.time);
		drag.last = clientX;
		drag.time = timeStamp;
		setStretch(Math.min(0.32, speed * 0.23));
		window.clearTimeout(relaxTimerRef.current);
		relaxTimerRef.current = window.setTimeout(() => setStretch(0), 65);
		dragValueRef.current = value;
		setDragValue(value);
		return value;
	};

	const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (!event.isPrimary || event.button !== 0 || dragRef.current !== null) return;
		const rail = railRef.current;
		if (rail === null) return;
		const rect = rail.getBoundingClientRect();
		if (rect.width <= 0) return;
		try {
			event.currentTarget.setPointerCapture(event.pointerId);
		} catch {
			// 不支持指针捕获的环境退化为普通拖拽。
		}
		setDragging(true);
		dragRef.current = {
			id: event.pointerId,
			left: rect.left,
			width: rect.width,
			last: event.clientX,
			time: event.timeStamp,
		};
		rangeRef.current?.focus({ preventScroll: true });
		updateDrag(event.clientX, event.timeStamp);
	};

	const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>): void => {
		const drag = dragRef.current;
		if (drag === null || drag.id !== event.pointerId) return;
		updateDrag(event.clientX, event.timeStamp);
	};

	const finishDrag = (event: ReactPointerEvent<HTMLDivElement>, commit: boolean): void => {
		const drag = dragRef.current;
		if (drag === null || drag.id !== event.pointerId) return;
		const value =
			commit && event.type === "pointerup"
				? updateDrag(event.clientX, event.timeStamp)
				: (dragValueRef.current ?? currentIndex);
		window.clearTimeout(relaxTimerRef.current);
		dragRef.current = null;
		setDragging(false);
		setStretch(0);
		dragValueRef.current = undefined;
		setDragValue(undefined);
		if (!commit || event.type !== "pointerup") return;
		const key = steps[Math.max(0, Math.min(max, Math.round(value)))];
		if (key !== undefined) notify(key);
	};

	// demo 规则：少于两档的模型不显示思考强度入口。
	if (steps.length < 2) return null;

	return (
		<>
			<button
				ref={triggerRef}
				type="button"
				className="pill-btn effort-pill"
				data-level={activeKey}
				aria-haspopup="dialog"
				aria-expanded={open}
				aria-label={t("思考强度 · {label}", { label })}
				data-tooltip={t("思考强度 · {label}", { label })}
				disabled={disabled}
				onClick={() => {
					if (open) setOpen(false);
					else openPanel();
				}}
			>
				<span>{label}</span>
			</button>
			{open
				? createPortal(
						<div
							ref={panelRef}
							className="effort-panel"
							role="dialog"
							aria-modal="false"
							aria-labelledby="effort-panel-title"
							data-side={placement.side}
							style={{ left: placement.left, top: placement.top, transformOrigin: placement.origin }}
						>
							<div className="effort-header">
								<h2 id="effort-panel-title">{t("思考强度")}</h2>
								<output>{label}</output>
							</div>
							<div
								className={`effort-track${dragging ? " is-dragging" : ""}`}
								data-level={visual}
								style={{ "--pos": dragging ? pos : trackPosition, "--stretch": String(stretch) } as CSSProperties}
								onPointerDown={onPointerDown}
								onPointerMove={onPointerMove}
								onPointerUp={(event) => finishDrag(event, true)}
								onPointerCancel={(event) => finishDrag(event, false)}
								onLostPointerCapture={(event) => finishDrag(event, false)}
							>
								<div className="effort-rail" ref={railRef}>
									<div className="effort-dots" aria-hidden="true">
										{steps.map((step, index) => (
											<i key={step} style={{ left: `${max > 0 ? (100 * index) / max : 0}%` }} />
										))}
									</div>
									<div className="effort-energy" ref={energyRef}>
										<span className="effort-color-fade" ref={fadeRef} aria-hidden="true" />
										<canvas ref={canvasRef} width={720} height={80} aria-hidden="true" />
									</div>
									<span className="effort-thumb" />
								</div>
								<input
									ref={rangeRef}
									type="range"
									aria-label={t("思考强度")}
									min={0}
									max={max}
									step={1}
									value={Math.round(shownValue)}
									aria-valuetext={label}
									onChange={(event) => {
										const key = steps[Number(event.target.value)];
										if (key !== undefined) notify(key);
									}}
								/>
							</div>
						</div>,
						document.body,
					)
				: null}
		</>
	);
}
