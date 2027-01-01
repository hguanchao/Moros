import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type JSX,
	type KeyboardEvent as ReactKeyboardEvent,
	type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import type { ModelCatalog } from "@moros/core";
import type { SessionView } from "../shared/contract.ts";
import { useT } from "../i18n/index.tsx";
import { useApp } from "../store/state.tsx";
import { CheckIcon, ChevronDownIcon, ClockIcon, ListTreeIcon, SearchIcon, SparklesIcon } from "./Icons.tsx";

type ProviderEntry = ModelCatalog["providers"][number];
type ModelEntry = ProviderEntry["models"][number];

interface PickerItem {
	readonly provider: ProviderEntry;
	readonly entry: ModelEntry;
}

interface RecentRef {
	readonly provider: string;
	readonly model: string;
}

interface Placement {
	readonly left: number;
	readonly top: number;
	readonly origin: string;
	readonly below: boolean;
}

const RECENT_STORAGE_KEY = "moros.model-picker.recent";
const RECENT_LIMIT = 6;

/** 供应商标记：多词英文取前两个词首字母（AWS Bedrock → AB），其余取首字符（Anthropic → A、火山方舟 → 火）。 */
export function providerMark(name: string): string {
	const trimmed = name.trim();
	if (trimmed.length === 0) return "?";
	const words = trimmed.split(/[\s_-]+/).filter(Boolean);
	const first = words[0];
	const second = words[1];
	if (first !== undefined && second !== undefined && /^[a-z]/i.test(first) && /^[a-z]/i.test(second)) {
		return `${first[0] ?? ""}${second[0] ?? ""}`.toUpperCase();
	}
	return ([...trimmed][0] ?? "?").toUpperCase();
}

export function formatContextWindow(tokens: number): string {
	if (tokens >= 1_000_000) return `${Number((tokens / 1_000_000).toFixed(1))}M`;
	if (tokens >= 1_000) return `${Math.round(tokens / 1_000)}K`;
	return String(tokens);
}

/** 模型行的元信息（对齐 demo 的 `均衡 · 200K`）：能力标签 + 上下文窗口，用 ` · ` 连接。 */
export function modelMeta(entry: ModelEntry, t: (source: string) => string): string {
	const parts: string[] = [];
	if (entry.capabilities?.includes("web-search") === true) parts.push(t("联网"));
	if (entry.input?.some((item) => item !== "text") === true) parts.push(t("多模态"));
	if (entry.reasoning) parts.push(t("推理"));
	if (entry.contextWindow !== undefined && entry.contextWindow > 0)
		parts.push(formatContextWindow(entry.contextWindow));
	return parts.join(" · ");
}

function loadRecent(): RecentRef[] {
	try {
		const raw = window.localStorage.getItem(RECENT_STORAGE_KEY);
		if (raw === null) return [];
		const parsed: unknown = JSON.parse(raw);
		if (!Array.isArray(parsed)) return [];
		return parsed
			.flatMap((item): RecentRef[] => {
				if (typeof item !== "object" || item === null) return [];
				const { provider, model } = item as { provider?: unknown; model?: unknown };
				return typeof provider === "string" && typeof model === "string" ? [{ provider, model }] : [];
			})
			.slice(0, RECENT_LIMIT);
	} catch {
		return [];
	}
}

function saveRecent(list: readonly RecentRef[]): void {
	try {
		window.localStorage.setItem(RECENT_STORAGE_KEY, JSON.stringify(list));
	} catch {
		// 存储不可用时仅放弃最近使用记录，不影响选择模型。
	}
}

export interface ModelPickerButtonProps {
	readonly model: SessionView["model"];
	readonly disabled: boolean;
	/** 选中模型；值为 `JSON.stringify([provider, modelId])`，与历史 Dropdown 约定一致。 */
	readonly onModelChange: (value: string) => void | Promise<void>;
}

/**
 * Scalable Model Picker（Loopline 1:1）：面向几十个供应商 / 上百个模型的模型选择浮层。
 * 顶部搜索 + 左侧供应商导航（最近使用 / 全部模型 / 各供应商）+ 右侧结果列表 + ↑↓ / Enter / Esc 键盘操作。
 */
export function ModelPickerButton({ model, disabled, onModelChange }: ModelPickerButtonProps): JSX.Element {
	const { state } = useApp();
	const t = useT();
	const providers = state.models.providers;
	const totalModels = useMemo(() => providers.reduce((sum, provider) => sum + provider.models.length, 0), [providers]);

	const [open, setOpen] = useState(false);
	const [query, setQuery] = useState("");
	const [side, setSide] = useState<string>("all");
	const [activeIndex, setActiveIndex] = useState(0);
	const [recent, setRecent] = useState<readonly RecentRef[]>(loadRecent);
	const [placement, setPlacement] = useState<Placement>({ left: 8, top: 8, origin: "12px 100%", below: false });

	const triggerRef = useRef<HTMLButtonElement | null>(null);
	const panelRef = useRef<HTMLDivElement | null>(null);
	const inputRef = useRef<HTMLInputElement | null>(null);

	const selectedProvider = model === undefined ? undefined : providers.find((item) => item.name === model.provider);
	const selectedEntry =
		model === undefined ? undefined : selectedProvider?.models.find((item) => item.id === model.model);
	const modelLabel = model === undefined ? t("选择模型") : (selectedEntry?.name ?? model.model);
	const selectedMeta = selectedEntry === undefined ? "" : modelMeta(selectedEntry, t);
	const triggerTip =
		model === undefined
			? t("选择模型")
			: [t("模型"), model.provider, modelLabel, ...(selectedMeta === "" ? [] : [selectedMeta])].join(" · ");

	const recentItems = useMemo(
		() =>
			recent.flatMap((ref): PickerItem[] => {
				const provider = providers.find((item) => item.name === ref.provider);
				const entry = provider?.models.find((item) => item.id === ref.model);
				return provider === undefined || entry === undefined ? [] : [{ provider, entry }];
			}),
		[providers, recent],
	);

	const trimmedQuery = query.trim().toLowerCase();
	const hasQuery = trimmedQuery.length > 0;

	const results = useMemo((): {
		readonly items: readonly PickerItem[];
		readonly title: ReactNode;
		readonly showProvider: boolean;
	} => {
		if (hasQuery) {
			const items: PickerItem[] = [];
			for (const provider of providers) {
				for (const entry of provider.models) {
					const hay = `${provider.name} ${entry.name ?? ""} ${entry.id} ${modelMeta(entry, t)}`.toLowerCase();
					if (hay.includes(trimmedQuery)) items.push({ provider, entry });
				}
			}
			return { items, title: t("搜索结果 · {count} 个模型", { count: items.length }), showProvider: true };
		}
		if (side === "recent") return { items: recentItems, title: t("最近使用"), showProvider: true };
		if (side === "all") {
			const items: PickerItem[] = [];
			for (const provider of providers) {
				for (const entry of provider.models) items.push({ provider, entry });
			}
			return { items, title: t("全部模型 · {count} 个模型", { count: items.length }), showProvider: true };
		}
		const provider = providers.find((item) => item.name === side) ?? selectedProvider ?? providers[0];
		if (provider === undefined) return { items: [], title: "", showProvider: false };
		const items = provider.models.map((entry) => ({ provider, entry }));
		return {
			items,
			title: (
				<>
					<span className="provider-mark">{providerMark(provider.name)}</span>
					{provider.name} · {t("{count} 个模型", { count: items.length })}
				</>
			),
			showProvider: false,
		};
	}, [hasQuery, providers, recentItems, selectedProvider, side, t, trimmedQuery]);

	const isSelected = (item: PickerItem): boolean =>
		model !== undefined && item.provider.name === model.provider && item.entry.id === model.model;

	const place = useCallback((): void => {
		const button = triggerRef.current;
		const panel = panelRef.current;
		if (button === null || panel === null) return;
		const br = button.getBoundingClientRect();
		const w = panel.offsetWidth;
		const h = panel.offsetHeight;
		// 浮层紧贴模型胶囊：纵向 8px，默认向上展开；横向左缘对齐触发胶囊，右侧放不下时改为右缘对齐。
		const aboveTop = br.top - h - 8;
		const fitsAbove = aboveTop >= 8;
		const belowFits = window.innerHeight - br.bottom >= h + 18;
		const above = fitsAbove || !belowFits;
		let left = br.left - 8;
		if (left + w > window.innerWidth - 8) left = br.right - w + 8;
		left = Math.min(Math.max(8, left), window.innerWidth - w - 8);
		const top = Math.min(Math.max(8, above ? aboveTop : br.bottom + 8), window.innerHeight - h - 8);
		const originX = Math.min(Math.max(12, br.left + br.width / 2 - left), w - 12);
		setPlacement({ left, top, origin: `${originX}px ${above ? "100%" : "0%"}`, below: !above });
	}, []);

	useLayoutEffect(() => {
		if (!open) return;
		place();
		inputRef.current?.focus({ preventScroll: true });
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
		if (!open) return;
		const active = panelRef.current?.querySelector<HTMLElement>(".mp-row.is-active");
		if (active !== null && active !== undefined && typeof active.scrollIntoView === "function") {
			active.scrollIntoView({ block: "nearest" });
		}
	}, [activeIndex, open, results]);

	const openPicker = (): void => {
		const defaultSide = selectedProvider?.name ?? "all";
		setQuery("");
		setSide(defaultSide);
		const idx =
			selectedProvider === undefined || model === undefined
				? -1
				: selectedProvider.models.findIndex((entry) => entry.id === model.model);
		setActiveIndex(Math.max(0, idx));
		setOpen(true);
	};

	const pickSide = (next: string): void => {
		setSide(next);
		setQuery("");
		setActiveIndex(0);
		inputRef.current?.focus();
	};

	const choose = (item: PickerItem | undefined): void => {
		if (item === undefined) return;
		const ref = { provider: item.provider.name, model: item.entry.id };
		if (model === undefined || model.provider !== ref.provider || model.model !== ref.model) {
			const nextRecent = [
				ref,
				...recent.filter((entry) => !(entry.provider === ref.provider && entry.model === ref.model)),
			].slice(0, RECENT_LIMIT);
			setRecent(nextRecent);
			saveRecent(nextRecent);
			void Promise.resolve(onModelChange(JSON.stringify([ref.provider, ref.model])));
		}
		setOpen(false);
		triggerRef.current?.focus();
	};

	const onInputKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>): void => {
		const count = results.items.length;
		if (event.key === "ArrowDown" || event.key === "ArrowUp") {
			event.preventDefault();
			if (count === 0) return;
			const step = event.key === "ArrowDown" ? 1 : -1;
			setActiveIndex((prev) => (Math.min(prev, count - 1) + step + count) % count);
		} else if (event.key === "Enter") {
			event.preventDefault();
			choose(results.items[Math.min(activeIndex, count - 1)]);
		}
	};

	return (
		<>
			<button
				ref={triggerRef}
				type="button"
				className="pill-btn model-pill"
				aria-haspopup="dialog"
				aria-expanded={open}
				aria-label={
					model === undefined
						? t("选择模型")
						: t("模型 · {provider} · {model}", { provider: model.provider, model: modelLabel })
				}
				data-tooltip={triggerTip}
				disabled={disabled}
				onClick={() => {
					if (open) setOpen(false);
					else openPicker();
				}}
			>
				{model === undefined ? (
					<>
						<span>{t("选择模型")}</span>
						<ChevronDownIcon size={12} className="ic chev" />
					</>
				) : (
					<>
						<span className="provider-mark" aria-hidden="true">
							{providerMark(model.provider)}
						</span>
						<span>{modelLabel}</span>
						<ChevronDownIcon size={12} className="ic chev" />
					</>
				)}
			</button>
			{open
				? createPortal(
						<div
							ref={panelRef}
							className={`model-picker${placement.below ? " is-below" : ""}`}
							role="dialog"
							aria-label={t("选择模型")}
							style={{ left: placement.left, top: placement.top, transformOrigin: placement.origin }}
						>
							<div className="mp-search">
								<SearchIcon size={15} className="ic" />
								<input
									ref={inputRef}
									type="search"
									autoComplete="off"
									spellCheck={false}
									placeholder={t("搜索 {providers} 个供应商、{models} 个模型…", {
										providers: providers.length,
										models: totalModels,
									})}
									aria-label={t("搜索模型或供应商")}
									value={query}
									onChange={(event) => {
										setQuery(event.target.value);
										setActiveIndex(0);
									}}
									onKeyDown={onInputKeyDown}
								/>
								<kbd>Esc</kbd>
							</div>
							<div className="mp-body">
								<aside className="mp-side" aria-label={t("供应商")}>
									<button
										type="button"
										className={`mp-nav-item${!hasQuery && side === "recent" ? " is-active" : ""}`}
										onClick={() => pickSide("recent")}
									>
										<span className="mp-nav-ic">
											<ClockIcon size={14} className="ic" />
										</span>
										<span className="mp-nav-name">{t("最近使用")}</span>
										<span className="mp-count">{recentItems.length}</span>
									</button>
									<button
										type="button"
										className={`mp-nav-item${!hasQuery && side === "all" ? " is-active" : ""}`}
										onClick={() => pickSide("all")}
									>
										<span className="mp-nav-ic">
											<ListTreeIcon size={14} className="ic" />
										</span>
										<span className="mp-nav-name">{t("全部模型")}</span>
										<span className="mp-count">{totalModels}</span>
									</button>
									<div className="mp-divider" />
									{providers.map((provider) => (
										<button
											key={provider.name}
											type="button"
											className={`mp-nav-item${!hasQuery && side === provider.name ? " is-active" : ""}`}
											onClick={() => pickSide(provider.name)}
										>
											<span className="mp-nav-mark">{providerMark(provider.name)}</span>
											<span className="mp-nav-name">{provider.name}</span>
											<span className="mp-count">{provider.models.length}</span>
										</button>
									))}
								</aside>
								<div className="mp-main">
									<div className="mp-list-head">{results.title}</div>
									<div className="mp-list" role="listbox" aria-label={t("模型列表")}>
										{providers.length === 0 ? (
											<div className="mp-empty">
												{t("暂无可用供应商")}
												<span>{t("请先在设置中添加供应商与模型")}</span>
											</div>
										) : results.items.length === 0 ? (
											<div className="mp-empty">
												{hasQuery ? t("没有匹配的模型") : t("暂无最近使用的模型")}
												<span>{hasQuery ? t("试试模型名、供应商或能力说明") : t("选择任意模型后会出现在这里")}</span>
											</div>
										) : (
											results.items.map((item, index) => {
												const selected = isSelected(item);
												return (
													<button
														key={`${item.provider.name}/${item.entry.id}`}
														type="button"
														role="option"
														aria-selected={selected}
														tabIndex={-1}
														className={`mp-row${selected ? " is-selected" : ""}${index === activeIndex ? " is-active" : ""}`}
														onMouseEnter={() => setActiveIndex(index)}
														onClick={() => choose(item)}
													>
														{results.showProvider ? (
															<span className="mp-row-mark">{providerMark(item.provider.name)}</span>
														) : (
															<span className="mp-row-ic">
																<SparklesIcon size={14} className="ic" />
															</span>
														)}
														<span className="mp-row-main">
															<span className="mp-name">{item.entry.name ?? item.entry.id}</span>
															{results.showProvider ? <span className="mp-sub">{item.provider.name}</span> : null}
														</span>
														<span className="mp-meta">{modelMeta(item.entry, t)}</span>
														{selected ? <CheckIcon size={14} className="mp-check" /> : null}
													</button>
												);
											})
										)}
									</div>
								</div>
							</div>
							<div className="mp-foot">
								<span>
									{t("{providers} 个供应商 · {models} 个模型", {
										providers: providers.length,
										models: totalModels,
									})}
								</span>
								<span className="mp-keys">{t("↑↓ 选择 · Enter 切换 · Esc 关闭")}</span>
							</div>
						</div>,
						document.body,
					)
				: null}
		</>
	);
}
