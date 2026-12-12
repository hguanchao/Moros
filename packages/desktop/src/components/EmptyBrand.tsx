import type { JSX } from "react";

import { MetaIcon } from "./Icons.tsx";
import { useT } from "../i18n/index.tsx";

/** 新任务页与会话空态共用的品牌区：图标、产品名与一句话说明。 */
export function EmptyBrand({
	onExample,
}: {
	/** 传入时展示可点击的场景示例；回调接收示例文本，由调用方回填草稿。会话空态不传。 */
	readonly onExample?: (text: string) => void;
}): JSX.Element {
	const t = useT();
	return (
		<div className="welcome-brand">
			<span className="welcome-brand-logo">
				<MetaIcon size={30} />
			</span>
			<h2 className="welcome-brand-name">Moros Harness</h2>
			<p className="welcome-brand-desc">{t("本地优先的办公与编程 Agent：会话、文件与模型都在你自己的机器上。")}</p>
			{onExample === undefined ? null : (
				<div className="welcome-brand-examples">
					<p className="welcome-brand-hint">{t("给它一个任务，试试：")}</p>
					<div className="welcome-example-list">
						{EXAMPLE_TASKS(t).map((example) => (
							<button className="welcome-example" key={example} onClick={() => onExample(example)}>
								{example}
							</button>
						))}
					</div>
				</div>
			)}
		</div>
	);
}

/** 示例按「本地 / 工作区 / 代码」三类场景给，而不是三条同质提示。 */
function EXAMPLE_TASKS(t: (source: string) => string): readonly string[] {
	return [t("总结这个工作区的结构"), t("运行测试并修复失败"), t("把这个函数改成异步")];
}
