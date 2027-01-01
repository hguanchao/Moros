/**
 * 界面文案本地化映射。
 *
 * Core 的领域数据（会话标题、风险等级、推理档位、审批原因）保持英文稳定标识，
 * 只在展示层转换成当前界面语言。这样事件流、导出与协议不受界面文案影响。
 */

import type { ReasoningEffort } from "@moros/core";
import type { RiskLevel } from "@moros/core";
import { t } from "../i18n/index.tsx";

/** Core 的默认会话标题哨兵；展示为「新会话」。 */
const CORE_DEFAULT_TITLE = "New session";
const CORE_UNTITLED_TITLE = "Untitled session";

/** 推理档位：出现在输入区、设置页与轨迹里。 */
const EFFORT_LABELS: Readonly<Record<ReasoningEffort, string>> = {
	off: "推理关闭",
	minimal: "极低",
	low: "低",
	medium: "中",
	high: "高",
	xhigh: "极高",
	max: "最高",
};

/** 风险等级：审批卡与轨迹共用。 */
const RISK_LABELS: Readonly<Record<RiskLevel, string>> = {
	low: "低风险",
	medium: "中风险",
	high: "高风险",
};

/**
 * 风险规则 id 的说明；未知 id 原样回退，便于新增规则时仍能显示。
 * 与 core/src/harness/risk.ts 的 RULES 一一对应。
 */
const RISK_RULE_LABELS: Readonly<Record<string, string>> = {
	"version-probe": "版本查询",
	"interpreter-inline": "内联解释器代码",
	"privilege-escalation": "提权操作",
	"network-egress": "网络访问",
	"destructive-command": "破坏性命令",
	"infra-control": "系统服务操作",
	"download-and-run": "下载并执行",
	"package-install": "安装依赖",
	"git-destructive": "破坏性 Git 操作",
	"workspace-mutation": "修改工作区文件",
	"git-write": "写入 Git",
	"git-read": "读取 Git",
	"git-other": "Git 操作",
	navigation: "目录切换",
	"read-only": "只读命令",
	"build-test": "构建/测试",
	"repo-script": "运行仓库脚本",
	"no-command": "无命令",
	"unknown-command": "未识别命令",
};

/** 会话标题：把 Core 的内部哨兵替换为当前语言；用户自定义标题原样返回。 */
export function displaySessionTitle(title: string): string {
	if (title === CORE_DEFAULT_TITLE || title === CORE_UNTITLED_TITLE) return t("新会话");
	return title;
}

/** 推理档位标签；未知值回退原值，避免配置升级后界面空掉。 */
export function effortText(effort: ReasoningEffort | string): string {
	return t(EFFORT_LABELS[effort as ReasoningEffort] ?? effort);
}

/** 风险等级标签。 */
export function riskText(risk: RiskLevel | string): string {
	return t(RISK_LABELS[risk as RiskLevel] ?? risk);
}

/** 风险规则说明；未知 id 直接显示 id。 */
export function riskRuleText(rule: string): string {
	return t(RISK_RULE_LABELS[rule] ?? rule);
}

/**
 * 把 Core 的英文审批原因转成当前语言摘要。
 *
 * Core 的格式形如：
 *   `Tool requires approval: powershell (high risk · unknown-command)`
 *   `Tool requires approval: powershell (high risk · unknown-command); reviewer: 允许，因为…`
 * 若结构不匹配（Core 后续改文案），原样返回，保证信息不丢。
 */
export function approvalReasonText(reason: string): string {
	const match = /^Tool requires approval:\s*(.+?)\s*\((\w+) risk · ([\w-]+)\)(?:;\s*reviewer:\s*([\s\S]+))?$/.exec(
		reason,
	);
	if (match === null) return reason;
	const [, tool, level, rule, reviewer] = match;
	const base = t("{tool} 需要审批（{risk} · {rule}）", {
		tool: tool ?? "",
		risk: riskText(level ?? ""),
		rule: riskRuleText(rule ?? ""),
	});
	return reviewer === undefined ? base : t("{base}；审查意见：{reviewer}", { base, reviewer });
}

/** 文件变更操作文案：变更页、变更卡与对话流共用。 */
export function changeOpLabel(op: "create" | "modify" | "delete"): string {
	if (op === "create") return t("新建");
	if (op === "delete") return t("删除");
	return t("修改");
}
