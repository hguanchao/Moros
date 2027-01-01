import type { JSX } from "react";

import { useT } from "../i18n/index.tsx";

/** 新任务页与会话空态共用的品牌区：Mark 方块、标题与一句话定位（Loopline · New task）。 */
export function EmptyBrand(): JSX.Element {
	const t = useT();
	return (
		<div className="welcome-brand">
			<span className="nt-mark" aria-hidden="true">
				M
			</span>
			<h2 className="nt-title">{t("今天想让 Moros 做什么？")}</h2>
			<p className="nt-sub">{t("本地优先的办公与编程 Agent，自主规划、执行并交付结果")}</p>
		</div>
	);
}
