import type { JSX } from "react";

import { useT } from "../i18n/index.tsx";
import { ArrowUpRightIcon } from "./Icons.tsx";

export interface SuggestedPromptsProps {
	/** 选中建议后回填到 Composer 草稿。 */
	readonly onPick: (text: string) => void;
}

/** 新建任务页的建议提示卡（AI Patterns · Suggested Prompts）：点击把提示词回填到输入框。 */
export function SuggestedPrompts({ onPick }: SuggestedPromptsProps): JSX.Element {
	const t = useT();
	const items: readonly { readonly title: string; readonly prompt: string }[] = [
		{ title: t("重构工作区搜索"), prompt: t("把工作区搜索改成键盘优先，并按项目分组结果") },
		{ title: t("解释这次代码改动"), prompt: t("用通俗的话说明本轮 3 个文件改了什么") },
		{ title: t("整理发布说明"), prompt: t("把本周合并的改动整理成一条发布说明") },
		{ title: t("排查失败的测试"), prompt: t("找出 cargo test 失败的原因并修复") },
	];
	return (
		<div className="sugg" role="group" aria-label={t("建议的提示词")}>
			{items.map((item) => (
				<button type="button" className="sugg-card" key={item.title} onClick={() => onPick(item.prompt)}>
					<span className="sugg-title">{item.title}</span>
					<span className="sugg-desc">{item.prompt}</span>
					<ArrowUpRightIcon size={14} className="sugg-arrow" />
				</button>
			))}
		</div>
	);
}
