/**
 * 运行错误的分类与文案：错误条和对话流摘要都按这里给出的「一句话标题」展示。
 *
 * 原则（NN/g 错误文案规范）：先说发生了什么、再说该做什么；原始服务商报错只作为
 * 次要详情，不用「操作失败」这类泛化措辞。
 * 分类优先级：上游 HTTP 状态码 → 上游 error.type/code → 错误消息启发式。
 */

export interface RunErrorFacts {
	/** 原始错误消息（未本地化）。 */
	readonly message: string;
	/** 上游 HTTP 状态码；非 HTTP 错误不设置。 */
	readonly status?: number;
	/** 上游 error.type / error.code（如 insufficient_quota、rate_limit_exceeded）。 */
	readonly errorType?: string;
}

export interface RunErrorActions {
	/** 重试有意义：瞬时错误（网络/限流/服务端故障），重发同一上下文可能成功。 */
	readonly retry: boolean;
	/** 切换模型有意义：错误与当前模型绑定（配额/上下文超限/鉴权），换模型可能绕开。 */
	readonly switchModel: boolean;
}

type RunErrorCategory = "quota" | "auth" | "notFound" | "rate" | "transient" | "context" | "invalid" | "unknown";

const QUOTA = /(?:insufficient[ _]?(?:credits?|quota|balance)|out of (?:its )?allowance|billing|quota|余额|额度)/i;
const AUTH = /(?:invalid[ _]api[ _]key|unauthorized|authentication|permission|401|403)/i;
const NOT_FOUND = /(?:not[ _]found|does not exist|doesn't exist|404)/i;
const RATE = /(?:rate[ _]limit|too[ _]many[ _]requests|overloaded|429)/i;
const CONTEXT =
	/(?:context[ _]length|context_window|maximum context|too many tokens|prompt size|上下文(?:长度|超出|超限))/i;
const TRANSIENT =
	/(?:HTTP (?:408|409|5\d\d)|timeout|timed out|fetch failed|ECONN|ENOTFOUND|ETIMEDOUT|socket hang up|EAI_AGAIN|network|server[ _]error|internal[ _]error|unavailable)/i;
const INVALID = /(?:invalid[ _]request|bad[ _]request|400)/i;

/** 状态码优先；没有状态码时按上游错误类型、再按消息特征归类。 */
function categorize(facts: RunErrorFacts): RunErrorCategory {
	const status = facts.status;
	if (status !== undefined) {
		if (status === 402) return "quota";
		if (status === 401 || status === 403) return "auth";
		if (status === 404) return "notFound";
		if (status === 429) return "rate";
		if (status === 408 || status === 409 || status >= 500) return "transient";
		if (status >= 400) return "invalid";
	}
	const type = facts.errorType ?? "";
	if (QUOTA.test(type)) return "quota";
	if (AUTH.test(type)) return "auth";
	if (NOT_FOUND.test(type)) return "notFound";
	if (RATE.test(type)) return "rate";
	if (CONTEXT.test(type)) return "context";
	if (TRANSIENT.test(type)) return "transient";
	if (INVALID.test(type)) return "invalid";
	if (QUOTA.test(facts.message)) return "quota";
	if (AUTH.test(facts.message)) return "auth";
	if (CONTEXT.test(facts.message)) return "context";
	if (NOT_FOUND.test(facts.message)) return "notFound";
	if (RATE.test(facts.message)) return "rate";
	if (TRANSIENT.test(facts.message)) return "transient";
	return "unknown";
}

/**
 * 错误条按钮：模型绑定类只给切模型；瞬时类给重试 + 切模型；未知错误只给重试。
 */
export function classifyRunError(facts: RunErrorFacts): RunErrorActions {
	switch (categorize(facts)) {
		case "rate":
		case "transient":
			return { retry: true, switchModel: true };
		case "unknown":
			return { retry: true, switchModel: false };
		default:
			return { retry: false, switchModel: true };
	}
}

/** 错误条/对话流的一句话标题：发生了什么 + 建议动作（中文源文案，由界面层翻译）。 */
export function runErrorHeadline(facts: RunErrorFacts): string {
	switch (categorize(facts)) {
		case "quota":
			return "模型服务额度不足，请充值或切换模型";
		case "auth":
			return "模型服务鉴权失败，请检查 API Key 或切换模型";
		case "notFound":
			return "模型或接口不存在，请检查配置或切换模型";
		case "rate":
			return "模型服务请求过于频繁，请稍后重试或切换模型";
		case "transient":
			return "模型服务暂时不可用，请稍后重试或切换模型";
		case "context":
			return "请求超出模型上下文上限，请缩短对话或切换模型";
		case "invalid":
			return "请求被模型服务拒绝，请检查参数或切换模型";
		default:
			return "模型请求失败，请重试或切换模型";
	}
}
