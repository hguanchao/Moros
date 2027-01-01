import { useEffect, useRef, useState, type FormEvent, type JSX } from "react";

import type { BrowserBounds } from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { useT } from "../i18n/index.tsx";
import { ArrowLeftIcon, ArrowRightIcon, ArrowUpRightIcon, GlobeIcon, RefreshIcon } from "../components/Icons.tsx";

/** 把地址栏输入解析成可加载的 http(s) URL；本地开发地址自动补 http，其余域名补 https。 */
export function normalizeBrowserAddress(raw: string): string | undefined {
	const text = raw.trim();
	if (text.length === 0) return undefined;
	if (/^https?:\/\//i.test(text)) return text;
	if (/^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?([/?#]|$)/i.test(text)) return `http://${text}`;
	if (/^[a-z][a-z0-9+.-]*:/i.test(text)) return undefined;
	if (/^[\w-]+(\.[\w-]+)+(:\d+)?([/?#]|$)/.test(text)) return `https://${text}`;
	return undefined;
}

/**
 * 工作台内嵌浏览器：Rust 侧原生子 WebView（WebView2）按面板 bounds 贴在 `.browser-frame-host` 占位上，
 * 真实加载网页（不受 X-Frame-Options / CSP frame-ancestors 限制）；标签切换或面板收起时隐藏原生层。
 */
export function BrowserPage({ active = true }: { readonly active?: boolean }): JSX.Element {
	const t = useT();
	const [history, setHistory] = useState<readonly string[]>([]);
	const [index, setIndex] = useState(-1);
	const [address, setAddress] = useState("");
	const [error, setError] = useState<string | undefined>(undefined);
	const hostRef = useRef<HTMLDivElement | null>(null);
	const createdRef = useRef(false);
	const indexRef = useRef(-1);
	const url = index >= 0 ? history[index] : undefined;

	useEffect(() => {
		indexRef.current = index;
	}, [index]);

	const boundsOf = (): BrowserBounds | undefined => {
		const host = hostRef.current;
		if (host === null) return undefined;
		const rect = host.getBoundingClientRect();
		if (rect.width <= 0 || rect.height <= 0) return undefined;
		return {
			x: Math.round(rect.left),
			y: Math.round(rect.top),
			width: Math.round(rect.width),
			height: Math.round(rect.height),
		};
	};

	// 网页内部跳转（点击链接、重定向）通过 WebView 导航事件同步回地址栏与当前历史项。
	useEffect(() => {
		return window.moros.onBrowserUrl((info) => {
			setAddress(info.url);
			setHistory((prev) => {
				const current = indexRef.current;
				if (current < 0 || current >= prev.length || prev[current] === info.url) return prev;
				const next = [...prev];
				next[current] = info.url;
				return next;
			});
		});
	}, []);

	// 卸载时关闭并释放原生 WebView。
	useEffect(
		() => () => {
			if (createdRef.current) {
				createdRef.current = false;
				void call(window.moros.browserClose()).catch(() => undefined);
			}
		},
		[],
	);

	// 首次导航创建子 WebView；之后随面板位置/尺寸变化同步 bounds，并按标签激活状态显隐原生层。
	useEffect(() => {
		if (url === undefined) return;
		if (!active) {
			if (createdRef.current) void call(window.moros.browserSetVisible(false)).catch(() => undefined);
			return;
		}
		const bounds = boundsOf();
		if (!createdRef.current) {
			createdRef.current = true;
			if (bounds !== undefined) {
				void call(window.moros.browserOpen(url, bounds)).catch((cause: unknown) => setError(errorMessage(cause)));
			}
		} else {
			if (bounds !== undefined) void call(window.moros.browserSetBounds(bounds)).catch(() => undefined);
			void call(window.moros.browserSetVisible(true)).catch(() => undefined);
		}
		const sync = (): void => {
			const next = boundsOf();
			if (next !== undefined && createdRef.current) {
				void call(window.moros.browserSetBounds(next)).catch(() => undefined);
			}
		};
		const host = hostRef.current;
		const observer = new ResizeObserver(sync);
		if (host !== null) observer.observe(host);
		window.addEventListener("resize", sync);
		return () => {
			observer.disconnect();
			window.removeEventListener("resize", sync);
		};
	}, [url, active]);

	const navigate = (raw: string): void => {
		const resolved = normalizeBrowserAddress(raw);
		if (resolved === undefined) {
			setError(t("地址仅支持 http(s) 与 localhost"));
			return;
		}
		setError(undefined);
		const nextIndex = index + 1;
		setHistory((prev) => [...prev.slice(0, nextIndex), resolved]);
		setIndex(nextIndex);
		setAddress(resolved);
		if (createdRef.current) {
			void call(window.moros.browserNavigate(resolved)).catch((cause: unknown) => setError(errorMessage(cause)));
		}
	};

	const handleSubmit = (event: FormEvent<HTMLFormElement>): void => {
		event.preventDefault();
		navigate(address);
	};

	const goTo = (nextIndex: number): void => {
		if (nextIndex < 0 || nextIndex >= history.length || nextIndex === index) return;
		const target = history[nextIndex];
		if (target === undefined) return;
		setIndex(nextIndex);
		setAddress(target);
		setError(undefined);
		void call(window.moros.browserNavigate(target)).catch((cause: unknown) => setError(errorMessage(cause)));
	};

	const reload = (): void => {
		if (url === undefined) return;
		void call(window.moros.browserReload()).catch((cause: unknown) => setError(errorMessage(cause)));
	};

	const openExternal = (): void => {
		if (url === undefined) return;
		void call(window.moros.openExternal(url)).catch((cause: unknown) => setError(errorMessage(cause)));
	};

	return (
		<div className="browser-shell">
			<div className="browser-bar">
				<div className="browser-nav">
					<button
						type="button"
						className="browser-nav-btn"
						aria-label={t("后退")}
						disabled={index <= 0}
						onClick={() => goTo(index - 1)}
					>
						<ArrowLeftIcon size={13} />
					</button>
					<button
						type="button"
						className="browser-nav-btn"
						aria-label={t("前进")}
						disabled={index < 0 || index >= history.length - 1}
						onClick={() => goTo(index + 1)}
					>
						<ArrowRightIcon size={13} />
					</button>
					<button
						type="button"
						className="browser-nav-btn"
						aria-label={t("刷新")}
						disabled={url === undefined}
						onClick={reload}
					>
						<RefreshIcon size={13} />
					</button>
				</div>
				<form className="browser-address" onSubmit={handleSubmit}>
					<GlobeIcon size={12} />
					<input
						className="browser-address-input"
						value={address}
						aria-label={t("地址")}
						placeholder="localhost:3000"
						autoComplete="off"
						autoCapitalize="off"
						spellCheck={false}
						onChange={(event) => {
							setAddress(event.target.value);
							if (error !== undefined) setError(undefined);
						}}
					/>
				</form>
				<button
					type="button"
					className="browser-nav-btn"
					aria-label={t("在外部浏览器中打开")}
					data-tooltip={t("在外部浏览器中打开")}
					disabled={url === undefined}
					onClick={openExternal}
				>
					<ArrowUpRightIcon size={13} />
				</button>
			</div>
			{error === undefined ? null : (
				<div className="browser-error" role="alert">
					{error}
				</div>
			)}
			{url === undefined ? (
				<div className="browser-page browser-start">
					<div className="bp-topline">
						<span className="bp-brand">
							<span className="bp-logo">M</span>
							{t("Moros 浏览器")}
						</span>
						<span className="bp-pill">{t("本地预览")}</span>
					</div>
					<div className="bp-hero">
						<span className="bp-kicker">{t("工作台")}</span>
						<h1>{t("预览本地与线上页面")}</h1>
						<p className="bp-lead">{t("在地址栏输入 http(s) 地址、localhost 或 127.0.0.1 即可在工作台内打开。")}</p>
					</div>
				</div>
			) : (
				<div className="browser-frame-host" ref={hostRef} />
			)}
		</div>
	);
}
