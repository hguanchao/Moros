import { useEffect, useRef, useState, type JSX } from "react";

import type { McpStatus } from "@moros/core/mcp/types.ts";
import type { SkillSummary } from "@moros/core/skills.ts";
import type { ConfigSummary } from "../../shared/contract.ts";

import {
	FileTextIcon,
	FolderIcon,
	RefreshIcon,
	PlusIcon,
	PuzzleIcon,
	SearchIcon,
	SparklesIcon,
} from "../../components/Icons.tsx";
import { SettingsSection } from "./primitives.tsx";
import { useMenuPresence } from "../../hooks/use-menu-presence.ts";

import { useT, t as tr } from "../../i18n/index.tsx";

type ExtensionTab = "plugins" | "skills" | "mcp";

/**
 * 扩展面板：把插件、Skills 与 MCP 三类 Agent 能力集中管理。
 * 插件后端机制尚未落地，保留占位空态；Skills 与 MCP 直接消费已就绪的 IPC。
 */
export function ExtensionsPanel({
	summary,
	skills,
	mcp,
	mcpHealth,
	mcpBlocked,
	onHealth,
	onReconnect,
	onAdd,
	onEdit,
	onDelete,
	onReload,
	onSkillAdd,
	onSkillDelete,
	onSkillImport,
	onSkillRefresh,
}: {
	readonly summary: ConfigSummary | undefined;
	readonly skills: readonly SkillSummary[];
	readonly mcp: readonly McpStatus[];
	readonly mcpHealth: readonly string[];
	readonly mcpBlocked: boolean;
	readonly onHealth: () => Promise<void>;
	readonly onReconnect: (name: string) => Promise<void>;
	readonly onAdd: () => void;
	readonly onEdit: (name: string) => Promise<void>;
	readonly onDelete: (name: string) => Promise<void>;
	readonly onReload: () => Promise<void>;
	readonly onSkillAdd: () => void;
	readonly onSkillDelete: (path: string) => Promise<void>;
	readonly onSkillImport: () => Promise<void>;
	readonly onSkillRefresh: () => Promise<void>;
}): JSX.Element {
	const t = useT();
	const [tab, setTab] = useState<ExtensionTab>("skills");
	const tabs: readonly { readonly key: ExtensionTab; readonly label: string }[] = [
		{ key: "plugins", label: t("插件") },
		{ key: "skills", label: "Skills" },
		{ key: "mcp", label: "MCP" },
	];
	return (
		<div className="extensions-panel">
			<div className="extensions-tabs" role="tablist" aria-label={t("扩展类型")}>
				{tabs.map((item) => (
					<button
						key={item.key}
						type="button"
						role="tab"
						aria-selected={tab === item.key}
						className={`settings-tab ${tab === item.key ? "is-active" : ""}`}
						onClick={() => setTab(item.key)}
					>
						{item.label}
					</button>
				))}
			</div>
			{/* key 绑定标签，切换时重挂载子视图以播放入场动画 */}
			<div className="extensions-body" key={tab}>
				{tab === "plugins" ? <PluginsEmpty /> : null}
				{tab === "skills" ? (
					<SkillsPanel
						skills={skills}
						summary={summary}
						mcpBlocked={mcpBlocked}
						onAdd={onSkillAdd}
						onDelete={onSkillDelete}
						onImport={onSkillImport}
						onRefresh={onSkillRefresh}
					/>
				) : null}
				{tab === "mcp" ? (
					<McpPanel
						mcp={mcp}
						mcpHealth={mcpHealth}
						mcpBlocked={mcpBlocked}
						onHealth={onHealth}
						onReconnect={onReconnect}
						onAdd={onAdd}
						onEdit={onEdit}
						onDelete={onDelete}
						onReload={onReload}
					/>
				) : null}
			</div>
		</div>
	);
}

/** 插件占位：后端尚无插件机制，明确说明现状而不提供无响应的操作按钮。 */
function PluginsEmpty(): JSX.Element {
	const t = useT();
	return (
		<SettingsSection title={t("插件")} description={t("发现与管理扩展包，为 Agent 添加新的工具与工作流。")}>
			<div className="settings-coming-soon">
				<div className="settings-coming-soon-icon">
					<PuzzleIcon size={22} />
				</div>
				<h2>{t("插件能力即将推出")}</h2>
				<p>{t("插件机制正在建设中。目前可通过 Skills 与 MCP 为 Agent 扩展能力，两者可在上方标签切换查看。")}</p>
			</div>
		</SettingsSection>
	);
}

/** Skills：按来源分组，用户技能可添加/导入/删除，工作区与共享目录技能只读。 */
function SkillsPanel({
	skills,
	summary,
	mcpBlocked,
	onAdd,
	onDelete,
	onImport,
	onRefresh,
}: {
	readonly skills: readonly SkillSummary[];
	readonly summary: ConfigSummary | undefined;
	readonly mcpBlocked: boolean;
	readonly onAdd: () => void;
	readonly onDelete: (path: string) => Promise<void>;
	readonly onImport: () => Promise<void>;
	readonly onRefresh: () => Promise<void>;
}): JSX.Element {
	const t = useT();
	const [query, setQuery] = useState("");
	const [addMenuOpen, setAddMenuOpen] = useState(false);
	const { mounted: addMenuMounted, closing: addMenuClosing } = useMenuPresence(addMenuOpen);
	const addMenuRef = useRef<HTMLDivElement>(null);

	useEffect(() => {
		if (!addMenuOpen) return;
		const close = (event: PointerEvent): void => {
			if (!addMenuRef.current?.contains(event.target as Node)) setAddMenuOpen(false);
		};
		const onKey = (event: KeyboardEvent): void => {
			if (event.key === "Escape") setAddMenuOpen(false);
		};
		document.addEventListener("pointerdown", close);
		document.addEventListener("keydown", onKey);
		return () => {
			document.removeEventListener("pointerdown", close);
			document.removeEventListener("keydown", onKey);
		};
	}, [addMenuOpen]);

	// 搜索按名称与描述过滤；只有用户级技能（~/.moros/skills）可删。
	const needle = query.trim().toLowerCase();
	const matched =
		needle.length === 0
			? skills
			: skills.filter((skill) => `${skill.name} ${skill.description}`.toLowerCase().includes(needle));
	const userSkills = matched.filter((skill) => skill.scope === "user");
	const readonlySkills = matched.filter((skill) => skill.scope === "project");
	const renderRow = (skill: SkillSummary): JSX.Element => (
		<div className="skill-row" key={`${skill.scope}:${skill.path}`}>
			<span className="ext-row-icon">
				<SparklesIcon size={14} />
			</span>
			<span className="ext-row-main">
				<strong>{skill.name}</strong>
				<span className={`ext-row-desc${skill.description ? " text-help" : ""}`}>
					{skill.description || t("无描述")}
				</span>
			</span>
			{skill.scope === "user" ? (
				<span className="mcp-actions">
					<button className="ghost-button small" disabled={mcpBlocked} onClick={() => void onDelete(skill.path)}>
						{t("删除")}
					</button>
				</span>
			) : (
				<span className="pill">{t("只读")}</span>
			)}
		</div>
	);
	return (
		<>
			<div className="ext-toolbar">
				<div className="ext-search">
					<SearchIcon size={14} />
					<input
						className="text-input"
						value={query}
						onChange={(event) => setQuery(event.target.value)}
						placeholder={t("搜索技能")}
						aria-label={t("搜索技能")}
					/>
				</div>
				<button className="ghost-button ext-icon-button" aria-label={t("刷新技能")} onClick={() => void onRefresh()}>
					<RefreshIcon size={16} />
				</button>
				<div className="ext-add-menu" ref={addMenuRef}>
					<button
						className="primary-button ext-icon-button"
						aria-label={t("添加技能")}
						aria-expanded={addMenuOpen}
						disabled={mcpBlocked}
						onClick={() => setAddMenuOpen((open) => !open)}
					>
						<PlusIcon size={16} />
					</button>
					{addMenuMounted ? (
						<div
							className={`ext-add-dropdown menu-surface ${addMenuClosing ? "is-closing" : ""}`}
							data-menu-direction="up"
						>
							<button
								type="button"
								onClick={() => {
									setAddMenuOpen(false);
									onAdd();
								}}
							>
								<FileTextIcon size={14} />
								{t("添加技能")}
							</button>
							<button
								type="button"
								onClick={() => {
									setAddMenuOpen(false);
									void onImport();
								}}
							>
								<FolderIcon size={14} />
								{t("上传技能")}
							</button>
						</div>
					) : null}
				</div>
			</div>
			{mcpBlocked ? <div className="mcp-busy-hint">{t("当前有回合正在运行，期间不能添加或删除技能。")}</div> : null}
			{skills.length === 0 ? (
				<div className="settings-empty-hint text-help">
					{t("没有可用技能。点右上角 + 新建，或上传一个含 SKILL.md 的目录。")}
				</div>
			) : matched.length === 0 ? (
				<div className="settings-empty-hint">{t("没有匹配的技能。")}</div>
			) : (
				<div className="skill-list">
					{userSkills.map(renderRow)}
					{readonlySkills.length > 0 ? (
						<>
							<div className="ext-group-title">{t("工作区与共享技能（只读）")}</div>
							{readonlySkills.map(renderRow)}
						</>
					) : null}
				</div>
			)}
			{summary !== undefined && summary.skipped.length > 0 ? (
				<div className="inline-notice notice-warn">
					{t("跳过条目：{items}", {
						items: summary.skipped.map((item) => `${item.path}（${item.reason}）`).join("；"),
					})}
				</div>
			) : null}
		</>
	);
}

/** MCP 连接状态文案：用语义词替代原始枚举值，便于一眼读懂。 */
function mcpStatusLabel(status: string): string {
	switch (status) {
		case "connected":
			return tr("已连接");
		case "connecting":
			return tr("连接中");
		case "unreachable":
			return tr("连接失败");
		case "disabled":
			return tr("已禁用");
		default:
			return tr("未连接");
	}
}

/** MCP：外部工具服务器的连接状态与管理，回合运行中禁止增删改。 */
function McpPanel({
	mcp,
	mcpHealth,
	mcpBlocked,
	onHealth,
	onReconnect,
	onAdd,
	onEdit,
	onDelete,
	onReload,
}: {
	readonly mcp: readonly McpStatus[];
	readonly mcpHealth: readonly string[];
	readonly mcpBlocked: boolean;
	readonly onHealth: () => Promise<void>;
	readonly onReconnect: (name: string) => Promise<void>;
	readonly onAdd: () => void;
	readonly onEdit: (name: string) => Promise<void>;
	readonly onDelete: (name: string) => Promise<void>;
	readonly onReload: () => Promise<void>;
}): JSX.Element {
	const connected = mcp.filter((server) => server.status === "connected").length;
	const t = useT();
	return (
		<SettingsSection
			title="MCP"
			description={t("外部工具服务器为 Agent 提供额外工具；添加或编辑后连接到下一回合生效。")}
		>
			<div className="section-head">
				<span className="mcp-summary">
					{mcp.length === 0 ? t("未配置 server") : t("{connected} / {total} 已连接", { connected, total: mcp.length })}
				</span>
				<span className="ext-actions">
					<button className="ghost-button small" onClick={() => void onHealth()}>
						<RefreshIcon size={13} />
						{t("健康检查")}
					</button>
					<button className="ghost-button small" disabled={mcpBlocked} onClick={() => void onReload()}>
						<RefreshIcon size={13} />
						{t("重新加载")}
					</button>
					<button className="primary-button small" disabled={mcpBlocked} onClick={onAdd}>
						<PlusIcon size={14} />
						{t("添加连接器")}
					</button>
				</span>
			</div>
			{mcpBlocked ? (
				<div className="mcp-busy-hint">{t("当前有回合正在运行，期间不能新增、编辑或删除 MCP 服务器。")}</div>
			) : null}
			{mcp.length === 0 ? (
				<div className="settings-empty-hint text-help">{t("没有配置 MCP server。点「添加连接器」新建一个。")}</div>
			) : (
				<div className="mcp-list">
					{mcp.map((server) => {
						const isConnected = server.status === "connected";
						return (
							<div className={`mcp-row ${mcpBlocked ? "is-busy" : ""}`} key={server.name}>
								<span className={`status-dot status-${isConnected ? "ok" : "error"}`} />
								<span className="ext-row-main">
									<strong>{server.name}</strong>
									<span className="ext-row-desc">{server.detail || t("无详情")}</span>
								</span>
								<span className={`pill ${isConnected ? "" : "warn"}`}>{mcpStatusLabel(server.status)}</span>
								<span className="mcp-actions">
									<button className="ghost-button small" disabled={mcpBlocked} onClick={() => void onEdit(server.name)}>
										{t("编辑")}
									</button>
									<button className="ghost-button small" onClick={() => void onReconnect(server.name)}>
										{t("重连")}
									</button>
									<button
										className="ghost-button small"
										disabled={mcpBlocked}
										onClick={() => void onDelete(server.name)}
									>
										{t("删除")}
									</button>
								</span>
							</div>
						);
					})}
				</div>
			)}
			{mcpHealth.length > 0 ? (
				<div className="mcp-health-output">
					<div className="detail-label">{t("健康检查输出")}</div>
					{mcpHealth.map((line) => (
						<div className="mcp-health" key={line}>
							{line}
						</div>
					))}
				</div>
			) : null}
		</SettingsSection>
	);
}
