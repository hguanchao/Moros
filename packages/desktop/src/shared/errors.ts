/**
 * 用户可见错误文案的唯一映射。
 *
 * 原则：模型/供应商错误保留原文（排查需要）；已知的技术错误翻译成可行动的中文；
 * 中文原文不再二次包装；未知英文兜底为“操作失败：…”，避免直接抛底层术语。
 * 英文界面只翻译错误码，其余保留原文（Core/主进程错误本身是英文）。
 */

type ErrorLocale = "zh-CN" | "en";

const RPC_LABELS: Readonly<Record<string, string>> = {
	"trust-required": "工作区尚未信任，请先确认信任后再操作",
	"session-busy": "会话正被占用或只读，请稍后重试",
	"no-project": "当前没有打开的项目",
	"no-session": "当前没有活动会话",
	"session-not-archived": "会话已不在归档状态",
	aborted: "操作已取消",
	"invalid-request": "请求参数无效",
	"user-instructions-conflict": "个性化指令已在其他位置修改，请重新载入后再保存",
	"branch-not-found": "分支不存在或已被删除，请重新选择",
	"git-checkout-failed": "切换分支失败，请检查 Git 状态后重试",
	"worktree-dirty": "项目有未提交的改动，暂不能切换分支。请先提交或暂存后再试。",
	"workspace-busy": "当前工作区正在执行任务，暂时无法切换分支",
	"invalid-project": "项目目录不可访问或尚未登记",
	"open-folder-failed": "无法打开项目文件夹",
	"project-active": "当前项目无法从侧栏移除",
	"invalid-project-name": "项目名称不合法",
};

const RPC_LABELS_EN: Readonly<Record<string, string>> = {
	"trust-required": "This workspace is not trusted yet. Trust it before continuing.",
	"session-busy": "The session is busy or read-only. Try again later.",
	"no-project": "No project is open.",
	"no-session": "No active session.",
	"session-not-archived": "The session is no longer archived.",
	aborted: "The operation was canceled.",
	"invalid-request": "Invalid request parameters.",
	"user-instructions-conflict": "Personal instructions changed elsewhere. Reload before saving.",
};

const OS_LABELS: Readonly<Record<string, string>> = {
	EACCES: "没有权限访问目标文件或目录",
	EPERM: "没有权限执行该操作",
	ENOENT: "目标文件或目录不存在",
	ENOSPC: "磁盘空间不足",
	EEXIST: "目标已存在",
	EBUSY: "目标正被占用，请稍后重试",
};

const OS_LABELS_EN: Readonly<Record<string, string>> = {
	EACCES: "Permission denied for the target file or directory.",
	EPERM: "You do not have permission to perform this operation.",
	ENOENT: "The target file or directory does not exist.",
	ENOSPC: "Not enough disk space.",
	EEXIST: "The target already exists.",
	EBUSY: "The target is in use. Try again later.",
};

type MessageRule = readonly [RegExp, string | ((match: RegExpMatchArray) => string)];

const MESSAGE_RULES: readonly MessageRule[] = [
	[/^A turn is already running/i, "当前回合仍在运行，请等待完成后再试"],
	[/^A review is already running/i, "已有审查任务在运行，请稍候"],
	[/^A review is running/i, "审查任务正在运行，请等待完成"],
	[/^The active session changed/i, "当前会话已切换，请重新发送"],
	[/^Session is being updated/i, "会话正在更新，请稍后重试"],
	[/^Session is busy$/i, "会话正忙，请稍后重试"],
	[/^Session is read-only/i, "会话为只读，可能正在另一个窗口使用"],
	[/^Message is empty$/i, "消息内容为空"],
	[/^No active user input at seq /i, "这条消息已不在当前对话中"],
	[
		/^The conversation before this message contains unfinished tool calls$/i,
		"这条消息之前还有未结束的工具调用，无法重发",
	],
	[/^Workspace trust is required/i, "请先确认工作区信任"],
	[/^No project is open$/i, "当前没有打开的项目"],
	[/^No session is active$/i, "当前没有活动会话"],
	[/^The selected session is unavailable$/i, "所选会话不可用"],
	[/^Session .* is not available in this project/i, "会话不属于当前项目或已被删除"],
	[/^Session lease heartbeat failed/i, "会话心跳异常，写入已暂停；请重新打开会话后再继续"],
	[/^Review failed:\s*(.+)$/i, (match) => `审查失败：${match[1]}`],
	[/^The review produced no report$/i, "审查没有产出报告"],
	[/^Skipped empty instruction file/i, "指令文件为空，已跳过"],
	[/^Skipped instruction file (.+?):\s*(.+)$/i, (match) => `无法读取指令文件 ${match[1]}：${match[2]}`],
	[
		/^review_model resolves to the session model/i,
		"审查模型与会话模型相同，审查结果可能缺少独立视角；建议在设置中指定独立审查模型",
	],
	[
		/^(Reviewer|Compactor) model is unavailable:\s*(.+)$/i,
		(match) => `${match[1] === "Reviewer" ? "审查" : "压缩"}模型不可用：${match[2]}`,
	],
	[/^Cannot load MCP configuration:\s*(.+)$/i, (match) => `无法加载 MCP 配置：${match[1]}`],
	[/^Subagent event write failed:\s*(.+)$/i, (match) => `子代理事件写入失败：${match[1]}`],
	[/^Cannot read sessions directory/i, "无法读取会话目录，部分会话可能未显示"],
	[/^Cannot read project session directory/i, "无法读取项目会话目录，部分会话可能未显示"],
	[/^Skipped session directory (.+?):\s*(.+)$/i, (match) => `已跳过无法读取的会话目录 ${match[1]}`],
	[/^Skipped invalid snapshot record at line (\d+)/i, (match) => `快照记录损坏（第 ${match[1]} 行），已跳过`],
	[
		/^Truncated (\d+) incomplete trailing event bytes in (.+)$/i,
		(match) => `事件流尾部有 ${match[1]} 字节不完整数据，已自动截断`,
	],
	[/^Event listener failed after appending seq (\d+)/i, (match) => `事件订阅处理失败（seq ${match[1]}）`],
];

/** 模型/供应商/网络错误保留原文；这些信息对排查有价值。 */
const RAW_ERROR =
	/(?:HTTP \d{3}|invalid_request_error|rate limit|context length|insufficient[ _]?(?:credits?|quota|balance)|out of (?:its )?allowance|billing|quota|fetch failed|ECONN|ENOTFOUND|ETIMEDOUT|socket hang up)/i;

export function describeUserError(errorOrMessage: unknown, locale: ErrorLocale = "zh-CN"): string {
	const raw = errorOrMessage instanceof Error ? errorOrMessage.message : String(errorOrMessage);
	const code =
		typeof errorOrMessage === "object" &&
		errorOrMessage !== null &&
		"code" in errorOrMessage &&
		typeof errorOrMessage.code === "string"
			? errorOrMessage.code
			: undefined;
	if (code !== undefined) {
		const label = locale === "en" ? (RPC_LABELS_EN[code] ?? OS_LABELS_EN[code]) : (RPC_LABELS[code] ?? OS_LABELS[code]);
		if (label !== undefined) return label;
	}
	if (locale === "en") return raw;
	for (const [pattern, label] of MESSAGE_RULES) {
		const match = raw.match(pattern);
		if (match !== null) return typeof label === "function" ? label(match) : label;
	}
	if (RAW_ERROR.test(raw)) return raw;
	if (/[\u4e00-\u9fff]/.test(raw)) return raw;
	return `操作失败：${raw}`;
}
