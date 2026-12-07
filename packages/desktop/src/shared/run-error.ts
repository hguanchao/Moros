/**
 * 运行错误的动作分类：错误条按此决定展示哪些操作按钮。
 *
 * 原则与 describeUserError 的 RAW_ERROR 一致：分类只判断「下一步能做什么」，
 * 不改写文案；输入应为未经本地化的原始错误消息。
 */

export interface RunErrorActions {
	/** 重试有意义：瞬时错误（网络/限流/服务端故障），重发同一上下文可能成功。 */
	readonly retry: boolean;
	/** 切换模型有意义：错误与当前模型绑定（配额/上下文超限/鉴权），换模型可能绕开。 */
	readonly switchModel: boolean;
}

/** 与模型绑定的错误：重试无意义，只能换模型或改配置。 */
const MODEL_BOUND =
	/(?:insufficient_quota|quota|billing|context[ _]length|maximum context|too many tokens|context_window_exceeded|invalid_api_key|authentication|permission denied|not_found|does not exist|deprecated)/i;

/** 瞬时错误：网络抖动、限流、服务端故障——重试是合理的第一反应。 */
const TRANSIENT =
	/(?:HTTP (?:408|409|429|5\d\d)|rate limit|overloaded|timeout|timed out|fetch failed|ECONN|ENOTFOUND|ETIMEDOUT|socket hang up|EAI_AGAIN|network)/i;

/**
 * - 模型绑定错误：只给切模型；
 * - 瞬时错误：重试 + 切模型；
 * - 其余未知错误：只给重试（不给误导性的切模型入口）。
 */
export function classifyRunError(message: string): RunErrorActions {
	if (MODEL_BOUND.test(message)) return { retry: false, switchModel: true };
	if (TRANSIENT.test(message)) return { retry: true, switchModel: true };
	return { retry: true, switchModel: false };
}
