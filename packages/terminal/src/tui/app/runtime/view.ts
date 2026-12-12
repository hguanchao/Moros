import {
	planHeaderInView,
	specHeaderInView,
	subagentFailureRowInView,
	subagentGroupHeaderInView,
	thinkingBlockInView,
	todoHeaderInView,
	toolBlockInView,
	toolGroupHeaderInView,
} from "../transcript/index.ts";
import { specStageLabel } from "../copy/index.ts";
import { invalidateTranscriptPrefix, markTranscriptDirty } from "./transcript-state.ts";
import { openPlanReview, openSpecReview, showPage } from "./pages.ts";
import type { TuiHost } from "./types.ts";

/**
 * 双击对话流里的可展开行。
 *
 * 审批卡显示时也复用这一套：审批是模态的，但上方的对话流仍然可以查看，不能被一起冻结。
 * 返回 true 表示这一下已被某个可展开行消费。
 */
export function togglingTranscriptAt(
	host: TuiHost,
	row: number,
	column: number,
	mainHeight: number,
	width: number,
): boolean {
	const state = host.state;
	// 展开状态是就地修改的：前缀缓存只比较回合引用，不会发现这种变化，必须显式失效
	const refresh = (): void => {
		invalidateTranscriptPrefix(state);
		markTranscriptDirty(state);
	};
	// 展开状态改完后统一收尾：失效缓存、清掉双击判定、停止跟随并重绘；返回 true 表示已消费该次点击
	const settle = (): true => {
		refresh();
		state.lastClick = undefined;
		state.follow = false;
		host.render();
		return true;
	};
	if (row > mainHeight || column >= width - 1) return false;
	const view = host.currentTranscript(width);

	const plan = planHeaderInView(view, mainHeight, state.scrollTop, row);
	if (plan !== undefined) {
		// 审批卡还在等回答时不开第二个模态页，先让使用者处理当前审批
		if (state.approvalPrompt === undefined) {
			state.lastClick = undefined;
			openPlanReview(host, plan);
			host.render();
		}
		return true;
	}

	const spec = specHeaderInView(view, mainHeight, state.scrollTop, row);
	if (spec !== undefined) {
		if (state.approvalPrompt === undefined) {
			state.lastClick = undefined;
			const active = host.activeSpec();
			// 只有当前阶段的提交能进审批；历史阶段的卡片退到只读查看，审批动作没有意义
			if (active !== undefined && active.stage === spec.stage) {
				openSpecReview(host, spec);
			} else {
				state.viewer = { title: `Spec · ${specStageLabel(spec.stage)}`, text: spec.text };
				showPage(state, "viewer");
			}
			host.render();
		}
		return true;
	}

	const block = thinkingBlockInView(view, mainHeight, state.scrollTop, row);
	if (block !== undefined) {
		block.expanded = !block.expanded;
		// 保持标题在点击时的屏幕位置：跟随到底部会让长内容直接跳到末尾
		return settle();
	}

	const group = toolGroupHeaderInView(view, mainHeight, state.scrollTop, row);
	if (group !== undefined) {
		group.expanded = !group.expanded;
		// 组头收起后下级也收起：重新展开时成员不会留着上一次摊开的详情
		if (!group.expanded) {
			for (const member of group.members) {
				member.detailExpanded = false;
				member.resultExpanded = false;
			}
		}
		return settle();
	}

	const tool = toolBlockInView(view, mainHeight, state.scrollTop, row);
	if (tool !== undefined) {
		// 一次双击把这一行藏着的东西打开。有 fullDetail 时展开的就是它本身
		// （文件类工具的结果、或被截短的命令），不再另铺一遍原始结果
		const open = tool.detailExpanded === true || tool.resultExpanded === true;
		tool.detailExpanded = !open;
		// 两个展开标志互斥：有完整详情时只展开详情，否则结果色带会被追加第二遍
		tool.resultExpanded = !open && tool.fullDetail === undefined && tool.result !== undefined;
		return settle();
	}

	const todo = todoHeaderInView(view, mainHeight, state.scrollTop, row);
	if (todo !== undefined) {
		todo.collapsed = todo.collapsed !== true;
		return settle();
	}

	const subagents = subagentGroupHeaderInView(view, mainHeight, state.scrollTop, row);
	if (subagents !== undefined) {
		subagents.expanded = subagents.expanded !== true;
		// 与工具组一致：组收起时把成员的失败详情也收起
		if (!subagents.expanded) {
			for (const member of subagents.members) member.expanded = false;
		}
		return settle();
	}

	// 失败的子代理清单行:双击展开/收起失败原因
	const failedRow = subagentFailureRowInView(view, mainHeight, state.scrollTop, row);
	if (failedRow !== undefined) {
		const member = failedRow.group.members.find((item) => item.callId === failedRow.callId);
		if (member !== undefined) {
			member.expanded = member.expanded !== true;
			return settle();
		}
	}
	return false;
}
