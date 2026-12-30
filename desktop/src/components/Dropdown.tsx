import {
	useCallback,
	useEffect,
	useId,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type CSSProperties,
	type JSX,
	type KeyboardEvent as ReactKeyboardEvent,
	type ReactNode,
} from "react";

import { CheckIcon, ChevronDownIcon } from "./Icons.tsx";
import { useSettingsRowLabel } from "./settings-row-label.ts";
import { useMenuPresence } from "../hooks/use-menu-presence.ts";
import { useT } from "../i18n/index.tsx";

/** 下拉选项，可带分组标题、图标与禁用态。 */
export interface DropdownOption {
	readonly value: string;
	readonly label: string;
	/** 选项前的图标。 */
	readonly icon?: ReactNode;
	/** 选项下方的补充说明；存在时菜单项自动增高并允许换行。 */
	readonly description?: string;
	/** 分组名；同一分组的连续选项共用一个小标题。 */
	readonly group?: string;
	/** slider 用带刻度的离散滑块；默认使用普通列表行。 */
	readonly layout?: "slider";
	/** 强制显示为选中态；用于一个菜单内同时展示多个维度的当前值。 */
	readonly selected?: boolean;
	readonly disabled?: boolean;
}

/** 菜单底部操作项：只执行动作、不改变当前选中值，例如“创建工作区”或开关项。 */
export interface DropdownAction {
	readonly label: string;
	/** 稳定标识；渲染为 data-value，便于按项定制样式。 */
	readonly value?: string;
	readonly icon?: ReactNode;
	/** 操作下方的补充说明；存在时菜单项自动增高并允许换行。 */
	readonly description?: string;
	/** 是否作为当前单选结果；开启时显示勾选。 */
	readonly selected?: boolean;
	readonly onSelect: () => void;
	readonly disabled?: boolean;
}

/** 触发按钮外观：box 为带边框的独立控件，inline 为嵌入工具栏的轻量控件。 */
type DropdownVariant = "box" | "inline";

const SLIDER_THUMB_SIZE = 24;
const SLIDER_THUMB_RADIUS = SLIDER_THUMB_SIZE / 2;

/** 把滑块比例换算为 left/width；与 CSS 中 24px 滑块、20px 轨道保持一致。 */
function sliderPosition(ratio: number): string {
	return `calc(${SLIDER_THUMB_RADIUS}px + (100% - ${SLIDER_THUMB_SIZE}px) * ${ratio})`;
}

/**
 * 主题化下拉框：统一替代原生 select 的系统弹层，明暗主题一致。
 * 支持外部自绘触发器（如带图标的工具栏按钮）与分组选项。
 */
export function Dropdown({
	value,
	options,
	onChange,
	variant = "box",
	placeholder,
	trigger,
	className,
	tooltip,
	disabled = false,
	actions = [],
	keepOpenOnSelect = false,
	onOpenChange,
	menuHeader,
	emptyState,
	scrollableGroup,
	menuAlign = "left",
}: {
	readonly value: string;
	readonly options: readonly DropdownOption[];
	readonly onChange: (value: string) => void;
	readonly variant?: DropdownVariant;
	readonly placeholder?: string;
	/** 自定义触发器内容；不传则显示选中项文本 + 箭头。 */
	readonly trigger?: ReactNode;
	readonly className?: string;
	readonly tooltip?: string;
	/** 禁用时不可打开菜单或选择选项。 */
	readonly disabled?: boolean;
	/** 选项之后、分割线下方展示的操作项。 */
	readonly actions?: readonly DropdownAction[];
	/** 选择选项后保持菜单开启；布尔或按选项值判断——两级菜单里「选模型保持开启、选档位收尾」用后者。 */
	readonly keepOpenOnSelect?: boolean | ((value: string) => boolean);
	/** 菜单开关状态变化通知；关闭后可用于重置内部层级。 */
	readonly onOpenChange?: (open: boolean) => void;
	/** 菜单顶部自定义内容，例如返回上一级的按钮。 */
	readonly menuHeader?: ReactNode;
	/** 没有可选项时菜单内的空态内容；不渲染为可聚焦或可勾选的选项。 */
	readonly emptyState?: ReactNode;
	/** 指定唯一可滚动的分组名，其余分组固定显示。 */
	readonly scrollableGroup?: string;
	/** 菜单相对触发器的水平对齐方向；右侧工具栏用 right 对齐稳定边缘。 */
	readonly menuAlign?: "left" | "right";
}): JSX.Element {
	const t = useT();
	const rowLabelId = useSettingsRowLabel();
	const valueId = useId();
	const placeholderText = placeholder ?? t("请选择");
	const [open, setOpen] = useState(false);
	const { mounted: menuMounted, closing: menuClosing } = useMenuPresence(open && !disabled);
	const rootRef = useRef<HTMLDivElement>(null);
	const triggerRef = useRef<HTMLButtonElement>(null);
	const menuRef = useRef<HTMLDivElement>(null);
	const [menuPosition, setMenuPosition] = useState<CSSProperties | undefined>(undefined);
	// 首帧方向先按触发器的偏好方向给（inline 贴底向上、box 向下），测量后再纠正；
	// 否则首次打开时起始位移会按“向下”算，上弹菜单会从反方向滑入。
	const [menuUp, setMenuUp] = useState(variant === "inline");
	const updatePositionRef = useRef<() => void>(() => undefined);
	const selected = options.find((option) => option.value === value && option.disabled !== true);
	const label = selected?.label ?? placeholderText;

	const close = (returnFocus = false): void => {
		setOpen(false);
		onOpenChange?.(false);
		if (returnFocus) triggerRef.current?.focus();
	};

	/** 菜单内可聚焦项：禁用项跳过，保持与鼠标操作一致的可选项集合。 */
	const enabledItems = (): HTMLElement[] => [
		...(menuRef.current?.querySelectorAll<HTMLElement>("button:not(:disabled), input[type='range']:not(:disabled)") ??
			[]),
	];

	// 打开后把焦点移入菜单：优先当前选中项，否则第一项；关闭时由调用方决定是否归还触发器。
	// 依赖 open：退场动画未结束就重新打开时 menuMounted 始终为 true，只盯 menuMounted 会漏掉这次聚焦。
	useEffect(() => {
		if (!menuMounted || !open) return;
		const items = enabledItems();
		const selectedItem = items.find((item) => item.getAttribute("aria-selected") === "true");
		(selectedItem ?? items[0])?.focus();
	}, [menuMounted, open]);

	// 菜单按触发器位置测量：优先沿用方向（box 向下、inline 向上），空间不足时翻转，
	// 并水平夹在视口内、限制最大高度，避免在设置页/输入栏靠边时溢出窗口。
	useLayoutEffect(() => {
		if (!menuMounted || disabled) {
			setMenuPosition(undefined);
			return;
		}
		const root = rootRef.current;
		const trigger = triggerRef.current;
		const menu = menuRef.current;
		if (root === null || trigger === null || menu === null) return;
		const update = (): void => {
			const rootRect = root.getBoundingClientRect();
			const triggerRect = trigger.getBoundingClientRect();
			// 先临时撤掉 maxHeight 量菜单完整内容高度：内层模型分组会滚动并收缩，带着旧 maxHeight 时
			// scrollHeight 只等于被压扁后的高度，会导致从短供应商列表切到长模型列表后菜单一直很矮。
			const previousMaxHeight = menu.style.maxHeight;
			menu.style.maxHeight = "none";
			const menuHeight = Math.max(menu.getBoundingClientRect().height, menu.scrollHeight);
			menu.style.maxHeight = previousMaxHeight;
			const menuWidth = menu.getBoundingClientRect().width;
			const gap = 6;
			const edge = 8;
			const spaceBelow = window.innerHeight - triggerRect.bottom - gap - edge;
			const spaceAbove = triggerRect.top - gap - edge;
			const fitsBelow = spaceBelow >= menuHeight;
			const fitsAbove = spaceAbove >= menuHeight;
			const preferredUp = variant === "inline";
			const openUp = preferredUp ? fitsAbove || !fitsBelow : !fitsBelow && fitsAbove;
			setMenuUp(openUp);
			const available = openUp ? spaceAbove : spaceBelow;
			// 两级菜单沿用原来的高度上限；其它下拉框仍按可用空间自适应。
			const contentLimit =
				scrollableGroup === undefined ? Number.POSITIVE_INFINITY : Math.min(380, window.innerHeight * 0.56);
			const maxHeight = Math.max(140, Math.min(menuHeight, available, contentLimit));
			const maxWidth = window.innerWidth - edge * 2;
			const visibleHeight = Math.min(menuHeight, maxHeight);
			const desiredLeft = menuAlign === "right" ? triggerRect.right - menuWidth : triggerRect.left;
			const left = Math.max(edge, Math.min(desiredLeft, window.innerWidth - menuWidth - edge));
			const top = openUp
				? triggerRect.top - rootRect.top - visibleHeight - gap
				: triggerRect.bottom - rootRect.top + gap;
			setMenuPosition((previous) => {
				if (
					previous !== undefined &&
					previous.top === top &&
					previous.left === left - rootRect.left &&
					previous.maxHeight === maxHeight &&
					previous.maxWidth === maxWidth
				) {
					return previous;
				}
				return {
					top,
					left: left - rootRect.left,
					right: "auto",
					bottom: "auto",
					maxHeight,
					maxWidth,
					// 模型菜单只允许内层模型分组滚动，避免菜单与内层同时滚动。
					overflowY: scrollableGroup === undefined ? "auto" : "hidden",
				};
			});
		};
		updatePositionRef.current = update;
		update();
		const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(update);
		observer?.observe(menu);
		window.addEventListener("resize", update);
		window.addEventListener("scroll", update, true);
		return () => {
			updatePositionRef.current = () => undefined;
			observer?.disconnect();
			window.removeEventListener("resize", update);
			window.removeEventListener("scroll", update, true);
		};
	}, [menuMounted, disabled, variant, menuAlign, scrollableGroup]);

	// 菜单内容切换（如供应商列表→模型列表）后重测：菜单盒子被内联 maxHeight 限制时 ResizeObserver 不会触发。
	// 用数量而非数组引用做依赖，避免每次渲染都触发测量。
	useLayoutEffect(() => {
		if (menuMounted) updatePositionRef.current();
	}, [menuMounted, options.length, menuHeader === undefined]);

	useEffect(() => {
		if (!open) return;
		if (disabled) {
			setOpen(false);
			onOpenChange?.(false);
			return;
		}
		const onPointerDown = (event: PointerEvent): void => {
			if (rootRef.current !== null && !rootRef.current.contains(event.target as Node)) close();
		};
		document.addEventListener("pointerdown", onPointerDown);
		return () => {
			document.removeEventListener("pointerdown", onPointerDown);
		};
	}, [open, disabled, onOpenChange]);

	const onMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
		const items = enabledItems();
		const index = items.indexOf(document.activeElement as HTMLElement);
		if (event.key === "Escape") {
			event.preventDefault();
			close(true);
			return;
		}
		if (event.key === "Tab") {
			// Tab 离开菜单即收起，焦点按浏览器默认顺序继续前进。
			close();
			return;
		}
		// 原生 range 自己处理方向键，避免菜单导航重复步进。
		if (event.target instanceof HTMLInputElement && event.target.type === "range") return;
		if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
		event.preventDefault();
		const next =
			event.key === "Home"
				? 0
				: event.key === "End"
					? items.length - 1
					: event.key === "ArrowDown"
						? (index + 1) % items.length
						: (index - 1 + items.length) % items.length;
		items[next]?.focus();
	};

	const groups = groupOptions(options);
	const selectOption = (option: DropdownOption, keepMenuOpen = false): void => {
		onChange(option.value);
		if (keepMenuOpen) return;
		const keep = typeof keepOpenOnSelect === "function" ? keepOpenOnSelect(option.value) : keepOpenOnSelect;
		if (!keep) {
			setOpen(false);
			onOpenChange?.(false);
			triggerRef.current?.focus();
		}
	};

	return (
		<div className={`dropdown dropdown-${variant} ${className ?? ""}`} ref={rootRef} data-tooltip={tooltip}>
			<button
				ref={triggerRef}
				type="button"
				className={`dropdown-trigger ${open ? "is-open" : ""}`}
				aria-haspopup="listbox"
				aria-expanded={open && !disabled}
				aria-labelledby={
					rowLabelId === undefined ? undefined : trigger === undefined ? `${rowLabelId} ${valueId}` : rowLabelId
				}
				disabled={disabled}
				onClick={() => {
					const next = !open;
					if (next) {
						setOpen(true);
						onOpenChange?.(true);
					} else {
						close(true);
					}
				}}
			>
				{trigger ?? (
					<span className="dropdown-label" id={valueId}>
						{selected?.icon !== undefined ? <span className="dropdown-option-icon">{selected.icon}</span> : null}
						<span>{label}</span>
					</span>
				)}
				<ChevronDownIcon size={variant === "inline" ? 12 : 15} />
			</button>
			{menuMounted && !disabled ? (
				<div
					className={`dropdown-menu menu-surface ${menuClosing ? "is-closing" : ""}`}
					role="listbox"
					ref={menuRef}
					data-open-up={menuUp}
					data-menu-direction={menuUp ? "up" : "down"}
					style={menuPosition}
					onKeyDown={onMenuKeyDown}
				>
					{menuHeader === undefined ? null : <div className="dropdown-menu-header">{menuHeader}</div>}
					{options.length === 0 && emptyState !== undefined ? emptyState : null}
					{groups.length === 0 && actions.length === 0 ? null : (
						<div className="dropdown-menu-scroll">
							{groups.map((group, groupIndex) => (
								<div
									className={`dropdown-group ${group.name === scrollableGroup ? "is-scrollable" : ""}`}
									key={group.name ?? groupIndex}
								>
									{group.name !== undefined ? <div className="dropdown-group-label">{group.name}</div> : null}
									{group.items[0]?.layout === "slider" ? (
										<DropdownSlider
											items={group.items}
											value={value}
											onSelect={(option, keepMenuOpen) => selectOption(option, keepMenuOpen)}
										/>
									) : (
										group.items.map((option) => {
											const isSelected = option.value === value || option.selected === true;
											return (
												<button
													key={option.value}
													type="button"
													role="option"
													data-value={option.value}
													aria-selected={isSelected}
													className={`dropdown-option ${isSelected ? "is-selected" : ""} ${option.description === undefined ? "" : "has-description"}`}
													disabled={option.disabled === true}
													onClick={() => selectOption(option)}
												>
													<DropdownItem icon={option.icon} label={option.label} description={option.description} />
													{isSelected ? <CheckIcon size={14} /> : null}
												</button>
											);
										})
									)}
								</div>
							))}
							{actions.length > 0 ? (
								<div className={`dropdown-actions ${groups.length === 0 ? "is-first" : ""}`}>
									{actions.map((action, index) => (
										<button
											key={`${action.label}-${index}`}
											type="button"
											{...(action.value === undefined ? {} : { "data-value": action.value })}
											className={`dropdown-option ${action.description === undefined ? "" : "has-description"} ${action.selected === true ? "is-selected" : ""}`}
											disabled={action.disabled === true}
											onClick={() => {
												setOpen(false);
												onOpenChange?.(false);
												action.onSelect();
											}}
										>
											<DropdownItem icon={action.icon} label={action.label} description={action.description} />
											{action.selected === true ? <CheckIcon size={14} /> : null}
										</button>
									))}
								</div>
							) : null}
						</div>
					)}
				</div>
			) : null}
		</div>
	);
}

/** 选项与操作共用的内容排版：有说明时标题行与说明分开。 */
function DropdownItem({
	icon,
	label,
	description,
}: {
	readonly icon?: ReactNode;
	readonly label: string;
	/** 显式允许 undefined，调用方直接透传可选字段。 */
	readonly description: string | undefined;
}): JSX.Element {
	if (description === undefined) {
		return (
			<span className="dropdown-option-text">
				{icon !== undefined ? <span className="dropdown-option-icon">{icon}</span> : null}
				<span>{label}</span>
			</span>
		);
	}
	return (
		<span className="dropdown-option-text">
			<span className={`dropdown-option-copy ${icon === undefined ? "" : "has-icon"}`}>
				<span className="dropdown-option-title">
					{icon !== undefined ? <span className="dropdown-option-icon">{icon}</span> : null}
					<span>{label}</span>
				</span>
				<span className="dropdown-option-description">{description}</span>
			</span>
		</span>
	);
}

function DropdownSlider({
	items,
	value,
	onSelect,
}: {
	readonly items: readonly DropdownOption[];
	readonly value: string;
	readonly onSelect: (option: DropdownOption, keepMenuOpen: boolean) => void;
}): JSX.Element | null {
	const first = items[0];
	const selectedIndex = Math.max(
		0,
		items.findIndex((option) => option.value === value || option.selected === true),
	);
	const lastIndex = items.length - 1;
	const [dragRatio, setDragRatio] = useState<number | null>(null);
	const [pressed, setPressed] = useState(false);
	const pointerRef = useRef<{ readonly rect: DOMRect; readonly startX: number; moved: boolean } | null>(null);
	const lastCommittedIndex = useRef(selectedIndex);
	const isDragging = dragRatio !== null;
	const atMax = selectedIndex === lastIndex;
	// 拖动中只有真正到轨道末端才算到达最大档；松手后按吸附结果判断。
	const maxReached = atMax && (!isDragging || (dragRatio ?? 0) >= 0.98);

	const particles = useMemo(() => {
		const seed = Math.random() * 1000;
		const count = 10 + Math.floor(Math.random() * 9);
		return Array.from({ length: count }, (_, index) => {
			const random = (offset: number): number => {
				const value = Math.sin((index + 1) * 12.9898 + offset * 78.233 + seed) * 43758.5453;
				return value - Math.floor(value);
			};
			return {
				id: index,
				left: random(1) * 100,
				top: 10 + random(2) * 80,
				size: 1.5 + random(3) * 2.5,
				opacity: 0.25 + random(4) * 0.45,
				duration: 2.4 + random(5) * 3.2,
				delay: -random(6) * 5,
				driftX: (random(7) - 0.5) * 12,
				driftY: (random(8) - 0.5) * 10,
			};
		});
	}, []);
	const burstSparks = useMemo(
		() =>
			Array.from({ length: 12 }, (_, index) => {
				const angle = (index / 12) * Math.PI * 2;
				const distance = 22 + (index % 3) * 6;
				return {
					id: index,
					x: Math.cos(angle) * distance,
					y: Math.sin(angle) * distance,
					size: 5 + (index % 2),
				};
			}),
		[],
	);

	const commitRatio = useCallback(
		(nextRatio: number): void => {
			const clamped = Math.max(0, Math.min(1, nextRatio));
			const nextIndex = Math.round(clamped * lastIndex);
			if (nextIndex === lastCommittedIndex.current) return;
			const next = items[nextIndex];
			if (next === undefined || next.disabled === true) return;
			lastCommittedIndex.current = nextIndex;
			onSelect(next, true);
		},
		[items, lastIndex, onSelect],
	);

	useEffect(() => {
		lastCommittedIndex.current = selectedIndex;
	}, [selectedIndex]);

	useEffect(() => {
		if (!pressed) return;
		const onMove = (event: PointerEvent): void => {
			const pointer = pointerRef.current;
			if (pointer === null || pointer.rect.width === 0) return;
			// 真正移动后才进入拖动态；单击不设置 dragRatio，避免滑块先跳再回弹。
			if (!pointer.moved && Math.abs(event.clientX - pointer.startX) < 3) return;
			pointer.moved = true;
			const nextRatio = Math.max(0, Math.min(1, (event.clientX - pointer.rect.left) / pointer.rect.width));
			setDragRatio(nextRatio);
			commitRatio(nextRatio);
		};
		const stop = (event: PointerEvent): void => {
			const pointer = pointerRef.current;
			if (pointer !== null && !pointer.moved && pointer.rect.width > 0) {
				// 单击直接提交吸附后的档位，视觉上只移动到该档位，不经过原始指针位置。
				const nextRatio = Math.max(0, Math.min(1, (event.clientX - pointer.rect.left) / pointer.rect.width));
				commitRatio(nextRatio);
			}
			pointerRef.current = null;
			setPressed(false);
			setDragRatio(null);
		};
		window.addEventListener("pointermove", onMove);
		window.addEventListener("pointerup", stop);
		window.addEventListener("pointercancel", stop);
		return () => {
			window.removeEventListener("pointermove", onMove);
			window.removeEventListener("pointerup", stop);
			window.removeEventListener("pointercancel", stop);
		};
	}, [pressed, commitRatio]);

	if (first === undefined) return null;
	const current = items[selectedIndex] ?? first;
	const selectedRatio = lastIndex === 0 ? 0 : selectedIndex / lastIndex;
	const positionRatio = dragRatio ?? selectedRatio;
	return (
		<div className="dropdown-slider">
			<div className="dropdown-slider-readout" key={current.value} aria-live="polite">
				<div className="dropdown-slider-value">{current.label}</div>
				{current.description === undefined ? null : (
					<div className="dropdown-slider-description">{current.description}</div>
				)}
			</div>
			<div className="dropdown-slider-track">
				<div className="dropdown-slider-rail-wrap">
					<div className="dropdown-slider-rail" aria-hidden="true">
						<div
							className={`dropdown-slider-rail-fill ${isDragging ? "is-dragging" : ""}`}
							style={{ width: sliderPosition(positionRatio) }}
						>
							{maxReached ? (
								<div className="dropdown-slider-particles">
									{particles.map((particle) => (
										<span
											key={particle.id}
											className="dropdown-slider-particle"
											style={
												{
													left: `${particle.left}%`,
													top: `${particle.top}%`,
													width: `${particle.size}px`,
													height: `${particle.size}px`,
													animationDuration: `${particle.duration}s`,
													animationDelay: `${particle.delay}s`,
													"--particle-opacity": particle.opacity,
													"--particle-drift-x": `${particle.driftX}px`,
													"--particle-drift-y": `${particle.driftY}px`,
												} as CSSProperties
											}
										/>
									))}
								</div>
							) : null}
						</div>
					</div>
					<div className="dropdown-slider-ticks" aria-hidden="true">
						{items.map((option, index) => (
							<span
								key={option.value}
								className={`dropdown-slider-tick ${index <= selectedIndex ? "is-passed" : ""}`}
								style={{
									left: sliderPosition(lastIndex === 0 ? 0 : index / lastIndex),
								}}
							/>
						))}
					</div>
					<div
						className={`dropdown-slider-thumb ${isDragging ? "is-dragging" : ""} ${maxReached ? "is-max" : ""}`}
						style={{ left: sliderPosition(positionRatio) }}
					/>
					{maxReached ? (
						<div
							key={current.value}
							className="dropdown-slider-burst"
							aria-hidden="true"
							style={{ left: sliderPosition(positionRatio) }}
						>
							<span className="dropdown-slider-burst-flash" />
							<span className="dropdown-slider-burst-ring" />
							{burstSparks.map((spark) => (
								<span
									key={spark.id}
									className="dropdown-slider-burst-spark"
									style={
										{
											width: `${spark.size}px`,
											height: `${spark.size}px`,
											"--burst-x": `${spark.x}px`,
											"--burst-y": `${spark.y}px`,
										} as CSSProperties
									}
								/>
							))}
						</div>
					) : null}
					<input
						className="dropdown-slider-input"
						type="range"
						min={0}
						max={lastIndex}
						step={1}
						value={selectedIndex}
						aria-label={current.label}
						onPointerDown={(event) => {
							// 原生 range 的点击跳转与自定义滑块会重复一次；这里完全接管指针交互。
							event.preventDefault();
							event.currentTarget.focus();
							pointerRef.current = {
								rect: event.currentTarget.getBoundingClientRect(),
								startX: event.clientX,
								moved: false,
							};
							setPressed(true);
						}}
						onChange={(event) => {
							// 拖动交给 pointermove，键盘改值仍走原生 change。
							if (isDragging || pressed) return;
							const next = items[Number(event.target.value)];
							// 拖动过程中保持菜单打开，才能连续看到档位和说明变化。
							if (next !== undefined && next.disabled !== true) {
								lastCommittedIndex.current = Number(event.target.value);
								onSelect(next, true);
							}
						}}
					/>
				</div>
			</div>
		</div>
	);
}

interface OptionGroup {
	readonly name: string | undefined;
	readonly items: readonly DropdownOption[];
}

/** 连续的同名 group 合并为一组；未分组的选项各自归入一个无名组。 */
function groupOptions(options: readonly DropdownOption[]): readonly OptionGroup[] {
	const groups: Array<{ name: string | undefined; items: DropdownOption[] }> = [];
	for (const option of options) {
		const last = groups[groups.length - 1];
		if (last !== undefined && last.name === option.group) {
			last.items.push(option);
		} else {
			groups.push({ name: option.group, items: [option] });
		}
	}
	return groups;
}
