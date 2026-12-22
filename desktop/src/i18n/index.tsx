import { createContext, useContext, useEffect, useMemo, type JSX, type ReactNode } from "react";

import { EN } from "./en.ts";

/** 界面语言偏好：auto 跟随系统。 */
export type LanguageChoice = "auto" | "zh-CN" | "en";
export type Locale = "zh-CN" | "en";

export type Translate = (source: string, vars?: Readonly<Record<string, string | number>>) => string;

export interface I18nContextValue {
	readonly locale: Locale;
	readonly t: Translate;
}

/** 非组件代码（工具函数）使用的当前语言；由 Provider 在渲染时同步。 */
let activeLocale: Locale = "zh-CN";

/** 当前生效的语言；供格式化等非组件代码使用。 */
export function currentLocale(): Locale {
	return activeLocale;
}

/** 系统语言为中文时用简体中文，其余一律英文。 */
export function systemLocale(language = typeof navigator === "undefined" ? "" : navigator.language): Locale {
	return language.toLowerCase().startsWith("zh") ? "zh-CN" : "en";
}

export function resolveLocale(choice: LanguageChoice | undefined): Locale {
	return choice === "zh-CN" || choice === "en" ? choice : systemLocale();
}

/** 同步非组件代码使用的语言；应用启动时在 Provider 之外也会先调用一次。 */
export function setActiveLocale(locale: Locale): void {
	activeLocale = locale;
}

export function translate(locale: Locale, source: string, vars?: Readonly<Record<string, string | number>>): string {
	const template = locale === "en" ? (EN[source] ?? source) : source;
	if (vars === undefined) return template;
	return template.replace(/\{(\w+)\}/g, (placeholder, key: string) => (key in vars ? String(vars[key]) : placeholder));
}

/** 组件外可用的翻译函数；语言由 `I18nProvider` 维护。 */
export function t(source: string, vars?: Readonly<Record<string, string | number>>): string {
	return translate(activeLocale, source, vars);
}

const I18nContext = createContext<I18nContextValue>({
	locale: "zh-CN",
	t: (source, vars) => translate("zh-CN", source, vars),
});

/** 语言由应用设置驱动；切换后通过 context 触发整棵界面重渲染。 */
export function I18nProvider({
	choice,
	children,
}: {
	readonly choice: LanguageChoice;
	readonly children: ReactNode;
}): JSX.Element {
	const locale = resolveLocale(choice);
	// 同步给工具函数：子组件渲染期间调用 t() 时就能拿到本次语言。
	setActiveLocale(locale);
	useEffect(() => {
		document.documentElement.lang = locale;
	}, [locale]);
	const value = useMemo<I18nContextValue>(
		() => ({ locale, t: (source, vars) => translate(locale, source, vars) }),
		[locale],
	);
	return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
	return useContext(I18nContext);
}

/** 组件内取翻译函数；同时订阅语言变化，语言切换后自动重渲染。 */
export function useT(): Translate {
	return useContext(I18nContext).t;
}
