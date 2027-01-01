import { t as tr } from "../i18n/index.tsx";

/** 把毫秒时长格式化为 ms / 秒 / x分y秒，供子代理列表、任务详情等展示复用。 */
export function formatMs(ms: number): string {
	if (ms < 1_000) return `${Math.round(ms)} ms`;
	const seconds = Math.round(ms / 1_000);
	if (seconds < 60) return tr("{seconds} 秒", { seconds });
	return tr("{minutes}分{seconds}秒", { minutes: Math.floor(seconds / 60), seconds: seconds % 60 });
}
