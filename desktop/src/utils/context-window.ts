import type { ModelCatalog } from "@moros/core/core.ts";

/** 模型在目录中的上下文窗口上限；缺省、0、负数或非有限数视为未知（不展示百分比）。 */
export function resolveContextWindow(
	models: ModelCatalog | undefined,
	model: { readonly provider: string; readonly model: string } | undefined,
): number | undefined {
	if (models === undefined || model === undefined) return undefined;
	const provider = models.providers.find((entry) => entry.name === model.provider);
	const entry = provider?.models.find((candidate) => candidate.id === model.model);
	const window = entry?.contextWindow;
	return typeof window === "number" && Number.isFinite(window) && window > 0 ? window : undefined;
}

/** 上下文占用百分比：四舍五入并夹紧到 0–100；无窗口上限返回 undefined。 */
export function contextPercent(usedTokens: number, contextWindow: number | undefined): number | undefined {
	if (contextWindow === undefined) return undefined;
	const used = Number.isFinite(usedTokens) ? Math.max(0, usedTokens) : 0;
	return Math.min(100, Math.max(0, Math.round((used / contextWindow) * 100)));
}

/** 进度色阶：<80% 品牌色，80–94% 警告，≥95% 危险。 */
export function contextTone(percent: number): "brand" | "warn" | "danger" {
	if (percent >= 95) return "danger";
	if (percent >= 80) return "warn";
	return "brand";
}

/** 固定千分位格式，避免跟随系统区域设置让界面/测试抖动。 */
export function formatTokenCount(value: number): string {
	const safe = Number.isFinite(value) ? Math.max(0, Math.round(value)) : 0;
	return safe.toLocaleString("en-US");
}
