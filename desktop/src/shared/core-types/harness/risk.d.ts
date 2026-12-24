/**
 * 命令风险分级：给审批闸门提供「该不该打断使用者」的确定性依据。
 *
 * 这里不用模型，只做规则判定——auto 档的意义是省掉重复确认，不是把判断力外包给
 * 另一个概率模型。分级口径只有一件事：这条命令**最坏能造成什么后果**。
 *
 * - low：只读、构建、测试、版本探测，以及工作区内的仓库脚本；错了也能重跑。
 * - medium：工作区内的可回滚写入（新建、复制、格式化、git 提交）；有快照兜底。
 * - high：越过工作区边界、联网、提权、装包、执行内联代码、破坏性动作，以及**认不出来**的命令。
 *
 * 认不出来的命令归 high 是有意的：没有沙箱时，「已知安全才放行」是唯一诚实的姿势，
 * 使用者可以用审批卡的「本会话放行」按命令前缀把它降级成免打扰。
 */
/** 命令风险分级。 */
export type RiskLevel = "low" | "medium" | "high";
export interface RiskAssessment {
	readonly level: RiskLevel;
	/** 命中规则的稳定标识；写进审批事件，事后能解释「为什么问这一下」。 */
	readonly rule: string;
}
/** 没有命令文本的工具（写文件等）按中风险处理：写入由快照与路径沙箱兜底。 */
export declare const FILE_TOOL_RISK: RiskAssessment;
/** auto 档可以静默放行的等级；high 一律转人工审批。 */
export declare function isAutoApproved(level: RiskLevel): boolean;
/**
 * 评估一条命令的风险等级。
 *
 * 命令按 `;`、`&`、`|`、换行切成多段，整条命令取各段中最高的那一级——`cd x && rm -rf y`
 * 里前半段再无害，也挡不住后半段是 high。
 * @param command 模型给出的原始命令文本。
 * @returns 风险等级与命中规则；无法识别时返回 high。
 */
export declare function assessCommandRisk(command: string): RiskAssessment;
