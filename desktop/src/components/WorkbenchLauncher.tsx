import type { JSX } from "react";

import { useT } from "../i18n/index.tsx";
import { openResource, type WorkbenchResourceKind, type WorkbenchState } from "../utils/workbench.ts";
import { BranchIcon, ChevronRightIcon, FolderOpenIcon, GlobeIcon, TerminalIcon } from "./Icons.tsx";

/** 工作台标签的展示元数据：标签栏、启动器资源区与标签页标题共用。 */
export interface TabMetaItem {
	readonly label: string;
	readonly description: string;
	readonly icon: JSX.Element;
}

/** 新标签页启动器的资源入口（对齐 demo 顺序：变更 / 计划 / 产物 / 来源 / 轨迹）。 */
const RESOURCE_LAUNCHER_KINDS: readonly WorkbenchResourceKind[] = ["changes", "plan", "artifacts", "sources", "trace"];

interface LauncherTool {
	readonly kind: WorkbenchResourceKind;
	readonly ariaKey: string;
	readonly labelKey: string;
	readonly descKey: string;
	readonly icon: JSX.Element;
	/** 仅在有会话上下文时展示（子代理对话流依赖当前会话事件）。 */
	readonly sessionOnly?: boolean;
}

const LAUNCHER_TOOLS: readonly LauncherTool[] = [
	{
		kind: "files",
		ariaKey: "打开代码与文档",
		labelKey: "代码与文档",
		descKey: "查看代码文件和 Markdown 文档",
		icon: <FolderOpenIcon size={14} />,
	},
	{
		kind: "terminal",
		ariaKey: "打开终端",
		labelKey: "终端",
		descKey: "在工作台内执行命令",
		icon: <TerminalIcon size={14} />,
	},
	{
		kind: "browser",
		ariaKey: "打开浏览器",
		labelKey: "浏览器",
		descKey: "预览本地与线上页面",
		icon: <GlobeIcon size={14} />,
	},
	{
		kind: "subtasks",
		ariaKey: "打开对话流",
		labelKey: "对话流",
		descKey: "查看子代理与子任务",
		icon: <BranchIcon size={14} />,
		sessionOnly: true,
	},
];

export interface WorkbenchLauncherProps {
	readonly hasSession: boolean;
	readonly workbench: WorkbenchState;
	readonly tabMeta: Readonly<Record<WorkbenchResourceKind, TabMetaItem>>;
	readonly onWorkbenchChange: (next: WorkbenchState) => void;
}

/** 工作台「新标签页」启动器：工具卡 + 会话资源入口；新建任务视图隐藏会话资源与副标题。 */
export function WorkbenchLauncher({
	hasSession,
	workbench,
	tabMeta,
	onWorkbenchChange,
}: WorkbenchLauncherProps): JSX.Element {
	const t = useT();
	const open = (kind: WorkbenchResourceKind): void => onWorkbenchChange(openResource(workbench, kind));

	return (
		<div className="conv-wb-launcher">
			<div className="launcher-inner">
				<div className="launcher-title">{t("新标签页")}</div>
				{hasSession ? <div className="launcher-sub">{t("工作台聚合文件、终端、浏览器与对话流")}</div> : null}
				<div className={`launcher-tools${hasSession ? "" : " is-task"}`} role="group" aria-label={t("工作台工具")}>
					{LAUNCHER_TOOLS.filter((tool) => tool.sessionOnly !== true || hasSession).map((tool) => (
						<button
							key={tool.kind}
							type="button"
							className="launcher-tool"
							aria-label={t(tool.ariaKey)}
							onClick={() => open(tool.kind)}
						>
							<span className="launcher-tool-icon">{tool.icon}</span>
							<strong>{t(tool.labelKey)}</strong>
							<small>{t(tool.descKey)}</small>
						</button>
					))}
				</div>
				{hasSession ? (
					<div className="launcher-resources">
						<div className="launcher-resources-title">{t("资源")}</div>
						<div className="launcher-rows" role="group" aria-label={t("打开会话资源")}>
							{RESOURCE_LAUNCHER_KINDS.map((kind, index) => {
								const item = tabMeta[kind];
								const label = t(item.label);
								return (
									<button
										key={kind}
										type="button"
										className="launcher-row"
										style={{ animationDelay: `${60 + index * 28}ms` }}
										aria-label={t("打开{tab}", { tab: label })}
										onClick={() => open(kind)}
									>
										<span className="launcher-row-icon">{item.icon}</span>
										<span className="launcher-row-copy">
											<strong>{label}</strong>
											<small>{t(item.description)}</small>
										</span>
										<span className="launcher-row-arrow" aria-hidden="true">
											<ChevronRightIcon size={14} />
										</span>
									</button>
								);
							})}
						</div>
					</div>
				) : null}
			</div>
		</div>
	);
}
