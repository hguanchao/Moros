import type { JSX } from "react";

import { useT } from "../i18n/index.tsx";

/** 新任务页与会话空态共用的品牌区：图标、产品名与一句话说明。 */
export function EmptyBrand(): JSX.Element {
	const t = useT();
	return (
		<div className="welcome-brand">
			<span className="welcome-brand-logo" aria-hidden="true" />
			<h2 className="welcome-brand-name">Moros Harness</h2>
			<p className="welcome-brand-desc">{t("本地优先的办公与编程 Agent，自主规划、执行并交付结果")}</p>
		</div>
	);
}
