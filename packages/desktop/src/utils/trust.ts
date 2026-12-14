import type { WorkspaceTrustView } from "../shared/contract.ts";

/**
 * 是否需要弹出工作区信任门：工作区带有工作区配置、工作区技能或 AGENTS.md，且用户尚未决策。
 * 打开/添加工作区即询问（与主流 agent 一致），不等到首次发送消息。
 */
export function needsWorkspaceTrust(trust: WorkspaceTrustView | undefined): boolean {
	return trust?.required === true && trust.decision === null;
}
