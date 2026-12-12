import { useCallback, useEffect, useMemo, useRef, useState, type JSX, type ReactNode } from "react";

import type { SettingsPatch, SettingsSnapshot } from "@moros/core/config/settings.ts";
import type { McpStatus } from "@moros/core/mcp/types.ts";
import type { SkillSummary } from "@moros/core/skills.ts";
import type {
	ArchivedSessionPage,
	ArchivedSessionsQuery,
	ConfigSummary,
	McpServerDetail,
	McpServerDraftInput,
	SkillDraftInput,
	UserInstructionsSnapshot,
} from "../shared/contract.ts";
import { call, DesktopApiError, errorMessage } from "../api/api.ts";

import { useConfirm } from "../components/ConfirmDialog.tsx";

import { McpServerDialog } from "../components/McpServerDialog.tsx";
import { SidebarResizeHandle } from "../components/SidebarResizeHandle.tsx";
import { SkillDialog } from "../components/SkillDialog.tsx";
import {
	ArchiveIcon2,
	ArrowLeftIcon,
	PaletteIcon,
	PuzzleIcon,
	ServerIcon,
	SlidersHorizontalIcon,
	UserCogIcon,
	XIcon,
} from "../components/Icons.tsx";
import { ComingSoon } from "./settings/primitives.tsx";
import { AppearanceSettings } from "./settings/AppearanceSettings.tsx";
import { ArchiveManagementPanel } from "./settings/ArchiveManagementPanel.tsx";
import { ExtensionsPanel } from "./settings/ExtensionsPanel.tsx";
import { GeneralSettings } from "./settings/GeneralSettings.tsx";
import { PersonalizationPanel } from "./settings/PersonalizationPanel.tsx";
import { ProvidersTab } from "./settings/ProvidersTab.tsx";
import { useApp } from "../store/state.tsx";
import { useT, type Translate } from "../i18n/index.tsx";
import { instructionContentChanged, preserveInstructionNewlines } from "../utils/user-instructions.ts";

type IconComponent = (props: { size?: number }) => JSX.Element;
type NavItem = readonly [key: string, label: string, icon: IconComponent];
interface NavGroup {
	readonly title: string;
	readonly items: readonly NavItem[];
}

const NAV_GROUPS = (t: Translate): readonly NavGroup[] => [
	{
		title: t("常规设置"),
		items: [
			["general", t("常规"), SlidersHorizontalIcon],
			["appearance", t("外观"), PaletteIcon],
			["providers", t("供应商"), ServerIcon],
		],
	},
	{
		title: t("Agent 能力"),
		items: [
			["personalize", t("个性化"), UserCogIcon],
			["extensions", t("扩展"), PuzzleIcon],
		],
	},
	{
		title: t("数据与统计"),
		items: [["archive", t("归档管理"), ArchiveIcon2]],
	},
];

/** 设置独立视图：自带顶栏与左侧导航，整窗替代主工作区。 */
export function SettingsApp(): JSX.Element {
	const { state, dispatch } = useApp();
	const { confirm } = useConfirm();
	const t = useT();
	const [active, setActive] = useState(state.pendingSettingsSection ?? "general");
	// 消费进入设置时指定的分组（如从侧栏菜单进入「扩展」）。
	useEffect(() => {
		if (state.pendingSettingsSection === undefined) return;
		setActive(state.pendingSettingsSection);
		dispatch({ type: "settings-section-consumed" });
	}, [state.pendingSettingsSection, dispatch]);
	/** 设置内容滚动容器：切换标签时回到顶部，避免继承上一页的滚动位置。 */
	const settingsContentRef = useRef<HTMLElement | null>(null);
	const [settings, setSettings] = useState<SettingsSnapshot | undefined>(undefined);
	const [summary, setSummary] = useState<ConfigSummary | undefined>(undefined);
	const [skills, setSkills] = useState<readonly SkillSummary[]>([]);
	const [mcp, setMcp] = useState<readonly McpStatus[]>([]);
	const [mcpHealth, setMcpHealth] = useState<readonly string[]>([]);
	const [loadError, setLoadError] = useState<string | undefined>(undefined);
	const [pageNotice, setPageNotice] = useState<
		{ readonly level: "info" | "warn" | "error"; readonly message: string } | undefined
	>(undefined);
	const [userInstructions, setUserInstructions] = useState<UserInstructionsSnapshot | undefined>(undefined);
	const [instructionDraft, setInstructionDraft] = useState("");
	const [instructionsLoading, setInstructionsLoading] = useState(true);
	const [instructionsSaving, setInstructionsSaving] = useState(false);
	const [instructionsReadError, setInstructionsReadError] = useState(false);
	const [instructionsError, setInstructionsError] = useState<string | undefined>(undefined);
	const [instructionsConflict, setInstructionsConflict] = useState(false);
	const [instructionsNotice, setInstructionsNotice] = useState<string | undefined>(undefined);
	const [archiveQuery, setArchiveQuery] = useState("");
	/** 已应用（防抖后）的搜索词；输入框仍绑定 archiveQuery。 */
	const [archiveSearch, setArchiveSearch] = useState("");
	const [archiveProject, setArchiveProject] = useState("");
	const [archiveData, setArchiveData] = useState<
		{ readonly filterKey: string; readonly page: ArchivedSessionPage } | undefined
	>(undefined);
	const [archiveCursor, setArchiveCursor] = useState<number | undefined>(undefined);
	const [archiveReloadVersion, setArchiveReloadVersion] = useState(0);
	const [archiveLoading, setArchiveLoading] = useState(true);
	const [archiveError, setArchiveError] = useState<string | undefined>(undefined);
	const [archiveActionId, setArchiveActionId] = useState<string | undefined>(undefined);
	/** MCP 对话框：undefined 关闭；{ detail } 编辑（detail 为 null 表示新增）。 */
	const [mcpDialog, setMcpDialog] = useState<{ readonly detail: McpServerDetail | null } | undefined>(undefined);
	/** 技能对话框：仅新增，open 即显示。 */
	const [skillDialogOpen, setSkillDialogOpen] = useState(false);
	/** 本工作区是否有回合在飞；有则禁用 MCP 增删改（写通道侧也会拒绝，双层保护）。 */
	const mcpBlocked = Object.values(state.runStates).some((run) => run === "running" || run === "paused");

	/** 设置页的派生数据（模型目录、配置摘要、技能、MCP）；彼此独立，并行拉取。 */
	const refreshDerived = useCallback(async (): Promise<void> => {
		const [catalog, config, skills, mcp] = await Promise.all([
			call(window.moros.modelsList()).catch(() => undefined),
			call(window.moros.configSummary()).catch(() => undefined),
			call(window.moros.skillsList()).catch(() => []),
			call(window.moros.mcpStatus()).catch(() => []),
		]);
		if (catalog !== undefined) dispatch({ type: "models", models: catalog });
		if (config !== undefined) setSummary(config);
		setSkills(skills);
		setMcp(mcp);
	}, [dispatch]);

	const refresh = useCallback(async (): Promise<void> => {
		try {
			const next = await call(window.moros.settingsGet());
			setSettings(next);
			dispatch({ type: "settings", settings: next });
			await refreshDerived();
			setLoadError(undefined);
		} catch (error) {
			setLoadError(errorMessage(error));
		}
	}, [dispatch, refreshDerived]);

	useEffect(() => {
		void refresh();
	}, [refresh]);

	// 切换设置标签时重置滚动与页面提示；旧分组的“已保存”不应跟到新分组。
	useEffect(() => {
		settingsContentRef.current?.scrollTo({ top: 0 });
		setPageNotice(undefined);
	}, [active]);

	const instructionDraftRef = useRef(instructionDraft);
	const userInstructionsRef = useRef(userInstructions);
	const instructionBaseRef = useRef<string | undefined>(undefined);
	const instructionBaseRevisionRef = useRef<string | null | undefined>(undefined);
	const loadUserInstructions = useCallback(
		async (discardDraft = false): Promise<void> => {
			setInstructionsLoading(true);
			setInstructionsError(undefined);
			setInstructionsReadError(false);
			setInstructionsNotice(undefined);
			try {
				const snapshot = await call(window.moros.userInstructionsGet());
				const draftWasChanged =
					instructionBaseRef.current !== undefined &&
					instructionContentChanged(instructionDraftRef.current, instructionBaseRef.current);
				if (snapshot.oversized) {
					userInstructionsRef.current = snapshot;
					setUserInstructions(snapshot);
					return;
				}
				if (discardDraft || instructionBaseRef.current === undefined || !draftWasChanged) {
					userInstructionsRef.current = snapshot;
					instructionBaseRef.current = snapshot.content;
					instructionBaseRevisionRef.current = snapshot.revision;
					instructionDraftRef.current = snapshot.content;
					setUserInstructions(snapshot);
					setInstructionDraft(snapshot.content);
					setInstructionsConflict(false);
				} else {
					setInstructionsError(t("草稿有未保存更改。请复制草稿，或明确丢弃并重新载入最新版本。"));
					setInstructionsConflict(true);
				}
			} catch (error) {
				setInstructionsError(errorMessage(error));
				setInstructionsReadError(true);
			} finally {
				setInstructionsLoading(false);
			}
		},
		[t],
	);

	useEffect(() => {
		void loadUserInstructions();
	}, [loadUserInstructions]);

	// 归档列表每次查询都会扫描全部会话的事件流头尾；输入过程中防抖，避免逐字符触发。
	useEffect(() => {
		const timer = setTimeout(() => setArchiveSearch(archiveQuery.trim()), 250);
		return () => clearTimeout(timer);
	}, [archiveQuery]);
	const archiveFilterKey = JSON.stringify([archiveSearch, archiveProject]);
	const archivePage = archiveData?.filterKey === archiveFilterKey ? archiveData.page : undefined;
	const archiveRequestVersion = useRef(0);
	const archiveFiltersRef = useRef({ filterKey: archiveFilterKey, query: archiveSearch, projectRoot: archiveProject });
	archiveFiltersRef.current = { filterKey: archiveFilterKey, query: archiveSearch, projectRoot: archiveProject };
	const loadArchivedSessions = useCallback(
		async (
			filterKey: string,
			queryText: string,
			projectRoot: string,
			cursor?: number,
			append = false,
		): Promise<void> => {
			const requestVersion = ++archiveRequestVersion.current;
			setArchiveLoading(true);
			setArchiveError(undefined);
			const query: ArchivedSessionsQuery = {
				limit: 50,
				...(cursor === undefined ? {} : { cursor }),
				...(queryText.length === 0 ? {} : { query: queryText }),
				...(projectRoot.length === 0 ? {} : { projectRoot }),
			};
			try {
				const page = await call(window.moros.archivedSessionsList(query));
				if (requestVersion !== archiveRequestVersion.current || archiveFiltersRef.current.filterKey !== filterKey) {
					return;
				}
				setArchiveData((previous) => ({
					filterKey,
					page:
						append && previous?.filterKey === filterKey
							? { ...page, items: [...previous.page.items, ...page.items] }
							: page,
				}));
				setArchiveCursor(page.nextCursor);
			} catch (error) {
				if (requestVersion === archiveRequestVersion.current && archiveFiltersRef.current.filterKey === filterKey) {
					setArchiveError(errorMessage(error));
				}
			} finally {
				if (requestVersion === archiveRequestVersion.current) setArchiveLoading(false);
			}
		},
		[],
	);

	useEffect(() => {
		setArchiveCursor(undefined);
		void loadArchivedSessions(archiveFilterKey, archiveSearch, archiveProject);
		return () => {
			archiveRequestVersion.current += 1;
		};
	}, [archiveFilterKey, archiveReloadVersion, loadArchivedSessions]);

	const saveUserInstructions = async (): Promise<void> => {
		const snapshot = userInstructionsRef.current;
		if (snapshot === undefined || snapshot.oversized || instructionsSaving) return;
		const draft = instructionDraftRef.current;
		const baseContent = instructionBaseRef.current ?? "";
		const contentToSave = preserveInstructionNewlines(draft, baseContent);
		if (new TextEncoder().encode(contentToSave).byteLength > snapshot.maxBytes) {
			setInstructionsError(t("个性化指令不能超过 {bytes} 字节", { bytes: snapshot.maxBytes.toLocaleString() }));
			setInstructionsConflict(false);
			return;
		}
		setInstructionsSaving(true);
		setInstructionsError(undefined);
		setInstructionsConflict(false);
		setInstructionsNotice(undefined);
		try {
			const savedSnapshot = await call(window.moros.userInstructionsSave(contentToSave, snapshot.revision));
			userInstructionsRef.current = savedSnapshot;
			instructionBaseRef.current = savedSnapshot.content;
			instructionBaseRevisionRef.current = savedSnapshot.revision;
			instructionDraftRef.current = savedSnapshot.content;
			setUserInstructions(savedSnapshot);
			if (!savedSnapshot.oversized) setInstructionDraft(savedSnapshot.content);
			setInstructionsConflict(false);
			setInstructionsNotice(t("个性化指令已保存，将应用于之后开始的回合。"));
		} catch (error) {
			setInstructionsError(errorMessage(error));
			setInstructionsConflict(error instanceof DesktopApiError && error.code === "user-instructions-conflict");
		} finally {
			setInstructionsSaving(false);
		}
	};

	const update = async (patch: SettingsPatch, message?: string): Promise<SettingsSnapshot | undefined> => {
		try {
			const next = await call(window.moros.settingsUpdate(patch));
			setSettings(next);
			dispatch({ type: "settings", settings: next });
			// updateSettings 已经返回完整快照，不必再发一次 settingsGet。
			await refreshDerived();
			if (message !== undefined) notice("info", message);
			return next;
		} catch (error) {
			notice("error", t("保存设置失败：{message}", { message: errorMessage(error) }));
			return undefined;
		}
	};

	// 设置页操作反馈统一落在内容区顶部；成功提示短暂停留，错误/警告保留到用户关闭或切页。
	const noticeTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
	useEffect(
		() => () => {
			if (noticeTimer.current !== undefined) clearTimeout(noticeTimer.current);
		},
		[],
	);
	const notice = (level: "info" | "warn" | "error", message: string): void => {
		setPageNotice({ level, message });
		if (noticeTimer.current !== undefined) clearTimeout(noticeTimer.current);
		if (level === "info") {
			noticeTimer.current = setTimeout(() => setPageNotice(undefined), 2_500);
		}
		if (level === "error") console.error(`[moros] ${message}`);
		else if (level === "warn") console.warn(`[moros] ${message}`);
	};

	const restoreArchivedSession = async (id: string): Promise<void> => {
		setArchiveActionId(id);
		setArchiveError(undefined);
		try {
			await call(window.moros.archivedSessionRestore(id));
			setArchiveReloadVersion((version) => version + 1);
		} catch (error) {
			setArchiveError(errorMessage(error));
		} finally {
			setArchiveActionId(undefined);
		}
	};

	const deleteArchivedSession = async (id: string, title: string, projectRoot: string): Promise<void> => {
		if (
			!(await confirm({
				title: t("永久删除已归档会话"),
				message: t(
					"永久删除「{title}」？\n工作区：{project}\n这会永久删除 Moros 会话记录，无法恢复。工作区文件不会被删除。",
					{
						title,
						project: projectRoot,
					},
				),
				confirmLabel: t("永久删除"),
				danger: true,
			}))
		) {
			return;
		}
		setArchiveActionId(id);
		setArchiveError(undefined);
		try {
			await call(window.moros.archivedSessionDelete(id));
			setArchiveReloadVersion((version) => version + 1);
		} catch (error) {
			setArchiveError(errorMessage(error));
		} finally {
			setArchiveActionId(undefined);
		}
	};

	const copyInstructionsDraft = async (draft: string): Promise<void> => {
		try {
			await navigator.clipboard.writeText(draft);
			setInstructionsNotice(t("草稿已复制到剪贴板。"));
		} catch (error) {
			setInstructionsError(t("无法复制草稿：{message}", { message: errorMessage(error) }));
		}
	};

	const activeLabel = useMemo(
		() =>
			NAV_GROUPS(t)
				.flatMap((group) => group.items)
				.find(([key]) => key === active)?.[1] ?? t("外观"),
		[active, t],
	);

	const renderContent = (): ReactNode => {
		if (loadError !== undefined && active !== "personalize" && active !== "archive") {
			return <div className="inline-notice notice-error">{loadError}</div>;
		}
		if (settings === undefined && active !== "personalize" && active !== "archive") {
			return <div className="settings-loading">{t("正在载入设置…")}</div>;
		}

		switch (active) {
			case "personalize":
				return (
					<PersonalizationPanel
						snapshot={userInstructions}
						draft={instructionDraft}
						loading={instructionsLoading}
						saving={instructionsSaving}
						readError={instructionsReadError}
						error={instructionsError}
						conflict={instructionsConflict}
						notice={instructionsNotice}
						hasDraft={instructionContentChanged(instructionDraft, instructionBaseRef.current ?? "")}
						onChange={(value) => {
							instructionDraftRef.current = value;
							setInstructionDraft(value);
							setInstructionsNotice(undefined);
						}}
						onSave={() => void saveUserInstructions()}
						onCancel={() => {
							if (userInstructions !== undefined && !userInstructions.oversized) {
								instructionBaseRef.current = userInstructions.content;
								instructionBaseRevisionRef.current = userInstructions.revision;
								instructionDraftRef.current = userInstructions.content;
								setInstructionDraft(userInstructions.content);
							}
							setInstructionsError(undefined);
							setInstructionsConflict(false);
							setInstructionsNotice(undefined);
						}}
						onCopyDraft={() => void copyInstructionsDraft(instructionDraft)}
						onReload={() => void loadUserInstructions()}
						onDiscardAndReload={() => void loadUserInstructions(true)}
					/>
				);
			case "archive":
				return (
					<ArchiveManagementPanel
						page={archivePage}
						loading={archiveLoading}
						initialLoading={archiveLoading && archivePage === undefined}
						error={archiveError}
						query={archiveQuery}
						projectRoot={archiveProject}
						actionId={archiveActionId}
						cursor={archiveCursor}
						taskRoot={state.app?.taskRoot ?? ""}
						platform={state.app?.platform ?? ("win32" as const)}
						onQueryChange={setArchiveQuery}
						onProjectChange={setArchiveProject}
						onRefresh={() => setArchiveReloadVersion((version) => version + 1)}
						onLoadMore={() => {
							const filters = archiveFiltersRef.current;
							void loadArchivedSessions(filters.filterKey, filters.query, filters.projectRoot, archiveCursor, true);
						}}
						onRestore={(id) => void restoreArchivedSession(id)}
						onDelete={(id, title, project) => void deleteArchivedSession(id, title, project)}
					/>
				);
			case "appearance":
				return <AppearanceSettings settings={settings!} onUpdate={update} resolvedTheme={state.resolvedTheme} />;
			case "providers":
				return (
					<ProvidersTab
						settings={settings!}
						onRefresh={refresh}
						onNotice={(level, message) => notice(level, message)}
					/>
				);
			case "general":
				return <GeneralSettings settings={settings!} onUpdate={update} />;
			case "extensions":
				return (
					<ExtensionsPanel
						summary={summary}
						skills={skills}
						mcp={mcp}
						mcpHealth={mcpHealth}
						mcpBlocked={mcpBlocked}
						onHealth={async () => {
							try {
								setMcpHealth(await call(window.moros.mcpHealth()));
							} catch (error) {
								notice("error", errorMessage(error));
							}
						}}
						onReconnect={async (name) => {
							try {
								notice("info", await call(window.moros.mcpReconnect(name)));
								setMcp(await call(window.moros.mcpStatus()));
							} catch (error) {
								notice("error", errorMessage(error));
							}
						}}
						onAdd={() => setMcpDialog({ detail: null })}
						onEdit={async (name) => {
							try {
								const detail = await call(window.moros.mcpServerDetail(name));
								if (detail === null || detail === undefined) {
									notice("error", t("找不到 MCP server：{name}", { name }));
									return;
								}
								setMcpDialog({ detail });
							} catch (error) {
								notice("error", errorMessage(error));
							}
						}}
						onDelete={async (name) => {
							if (
								!(await confirm({
									title: t("删除 MCP 服务器"),
									message: t("删除会从 config.toml 移除 {name} 并断开连接，不能撤销。", { name }),
									confirmLabel: t("删除"),
									danger: true,
								}))
							) {
								return;
							}
							try {
								await call(window.moros.mcpServerRemove(name));
								await refresh();
							} catch (error) {
								notice("error", errorMessage(error));
							}
						}}
						onReload={async () => {
							try {
								await call(window.moros.mcpReload());
								await refresh();
							} catch (error) {
								notice("error", errorMessage(error));
							}
						}}
						onSkillAdd={() => setSkillDialogOpen(true)}
						onSkillDelete={async (path) => {
							if (
								!(await confirm({
									title: t("删除技能"),
									message: t("删除会移除该技能的目录与 SKILL.md，不能撤销。"),
									confirmLabel: t("删除"),
									danger: true,
								}))
							) {
								return;
							}
							try {
								await call(window.moros.skillRemove(path));
								await refresh();
							} catch (error) {
								notice("error", errorMessage(error));
							}
						}}
						onSkillImport={async () => {
							try {
								const imported = await call(window.moros.skillImport());
								if (imported !== null && imported !== undefined) await refresh();
							} catch (error) {
								notice("error", errorMessage(error));
							}
						}}
						onSkillRefresh={async () => {
							await refresh();
						}}
					/>
				);
			default:
				return <ComingSoon label={activeLabel} />;
		}
	};

	return (
		<>
			<div className="settings-app">
				<div className="settings-app-body">
					<nav
						className={`settings-nav ${state.sidebarOpen ? "" : "is-collapsed"}`}
						aria-label={t("设置导航")}
						inert={!state.sidebarOpen}
						aria-hidden={!state.sidebarOpen}
					>
						<button className="settings-back" onClick={() => dispatch({ type: "page", page: "chat" })}>
							<ArrowLeftIcon size={15} />
							<span>{t("返回工作区")}</span>
						</button>
						<div className="settings-nav-scroll">
							{NAV_GROUPS(t).map((group) => (
								<div className="settings-nav-group" key={group.title}>
									<div className="settings-nav-group-title">{group.title}</div>
									{group.items.map(([key, label, Icon]) => (
										<button
											key={key}
											className={`settings-nav-item ${active === key ? "is-active" : ""}`}
											onClick={() => setActive(key)}
										>
											<Icon size={16} />
											<span>{label}</span>
										</button>
									))}
								</div>
							))}
						</div>
					</nav>
					{state.sidebarOpen ? <SidebarResizeHandle width={state.sidebarWidth} dispatch={dispatch} /> : null}
					<main className="settings-content" ref={settingsContentRef}>
						<div className={`settings-content-inner ${active === "providers" ? "is-wide" : ""}`}>
							{pageNotice !== undefined ? (
								<div
									className={`settings-notice inline-notice notice-${pageNotice.level === "error" ? "error" : pageNotice.level === "warn" ? "warn" : "ok"}`}
									role={pageNotice.level === "error" ? "alert" : "status"}
								>
									<span>{pageNotice.message}</span>
									<button
										type="button"
										className="icon-button icon-close"
										aria-label={t("关闭提示")}
										onClick={() => setPageNotice(undefined)}
									>
										<XIcon size={12} />
									</button>
								</div>
							) : null}
							{active !== "providers" ? <h1 className="settings-page-title">{activeLabel}</h1> : null}
							{renderContent()}
						</div>
					</main>
				</div>
			</div>
			{mcpDialog === undefined ? null : (
				<McpServerDialog
					open
					detail={mcpDialog.detail ?? undefined}
					onClose={() => setMcpDialog(undefined)}
					onSave={async (name, draft: McpServerDraftInput) => {
						await call(window.moros.mcpServerUpsert(name, draft));
						await refresh();
					}}
				/>
			)}
			{skillDialogOpen ? (
				<SkillDialog
					open
					onClose={() => setSkillDialogOpen(false)}
					onSave={async (draft: SkillDraftInput) => {
						await call(window.moros.skillUpsert(draft));
						await refresh();
					}}
				/>
			) : null}
		</>
	);
}

/** 数值步进器：可点击的 −/+ 按钮 + 可直接输入的文本框，替代原生 number 的难点箭头。 */
