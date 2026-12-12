import { useEffect, useId, useRef, useState, type JSX, type ReactNode } from "react";

import { useT } from "../../i18n/index.tsx";
import { MinusIcon, PlusIcon, SettingsIcon } from "../../components/Icons.tsx";
import { SettingsRowLabelContext, useSettingsRowLabel } from "../../components/settings-row-label.ts";

export function NumberStepper({
	value,
	min,
	max,
	step: stepSize = 1,
	decimals = 0,
	percent = false,
	suffix,
	onChange,
}: {
	readonly value: number;
	readonly min: number;
	readonly max: number;
	readonly step?: number;
	readonly decimals?: number;
	/** 百分比模式：以 0–100 显示（后缀 %），写回时换算为 0–1 比例。 */
	readonly percent?: boolean;
	readonly suffix?: string;
	readonly onChange: (value: number) => void;
}): JSX.Element {
	const t = useT();
	const labelId = useSettingsRowLabel();
	// 显示值：百分比模式下把 0–1 比例放大 100 倍，其余模式直接显示。
	const toDisplay = (v: number): number => round(v * (percent ? 100 : 1));
	const round = (n: number): number => Number(n.toFixed(decimals));
	const [text, setText] = useState(String(toDisplay(value)));
	useEffect(() => setText(String(toDisplay(value))), [value]);

	const commit = (): void => {
		const parsed = Number(text);
		const displayMin = percent ? min * 100 : min;
		const displayMax = percent ? max * 100 : max;
		if (Number.isFinite(parsed) && parsed >= displayMin && parsed <= displayMax) {
			const displayValue = round(parsed);
			// 百分比模式下比例需保留小数（如 85% -> 0.85），用独立精度而非 decimals。
			const real = percent ? Number((displayValue / 100).toFixed(4)) : displayValue;
			setText(String(displayValue));
			if (real !== value) onChange(real);
		} else {
			setText(String(toDisplay(value)));
		}
	};

	const step = (direction: number): void => {
		const raw = Math.min(max, Math.max(min, value + direction * stepSize));
		const next = percent ? Number(raw.toFixed(4)) : round(raw);
		if (next !== value) onChange(next);
	};

	return (
		<span className="settings-stepper">
			<button
				type="button"
				aria-label={t("减小")}
				data-tooltip={t("减小")}
				disabled={value <= min}
				onClick={() => step(-1)}
			>
				<MinusIcon size={13} />
			</button>
			<input
				className="settings-stepper-input"
				type="text"
				inputMode={decimals > 0 || percent ? "decimal" : "numeric"}
				aria-labelledby={labelId}
				value={text}
				onChange={(event) => setText(event.target.value)}
				onBlur={commit}
				onKeyDown={(event) => {
					if (event.key === "Enter") commit();
				}}
			/>
			{percent ? (
				<span className="settings-stepper-suffix">%</span>
			) : suffix === undefined ? null : (
				<span className="settings-stepper-suffix">{suffix}</span>
			)}
			<button
				type="button"
				aria-label={t("增大")}
				data-tooltip={t("增大")}
				disabled={value >= max}
				onClick={() => step(1)}
			>
				<PlusIcon size={13} />
			</button>
		</span>
	);
}

/** 外观页：颜色主题、字号与代码区配色/排版，全部真实生效。 */
export function ComingSoon({ label }: { readonly label: string }): JSX.Element {
	const t = useT();
	return (
		<div className="settings-coming-soon">
			<div className="settings-coming-soon-icon">
				<SettingsIcon size={22} />
			</div>
			<h2>{label}</h2>
			<p>{t("该分组的设置项即将推出。当前版本可先使用外观、模型、供应商与归档管理等分组。")}</p>
		</div>
	);
}

export function SettingsSection({
	title,
	description,
	children,
}: {
	readonly title: string;
	readonly description: string;
	readonly children: ReactNode;
}): JSX.Element {
	return (
		<section className="settings-section-block">
			<h2 className="settings-section-heading">{title}</h2>
			<p className="settings-section-desc">{description}</p>
			{children}
		</section>
	);
}

export function SettingsCard({ children }: { readonly children: ReactNode }): JSX.Element {
	return <div className="settings-card">{children}</div>;
}

export function SettingsRow({
	label,
	description,
	control,
}: {
	readonly label: string;
	readonly description: string;
	readonly control: ReactNode;
}): JSX.Element {
	const labelId = useId();
	const descRef = useRef<HTMLDivElement>(null);
	const [overflowing, setOverflowing] = useState(false);

	// 说明文字单行省略，只有真正被截断时才挂气泡，避免悬停出现与正文重复的提示。
	useEffect(() => {
		const element = descRef.current;
		if (element === null) return;
		const measure = (): void => setOverflowing(element.scrollWidth > element.clientWidth + 1);
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		return () => observer.disconnect();
	}, [description]);

	return (
		<div className="settings-row">
			<div className="settings-row-text">
				<div className="settings-row-label" id={labelId}>
					{label}
				</div>
				<div
					ref={descRef}
					className="settings-row-desc"
					data-tooltip={overflowing ? description : undefined}
					data-tooltip-tone={overflowing ? "help" : undefined}
				>
					{description}
				</div>
			</div>
			<div className="settings-row-control">
				<SettingsRowLabelContext.Provider value={labelId}>{control}</SettingsRowLabelContext.Provider>
			</div>
		</div>
	);
}

export function Toggle({
	checked,
	disabled,
	onChange,
}: {
	readonly checked: boolean;
	readonly disabled?: boolean;
	/** 提供时开关可点击；缺省时保持只读展示（编辑器预览等占位项使用）。 */
	readonly onChange?: (checked: boolean) => void;
}): JSX.Element {
	const readOnly = disabled === true || onChange === undefined;
	const labelId = useSettingsRowLabel();
	return (
		<button
			type="button"
			role="switch"
			aria-checked={checked}
			aria-labelledby={labelId}
			disabled={readOnly}
			className={`settings-toggle ${checked ? "is-on" : ""} ${readOnly ? "is-disabled" : ""}`}
			onClick={() => {
				if (!readOnly) onChange(!checked);
			}}
		>
			<span className="settings-toggle-knob" />
		</button>
	);
}
