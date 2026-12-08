import { currentLocale, t } from "../i18n/index.tsx";

/** 会话列表与轨迹里使用的相对时间；超过一周只显示日期。 */
export function relativeTime(iso: string | undefined): string {
	if (iso === undefined) return "";
	const time = Date.parse(iso);
	if (!Number.isFinite(time)) return "";
	const delta = Date.now() - time;
	if (delta < 60_000) return t("刚刚");
	if (delta < 3_600_000) return t("{count} 分钟前", { count: Math.floor(delta / 60_000) });
	if (delta < 86_400_000) return t("{count} 小时前", { count: Math.floor(delta / 3_600_000) });
	if (delta < 7 * 86_400_000) return t("{count} 天前", { count: Math.floor(delta / 86_400_000) });
	return new Date(time).toLocaleDateString(currentLocale(), { month: "short", day: "numeric" });
}

export function formatDuration(ms: number | undefined): string {
	if (ms === undefined) return "";
	if (ms < 1_000) return `${Math.round(ms)} ms`;
	if (ms < 60_000) return `${(ms / 1_000).toFixed(1)} s`;
	let minutes = Math.floor(ms / 60_000);
	let seconds = Math.round((ms % 60_000) / 1_000);
	// 余数四舍五入到 60 秒时要进位，否则会出现「5m 60s」这种不存在的时间写法。
	if (seconds === 60) {
		minutes += 1;
		seconds = 0;
	}
	return `${minutes}m ${seconds}s`;
}

export function formatBytes(bytes: number): string {
	const KB = 1_024;
	const MB = KB * 1_024;
	const GB = MB * 1_024;
	if (bytes < KB) return `${bytes} B`;
	if (bytes < MB) return `${(bytes / KB).toFixed(1)} KB`;
	if (bytes < GB) return `${(bytes / MB).toFixed(1)} MB`;
	return `${(bytes / GB).toFixed(1)} GB`;
}

export function fileName(path: string): string {
	const parts = path.split("/");
	return parts.at(-1) ?? path;
}

/** 取首行并压平空白；按码位截断，避免把 emoji 的代理对切成半个。 */
export function firstLine(text: string, limit = 120): string {
	const line = text.replaceAll(/\s+/g, " ").trim();
	const chars = Array.from(line);
	if (chars.length <= limit) return line;
	if (limit <= 0) return "";
	return `${chars.slice(0, limit - 1).join("")}…`;
}

/** Windows 事件里的相对路径是反斜杠；界面统一显示为 `/`。 */
export function displayPath(path: string): string {
	return path.replaceAll("\\", "/");
}
