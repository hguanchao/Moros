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
import { relativeTime } from "../utils/format.ts";
import { displaySessionTitle } from "../utils/labels.ts";
import { workspaceRootsMatch } from "../utils/workspace.ts";
import { useConfirm } from "../components/ConfirmDialog.tsx";
import { Dropdown } from "../components/Dropdown.tsx";
import { McpServerDialog } from "../components/McpServerDialog.tsx";
import { SidebarResizeHandle } from "../components/SidebarResizeHandle.tsx";
import { SkillDialog } from "../components/SkillDialog.tsx";
import {
	ArchiveIcon2,
	ArrowLeftIcon,
	CheckIcon,
	CopyIcon,
	FileTextIcon,
	FolderIcon,
	RefreshIcon,
	MinusIcon,
	MonitorIcon,
	MoonIcon,
	PaletteIcon,
	PlusIcon,
	PuzzleIcon,
	SearchIcon,
	MoreIcon,
	ServerIcon,
	SettingsIcon,
	SlidersHorizontalIcon,
	SparklesIcon,
	SunIcon,
	TrashIcon,
	UserCogIcon,
} from "../components/Icons.tsx";
import { ProvidersTab } from "./SettingsPage.tsx";
import { useApp } from "../store/state.tsx";
import { useT, t as tr, type Translate } from "../i18n/index.tsx";

function instructionContentChanged(left: string, right: string): boolean {
	return normalizeInstructionNewlines(left) !== normalizeInstructionNewlines(right);
}

function normalizeInstructionNewlines(content: string): string {
	return content.replace(/\r\n?/g, "\n");
}

function preserveInstructionNewlines(content: string, base: string): string {
	const newline = base.match(/\r\n|\r|\n/)?.[0] ?? "\n";
	return normalizeInstructionNewlines(content).replace(/\n/g, newline);
}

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

	// 切换设置标签时重置滚动，并让标题进入可见区；否则从长页面切到短页面会停在半空。
	useEffect(() => {
		settingsContentRef.current?.scrollTo({ top: 0 });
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

	const update = async (patch: SettingsPatch, _message?: string): Promise<SettingsSnapshot | undefined> => {
		try {
			const next = await call(window.moros.settingsUpdate(patch));
			setSettings(next);
			dispatch({ type: "settings", settings: next });
			// updateSettings 已经返回完整快照，不必再发一次 settingsGet。
			await refreshDerived();
			return next;
		} catch (error) {
			notice("error", t("保存设置失败：{message}", { message: errorMessage(error) }));
			return undefined;
		}
	};

	// 设置页操作反馈统一落在内容区顶部；错误同时保留 console 诊断。
	const notice = (level: "info" | "warn" | "error", message: string): void => {
		setPageNotice({ level, message });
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
					"永久删除「{title}」？\n项目：{project}\n这会永久删除 Moros 会话记录，无法恢复。项目文件不会被删除。",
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
					<nav className={`settings-nav ${state.sidebarOpen ? "" : "is-collapsed"}`} aria-label={t("设置导航")}>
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
										className="icon-button"
										aria-label={t("关闭提示")}
										onClick={() => setPageNotice(undefined)}
									>
										×
									</button>
								</div>
							) : null}
							{active !== "providers" ? <h1 className="settings-page-title">{activeLabel}</h1> : null}
							{renderContent()}
						</div>
					</main>
				</div>
			</div>
			<McpServerDialog
				open={mcpDialog !== undefined}
				detail={mcpDialog?.detail ?? undefined}
				onClose={() => setMcpDialog(undefined)}
				onSave={async (name, draft: McpServerDraftInput) => {
					await call(window.moros.mcpServerUpsert(name, draft));
					await refresh();
				}}
			/>
			<SkillDialog
				open={skillDialogOpen}
				onClose={() => setSkillDialogOpen(false)}
				onSave={async (draft: SkillDraftInput) => {
					await call(window.moros.skillUpsert(draft));
					await refresh();
				}}
			/>
		</>
	);
}

/** 数值步进器：可点击的 −/+ 按钮 + 可直接输入的文本框，替代原生 number 的难点箭头。 */
function NumberStepper({
	value,
	min,
	max,
	step: stepSize = 1,
	decimals = 0,
	percent = false,
	suffix,
	onChange,
}: {
	readonly value: number;
	readonly min: number;
	readonly max: number;
	readonly step?: number;
	readonly decimals?: number;
	/** 百分比模式：以 0–100 显示（后缀 %），写回时换算为 0–1 比例。 */
	readonly percent?: boolean;
	readonly suffix?: string;
	readonly onChange: (value: number) => void;
}): JSX.Element {
	const t = useT();
	// 显示值：百分比模式下把 0–1 比例放大 100 倍，其余模式直接显示。
	const toDisplay = (v: number): number => round(v * (percent ? 100 : 1));
	const round = (n: number): number => Number(n.toFixed(decimals));
	const [text, setText] = useState(String(toDisplay(value)));
	useEffect(() => setText(String(toDisplay(value))), [value]);

	const commit = (): void => {
		const parsed = Number(text);
		const displayMin = percent ? min * 100 : min;
		const displayMax = percent ? max * 100 : max;
		if (Number.isFinite(parsed) && parsed >= displayMin && parsed <= displayMax) {
			const displayValue = round(parsed);
			// 百分比模式下比例需保留小数（如 85% -> 0.85），用独立精度而非 decimals。
			const real = percent ? Number((displayValue / 100).toFixed(4)) : displayValue;
			setText(String(displayValue));
			if (real !== value) onChange(real);
		} else {
			setText(String(toDisplay(value)));
		}
	};

	const step = (direction: number): void => {
		const raw = Math.min(max, Math.max(min, value + direction * stepSize));
		const next = percent ? Number(raw.toFixed(4)) : round(raw);
		if (next !== value) onChange(next);
	};

	return (
		<span className="settings-stepper">
			<button
				type="button"
				aria-label={t("减小")}
				data-tooltip={t("减小")}
				disabled={value <= min}
				onClick={() => step(-1)}
			>
				<MinusIcon size={13} />
			</button>
			<input
				className="settings-stepper-input"
				type="text"
				inputMode={decimals > 0 || percent ? "decimal" : "numeric"}
				value={text}
				onChange={(event) => setText(event.target.value)}
				onBlur={commit}
				onKeyDown={(event) => {
					if (event.key === "Enter") commit();
				}}
			/>
			{percent ? (
				<span className="settings-stepper-suffix">%</span>
			) : suffix === undefined ? null : (
				<span className="settings-stepper-suffix">{suffix}</span>
			)}
			<button
				type="button"
				aria-label={t("增大")}
				data-tooltip={t("增大")}
				disabled={value >= max}
				onClick={() => step(1)}
			>
				<PlusIcon size={13} />
			</button>
		</span>
	);
}

/** 外观页：颜色主题、字号与代码区配色/排版，全部真实生效。 */
function AppearanceSettings({
	settings,
	onUpdate,
	resolvedTheme,
}: {
	readonly settings: SettingsSnapshot;
	readonly onUpdate: (patch: SettingsPatch, message?: string) => Promise<SettingsSnapshot | undefined>;
	readonly resolvedTheme: "light" | "dark";
}): JSX.Element {
	const t = useT();
	const ui = settings.config.ui;
	return (
		<>
			<SettingsSection title={t("外观与字体")} description={t("调整界面配色、文字大小与渲染缩放。")}>
				<SettingsCard>
					<SettingsRow
						label={t("颜色主题")}
						description={t("选择浅色、深色，或随系统外观自动切换。")}
						control={
							<Dropdown
								value={ui.theme}
								options={[
									{ value: "auto", label: t("系统"), icon: <MonitorIcon size={14} /> },
									{ value: "light", label: t("浅色"), icon: <SunIcon size={14} /> },
									{ value: "dark", label: t("深色"), icon: <MoonIcon size={14} /> },
								]}
								onChange={(theme) => {
									void onUpdate({ ui: { theme: theme as "auto" | "light" | "dark" } }, t("主题已更新"));
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("界面字号")}
						description={t("以像素为单位，仅缩放文字；图标与布局尺寸不变。")}
						control={
							<NumberStepper
								value={ui.fontSize}
								min={12}
								max={20}
								suffix="px"
								onChange={(parsed) => void onUpdate({ ui: { fontSize: parsed } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("工作步骤与视图")}
				description={t("控制对话流中工具调用细节、步骤折叠行为与代码工作视图。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("工作步骤展示")}
						description={t("选择希望看到多少工具调用细节。")}
						control={
							<Dropdown
								value={ui.workStepDetail}
								options={[
									{ value: "minimal", label: t("简洁") },
									{ value: "standard", label: t("标准") },
									{ value: "detailed", label: t("详细") },
									{ value: "full", label: t("全部细节") },
								]}
								onChange={(value) => {
									void onUpdate(
										{ ui: { workStepDetail: value as "minimal" | "standard" | "detailed" | "full" } },
										t("工作步骤展示已更新"),
									);
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("工作步骤收起时机")}
						description={t("选择何时自动收起工作步骤。")}
						control={
							<Dropdown
								value={ui.collapseTiming === "afterToolCall" ? "immediately" : ui.collapseTiming}
								options={[
									{ value: "never", label: t("不自动收起") },
									{ value: "immediately", label: t("工具完成后") },
									{ value: "afterAnswer", label: t("回答结束后") },
								]}
								onChange={(value) => {
									void onUpdate(
										{
											ui: {
												collapseTiming: value as "never" | "immediately" | "afterAnswer",
											},
										},
										t("收起时机已更新"),
									);
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("收起后显示的回复")}
						description={t("工作步骤收起后，保留哪些助手回复。")}
						control={
							<Dropdown
								value={ui.collapsedReplies === "key" ? "last" : ui.collapsedReplies}
								options={[
									{ value: "all", label: t("全部回复") },
									{ value: "last", label: t("仅最后一条") },
									{ value: "none", label: t("无") },
								]}
								onChange={(value) => {
									void onUpdate({ ui: { collapsedReplies: value as "all" | "last" | "none" } }, t("收起后回复已更新"));
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("显示代码工作视图")}
						description={t("开启后，在工作台显示轨迹与本轮代码差异入口，可切换 Agent 预设。")}
						control={
							<Toggle
								checked={ui.codeWorkspace}
								onChange={(checked) => {
									void onUpdate({ ui: { codeWorkspace: checked } }, t("代码工作视图已更新"));
								}}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection title={t("编辑器")} description={t("代码区的配色与排版，独立于界面字号设置。")}>
				<SettingsCard>
					<SettingsRow
						label={t("浅色代码主题")}
						description={t("浅色外观下代码与语法高亮采用的配色。")}
						control={
							<Dropdown
								value={ui.codeThemeLight}
								options={CODE_THEME_LIGHT_OPTIONS}
								onChange={(value) => {
									void onUpdate(
										{ ui: { codeThemeLight: value as "github-light" | "one-light" } },
										t("浅色代码主题已更新"),
									);
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("深色代码主题")}
						description={t("深色外观下代码与语法高亮采用的配色。")}
						control={
							<Dropdown
								value={ui.codeThemeDark}
								options={CODE_THEME_DARK_OPTIONS}
								onChange={(value) => {
									void onUpdate(
										{ ui: { codeThemeDark: value as "github-dark" | "one-dark" } },
										t("深色代码主题已更新"),
									);
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("显示行号")}
						description={t("在代码内容、文件预览与差异视图中显示行号。")}
						control={
							<Toggle
								checked={ui.codeLineNumbers}
								onChange={(checked) => {
									void onUpdate({ ui: { codeLineNumbers: checked } }, t("行号设置已更新"));
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("自动换行")}
						description={t("超出可视宽度的代码行自动折行；差异视图始终不换行以保留对齐。")}
						control={
							<Toggle
								checked={ui.codeWrap}
								onChange={(checked) => {
									void onUpdate({ ui: { codeWrap: checked } }, t("自动换行已更新"));
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("代码字号")}
						description={t("代码块、文件预览与差异视图的默认字号。")}
						control={
							<NumberStepper
								value={ui.codeFontSize}
								min={11}
								max={18}
								suffix="px"
								onChange={(parsed) => void onUpdate({ ui: { codeFontSize: parsed } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection title={t("主题预览")} description={t("并排预览浅色与深色代码主题，当前生效的主题会标注出来。")}>
				<div className="code-preview-grid">
					<CodePreview title={t("浅色预览")} themeId={ui.codeThemeLight} current={resolvedTheme === "light"} />
					<CodePreview title={t("深色预览")} themeId={ui.codeThemeDark} current={resolvedTheme === "dark"} />
				</div>
			</SettingsSection>
		</>
	);
}

const CODE_THEME_LIGHT_OPTIONS = [
	{ value: "github-light", label: "GitHub Light" },
	{ value: "one-light", label: "One Light" },
] as const;

const CODE_THEME_DARK_OPTIONS = [
	{ value: "github-dark", label: "GitHub Dark" },
	{ value: "one-dark", label: "One Dark" },
] as const;

const APPROVAL_OPTIONS = (
	t: Translate,
): ReadonlyArray<{ readonly value: "ask" | "auto" | "yolo"; readonly label: string }> => [
	{ value: "ask", label: t("每次询问") },
	{ value: "auto", label: t("自动（高危审查）") },
	{ value: "yolo", label: t("不逐条询问") },
];

const CLIENT_IDENTITY_OPTIONS = (
	t: Translate,
): ReadonlyArray<{
	readonly value: "default" | "codex" | "claude-code" | "cline" | "opencode" | "zcode";
	readonly label: string;
}> => [
	{ value: "default", label: t("保持默认") },
	{ value: "codex", label: "Codex" },
	{ value: "claude-code", label: "Claude Code" },
	{ value: "cline", label: "Cline" },
	{ value: "opencode", label: "OpenCode" },
	{ value: "zcode", label: "ZCode" },
];

const NOTIFY_OPTIONS = (
	t: Translate,
): ReadonlyArray<{ readonly value: "auto" | "bell" | "desktop" | "off"; readonly label: string }> => [
	{ value: "auto", label: t("自动") },
	{ value: "bell", label: t("提示音") },
	{ value: "desktop", label: t("桌面通知") },
	{ value: "off", label: t("关闭提醒") },
];

const PROXY_MODE_OPTIONS = (
	t: Translate,
): ReadonlyArray<{
	readonly value: "direct" | "system" | "manual";
	readonly label: string;
}> => [
	{ value: "direct", label: t("直接连接") },
	{ value: "system", label: t("跟随系统") },
	{ value: "manual", label: t("手动配置") },
];

/** 校验函数：返回 undefined 表示合法，否则返回面向用户的错误原因。 */
type FieldValidator = (value: string) => string | undefined;

function validateHttpProxy(value: string): string | undefined {
	if (!value.trim()) return undefined;
	try {
		const url = new URL(value);
		if (url.protocol !== "http:" && url.protocol !== "https:") return tr("仅支持 http / https");
	} catch {
		return tr("URL 格式不正确");
	}
	return undefined;
}

function validateShellPath(value: string): string | undefined {
	const trimmed = value.trim();
	if (trimmed.length === 0) return undefined;
	// 应为可执行文件路径：绝对路径或含路径分隔符；不允许包含空字节。
	if (trimmed.includes("\0")) return tr("路径不合法");
	if (!trimmed.includes("/") && !trimmed.includes("\\")) return tr("需为可执行文件的完整路径");
	return undefined;
}

/** 通用自动保存输入框：本地草稿 + 校验 + 防抖提交；非法值不保存并在失焦时回退。 */
function AutoSaveInput({
	value,
	validate,
	onCommit,
	placeholder,
}: {
	readonly value: string;
	readonly validate: FieldValidator;
	readonly onCommit: (value: string) => void;
	readonly placeholder?: string;
}): JSX.Element {
	const [draft, setDraft] = useState(value);
	const timer = useRef<number | undefined>(undefined);
	useEffect(() => setDraft(value), [value]);
	useEffect(() => () => window.clearTimeout(timer.current), []);
	const error = validate(draft);
	const onChange = (next: string): void => {
		setDraft(next);
		window.clearTimeout(timer.current);
		if (validate(next) !== undefined) return;
		timer.current = window.setTimeout(() => onCommit(next), 500);
	};
	return (
		<div className="validated-input">
			<input
				className={`text-input general-input ${error === undefined ? "" : "is-invalid"}`}
				value={draft}
				placeholder={placeholder}
				aria-invalid={error !== undefined}
				onChange={(event) => onChange(event.target.value)}
				onBlur={() => {
					window.clearTimeout(timer.current);
					if (validate(draft) === undefined) onCommit(draft);
					else setDraft(value);
				}}
			/>
			{error === undefined ? null : <span className="validated-input-error">{error}</span>}
		</div>
	);
}

/** 常规页：会话默认行为、运行环境与运行参数；均为用户日常可改的全局默认值。 */
function GeneralSettings({
	settings,
	onUpdate,
}: {
	readonly settings: SettingsSnapshot;
	readonly onUpdate: (patch: SettingsPatch, message?: string) => Promise<SettingsSnapshot | undefined>;
}): JSX.Element {
	const config = settings.config;
	const t = useT();
	const [diagnostics, setDiagnostics] = useState<string | undefined>(undefined);
	const [diagnosing, setDiagnosing] = useState(false);

	return (
		<>
			<SettingsSection title={t("语言")} description={t("选择界面显示语言；系统默认跟随操作系统。")}>
				<SettingsCard>
					<SettingsRow
						label={t("界面语言")}
						description={t("选择界面显示语言；系统默认跟随操作系统。")}
						control={
							<Dropdown
								value={config.ui.language}
								options={[
									{ value: "auto", label: t("系统默认") },
									{ value: "zh-CN", label: "简体中文" },
									{ value: "en", label: "English" },
								]}
								onChange={(value) => {
									void onUpdate({ ui: { language: value as "auto" | "zh-CN" | "en" } }, t("语言已更新"));
								}}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("默认行为")}
				description={t("新建会话时采用的审批、标题与通知默认值；修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("模型生成会话标题")}
						description={t("关闭时标题直接取首条用户输入的首行；开启后由后台模型调用生成，失败会回退到首行。")}
						control={
							<Toggle
								checked={config.ui.llmTitle === true}
								onChange={(checked) => void onUpdate({ ui: { llmTitle: checked } }, t("标题策略已更新"))}
							/>
						}
					/>
					<SettingsRow
						label={t("审批档位")}
						description={t(
							"工具调用前是否询问：每次询问、自动执行（高危交由审查模型）、不逐条询问（仍保留危险命令拦截与路径沙箱）。",
						)}
						control={
							<Dropdown
								value={config.approval}
								options={APPROVAL_OPTIONS(t).map((option) => ({ value: option.value, label: option.label }))}
								onChange={(value) => void onUpdate({ approval: value as SettingsPatch["approval"] })}
							/>
						}
					/>
					<SettingsRow
						label={t("客户端标识")}
						description={t("调用模型时呈现的 UA；保持默认则不修改供应商 headers，仅用 Moros 默认 UA。")}
						control={
							<Dropdown
								value={config.clientIdentity}
								options={CLIENT_IDENTITY_OPTIONS(t).map((option) => ({ value: option.value, label: option.label }))}
								onChange={(value) => void onUpdate({ clientIdentity: value as SettingsPatch["clientIdentity"] })}
							/>
						}
					/>
					<SettingsRow
						label={t("通知方式")}
						description={t("任务结束时的提醒方式；自动按系统能力选择。")}
						control={
							<Dropdown
								value={config.ui.notify}
								options={NOTIFY_OPTIONS(t).map((option) => ({ value: option.value, label: option.label }))}
								onChange={(value) =>
									void onUpdate({
										ui: { notify: value as "auto" | "bell" | "desktop" | "off" },
									})
								}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("运行环境")}
				description={t("Shell 与网络代理；修改代理后需重启应用生效，修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("终端 Shell")}
						description={t("留空使用系统默认 Shell。")}
						control={
							<AutoSaveInput
								value={config.shellPath ?? ""}
								validate={validateShellPath}
								onCommit={(value) => void onUpdate({ shellPath: value.trim().length === 0 ? null : value.trim() })}
								placeholder={t("留空使用系统默认")}
							/>
						}
					/>
					<SettingsRow
						label={t("网络代理")}
						description={t("直接连接不使用代理；跟随系统读取 HTTPS_PROXY 环境变量；手动配置使用下方地址。")}
						control={
							<Dropdown
								value={config.proxyMode}
								options={PROXY_MODE_OPTIONS(t)}
								onChange={(value) => {
									// 切离手动模式时清掉旧地址，避免残留配置在未来的手动切换中被误用。
									void onUpdate(
										value === "manual"
											? { proxyMode: "manual" }
											: { proxyMode: value as "system" | "direct", httpProxy: null },
										t("网络代理已更新"),
									);
								}}
							/>
						}
					/>
					{config.proxyMode === "manual" ? (
						<SettingsRow
							label={t("代理地址")}
							description={t("例如 http://127.0.0.1:7890；留空会静默改为直连，请填写地址或切换模式。")}
							control={
								<AutoSaveInput
									value={config.httpProxy ?? ""}
									validate={validateHttpProxy}
									onCommit={(value) => void onUpdate({ httpProxy: value.trim().length === 0 ? null : value.trim() })}
									placeholder="http://127.0.0.1:7890"
								/>
							}
						/>
					) : null}
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("运行限制")}
				description={t("单回合步数上限、工具输出落盘阈值与流式空闲超时（秒）；0 的含义见各项说明。修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("最大步数")}
						description={t("单回合最多执行的步数；0 为不限制。")}
						control={
							<NumberStepper
								value={config.limits.maxTurns}
								min={0}
								max={1000}
								onChange={(value) => void onUpdate({ limits: { maxTurns: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("输出落盘阈值")}
						description={t("工具输出超过该字节数时写入文件而非内联；0 为不落盘，默认 32 KB。")}
						control={
							<NumberStepper
								value={config.limits.spillThreshold}
								min={0}
								max={100_000_000}
								step={1024}
								onChange={(value) => void onUpdate({ limits: { spillThreshold: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("流式空闲超时（秒）")}
						description={t("流式响应无增量的等待上限；0 为使用默认。")}
						control={
							<NumberStepper
								value={config.limits.streamIdleTimeoutSec}
								min={0}
								max={3600}
								onChange={(value) => void onUpdate({ limits: { streamIdleTimeoutSec: value } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("重试策略")}
				description={t("模型请求失败时的重试次数与最大退避间隔；修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("最大重试次数")}
						description={t("单次请求失败后的重试上限。")}
						control={
							<NumberStepper
								value={config.retry.maxRetries}
								min={0}
								max={10}
								onChange={(value) => void onUpdate({ retry: { maxRetries: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("最大退避（毫秒）")}
						description={t("重试间隔的上限。")}
						control={
							<NumberStepper
								value={config.retry.maxDelayMs}
								min={0}
								max={600_000}
								step={1000}
								onChange={(value) => void onUpdate({ retry: { maxDelayMs: value } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("上下文压缩")}
				description={t("上下文占用达到阈值时自动压缩；保留最近比例用于避免丢失近期信息。修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("压缩阈值")}
						description={t("上下文占用达到该百分比时自动压缩，如 80%。")}
						control={
							<NumberStepper
								value={config.compaction.compactAt}
								min={0}
								max={1}
								step={0.05}
								percent
								onChange={(value) => void onUpdate({ compaction: { compactAt: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("保留最近比例")}
						description={t("压缩时保留的最近上下文百分比。")}
						control={
							<NumberStepper
								value={config.compaction.keepRecent}
								min={0}
								max={1}
								step={0.05}
								percent
								onChange={(value) => void onUpdate({ compaction: { keepRecent: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("摘要超时（秒）")}
						description={t("压缩摘要的模型调用时限；0 为使用默认。")}
						control={
							<NumberStepper
								value={config.compaction.summaryTimeoutSec}
								min={0}
								max={600}
								onChange={(value) => void onUpdate({ compaction: { summaryTimeoutSec: value } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection title={t("运行诊断")} description={t("检查配置、供应商、MCP 与本机工具探测；不启动 MCP 进程。")}>
				<SettingsCard>
					<SettingsRow
						label={t("环境诊断")}
						description={t("运行与终端 moros doctor 相同的检查，结果显示在下方。")}
						control={
							<button
								className="secondary-button"
								disabled={diagnosing}
								onClick={() => {
									setDiagnosing(true);
									void call(window.moros.doctor())
										.then((report) => {
											const lines = [
												t("Node {version} · 配置{state}", {
													version: report.nodeVersion,
													state: report.configLoaded ? t("已加载") : t("未加载"),
												}),
												...report.providers.map((provider) =>
													t("供应商 {name}: {state} · {count} 个模型", {
														name: provider.name,
														state: provider.available ? t("可用") : t("不可用"),
														count: provider.modelCount,
													}),
												),
												...report.mcpServers.map(
													(server) => `MCP ${server.name}: ${server.type} · ${server.enabled ? t("启用") : t("禁用")}`,
												),
												...report.errors.map((error) => t("错误: {message}", { message: error })),
											];
											setDiagnostics(lines.join("\n"));
										})
										.catch((error: unknown) => setDiagnostics(errorMessage(error)))
										.finally(() => setDiagnosing(false));
								}}
							>
								{diagnosing ? t("检查中…") : t("开始检查")}
							</button>
						}
					/>
					{diagnostics === undefined ? null : <pre className="diagnostics-view">{diagnostics}</pre>}
				</SettingsCard>
			</SettingsSection>
		</>
	);
}

type ExtensionTab = "plugins" | "skills" | "mcp";

/**
 * 扩展面板：把插件、Skills 与 MCP 三类 Agent 能力集中管理。
 * 插件后端机制尚未落地，保留占位空态；Skills 与 MCP 直接消费已就绪的 IPC。
 */
function ExtensionsPanel({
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

/** Skills：按来源分组，用户技能可添加/导入/删除，项目与共享目录技能只读。 */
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
					{addMenuOpen ? (
						<div className="ext-add-dropdown">
							<button
								type="button"
								onClick={() => {
									setAddMenuOpen(false);
									onAdd();
								}}
							>
								<FileTextIcon size={14} />
								{t("创建技能")}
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
							<div className="ext-group-title">{t("项目与共享技能（只读）")}</div>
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

function PersonalizationPanel({
	snapshot,
	draft,
	loading,
	saving,
	readError,
	error,
	conflict,
	notice,
	hasDraft,
	onChange,
	onSave,
	onCancel,
	onCopyDraft,
	onReload,
	onDiscardAndReload,
}: {
	readonly snapshot: UserInstructionsSnapshot | undefined;
	readonly draft: string;
	readonly loading: boolean;
	readonly saving: boolean;
	readonly readError: boolean;
	readonly error: string | undefined;
	readonly conflict: boolean;
	readonly notice: string | undefined;
	readonly hasDraft: boolean;
	readonly onChange: (value: string) => void;
	readonly onSave: () => void;
	readonly onCancel: () => void;
	readonly onCopyDraft: () => void;
	readonly onReload: () => void;
	readonly onDiscardAndReload: () => void;
}): JSX.Element {
	const t = useT();
	const maxBytes = snapshot?.maxBytes ?? 0;
	const bytes = new TextEncoder().encode(draft).byteLength;
	const changed = snapshot !== undefined && !snapshot.oversized && instructionContentChanged(draft, snapshot.content);
	const canEdit = snapshot !== undefined && !snapshot.oversized && !readError;
	return (
		<SettingsSection
			title={t("用户级指令")}
			description={t("这些规则会用于本机之后开始的所有回合。项目级 AGENTS.md 仍受工作区信任设置控制。")}
		>
			{loading && snapshot === undefined ? <div className="settings-loading">{t("正在载入个性化指令…")}</div> : null}
			{snapshot?.oversized ? (
				<div className="inline-notice notice-warn personalize-state">
					<span>
						{t("当前文件超过 {bytes} 字节上限，内容未载入且无法保存。请在外部编辑器缩减后重新载入。", {
							bytes: maxBytes.toLocaleString(),
						})}
					</span>
					<button className="ghost-button small" disabled={loading} onClick={onReload}>
						{t("重新载入")}
					</button>
				</div>
			) : null}
			{readError ? (
				<div className="inline-notice notice-error personalize-state">
					<span>{t("未能读取当前指令文件。已有草稿已保留；可重试读取后再编辑或保存。")}</span>
					<button className="ghost-button small" disabled={loading} onClick={onReload}>
						{loading ? t("正在重试…") : t("重试读取")}
					</button>
				</div>
			) : null}
			<label className="personalize-editor-label" htmlFor="user-instructions-editor">
				AGENTS.md
			</label>
			<textarea
				id="user-instructions-editor"
				className="personalize-editor"
				value={draft}
				disabled={!canEdit || loading || saving}
				spellCheck={false}
				aria-label={t("用户级个性化指令")}
				onChange={(event) => onChange(event.target.value)}
			/>
			<div className="personalize-meta">
				<span className={maxBytes > 0 && bytes > maxBytes ? "is-over-limit" : ""}>
					{t("{used} / {max} 字节", { used: bytes.toLocaleString(), max: maxBytes.toLocaleString() })}
				</span>
				<span className="text-help">{t("保存不会改变审批模式或工作区信任。")}</span>
			</div>
			{error === undefined ? null : (
				<div className="inline-notice notice-error personalize-state">
					<span>{error}</span>
					{conflict ? (
						<div className="personalize-conflict-actions">
							<button className="ghost-button small" onClick={onCopyDraft}>
								<CopyIcon size={13} />
								{t("复制草稿")}
							</button>
							<button className="ghost-button small" disabled={loading || !hasDraft} onClick={onDiscardAndReload}>
								{t("丢弃草稿并重新载入")}
							</button>
						</div>
					) : null}
				</div>
			)}
			{notice === undefined ? null : <div className="inline-notice notice-ok">{notice}</div>}
			<div className="personalize-actions">
				<button className="ghost-button" disabled={!changed || saving || loading} onClick={onCancel}>
					{t("取消更改")}
				</button>
				<button
					className="primary-button"
					disabled={!changed || saving || loading || !canEdit || maxBytes === 0 || bytes > maxBytes}
					onClick={onSave}
				>
					<CheckIcon size={14} />
					{saving ? t("正在保存…") : t("保存指令")}
				</button>
			</div>
		</SettingsSection>
	);
}

function ArchiveManagementPanel({
	page,
	loading,
	initialLoading,
	error,
	query,
	projectRoot,
	actionId,
	cursor,
	taskRoot,
	platform,
	onQueryChange,
	onProjectChange,
	onRefresh,
	onLoadMore,
	onRestore,
	onDelete,
}: {
	readonly page: ArchivedSessionPage | undefined;
	readonly loading: boolean;
	readonly initialLoading: boolean;
	readonly error: string | undefined;
	readonly query: string;
	readonly projectRoot: string;
	readonly actionId: string | undefined;
	readonly cursor: number | undefined;
	readonly taskRoot: string;
	readonly platform: NodeJS.Platform;
	readonly onQueryChange: (query: string) => void;
	readonly onProjectChange: (root: string) => void;
	readonly onRefresh: () => void;
	readonly onLoadMore: () => void;
	readonly onRestore: (id: string) => void;
	readonly onDelete: (id: string, title: string, projectRoot: string) => void;
}): JSX.Element {
	const t = useT();
	const projectName = (root: string): string =>
		workspaceRootsMatch(root, taskRoot, platform) ? t("任务") : root.replaceAll("\\", "/").split("/").at(-1) || root;
	const projectNameCounts = new Map<string, number>();
	const [openMenuId, setOpenMenuId] = useState<string | undefined>(undefined);
	const menuRootRef = useRef<HTMLDivElement>(null);
	useEffect(() => {
		if (openMenuId === undefined) return;
		const closeMenu = (): void => setOpenMenuId(undefined);
		const onPointerDown = (event: PointerEvent): void => {
			if (menuRootRef.current !== null && !menuRootRef.current.contains(event.target as Node)) closeMenu();
		};
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") closeMenu();
		};
		document.addEventListener("pointerdown", onPointerDown);
		document.addEventListener("keydown", onKeyDown);
		return () => {
			document.removeEventListener("pointerdown", onPointerDown);
			document.removeEventListener("keydown", onKeyDown);
		};
	}, [openMenuId]);
	for (const root of page?.projects ?? []) {
		const name = projectName(root);
		projectNameCounts.set(name, (projectNameCounts.get(name) ?? 0) + 1);
	}
	const projectLabel = (root: string): string => {
		const name = projectName(root);
		return (projectNameCounts.get(name) ?? 0) > 1 ? `${name} · ${root}` : name;
	};
	return (
		<SettingsSection
			title={t("已归档会话")}
			description={t("跨项目查看 Moros 本机保存的归档会话。恢复会保留原会话与历史。")}
		>
			<div className="archive-toolbar">
				<label className="search-box">
					<SearchIcon size={14} />
					<input value={query} placeholder={t("搜索标题")} onChange={(event) => onQueryChange(event.target.value)} />
				</label>
				<Dropdown
					className="archive-project-select"
					value={projectRoot}
					options={[
						{ value: "", label: t("所有项目") },
						...(page?.projects.map((root) => ({ value: root, label: projectLabel(root) })) ?? []),
					]}
					onChange={onProjectChange}
				/>
				<button className="ghost-button small" disabled={loading} onClick={onRefresh}>
					<RefreshIcon size={13} />
					{t("刷新")}
				</button>
			</div>
			{initialLoading ? <div className="settings-loading">{t("正在载入归档会话…")}</div> : null}
			{error === undefined ? null : (
				<div className="inline-notice notice-error archive-error" role="alert">
					<span>{error}</span>
					{!loading ? (
						<button className="ghost-button small" onClick={onRefresh}>
							{t("重试")}
						</button>
					) : null}
				</div>
			)}
			{!loading && error === undefined && page?.items.length === 0 ? (
				<div className="settings-empty-hint">
					{page.projects.length === 0 ? t("还没有归档会话。") : t("没有符合当前搜索和项目筛选的归档会话。")}
				</div>
			) : null}
			{page !== undefined && page.items.length > 0 ? (
				<div className="archive-list">
					{page.items.map((meta) => (
						<div className="archive-row" key={meta.id}>
							<span className="archive-row-main">
								<strong title={displaySessionTitle(meta.title)}>{displaySessionTitle(meta.title)}</strong>
								<small title={meta.projectRoot}>
									{projectLabel(meta.projectRoot)} · {relativeTime(meta.updatedAt)} · {meta.id}
								</small>
							</span>
							<button
								type="button"
								className="primary-button small"
								disabled={actionId !== undefined}
								onClick={() => onRestore(meta.id)}
							>
								{t("恢复")}
							</button>
							<div className="archive-row-menu" ref={openMenuId === meta.id ? menuRootRef : undefined}>
								<button
									type="button"
									className="ghost-button small archive-more-trigger"
									aria-label={t("会话操作")}
									aria-haspopup="menu"
									aria-expanded={openMenuId === meta.id}
									disabled={actionId !== undefined}
									onClick={() => setOpenMenuId((current) => (current === meta.id ? undefined : meta.id))}
								>
									<MoreIcon size={15} />
								</button>
								{openMenuId === meta.id ? (
									<div className="archive-row-dropdown" role="menu">
										<button
											type="button"
											role="menuitem"
											className="archive-row-delete"
											disabled={actionId !== undefined}
											onClick={() => {
												setOpenMenuId(undefined);
												onDelete(meta.id, displaySessionTitle(meta.title), meta.projectRoot);
											}}
										>
											<TrashIcon size={14} />
											{t("永久删除")}
										</button>
									</div>
								) : null}
							</div>
						</div>
					))}
				</div>
			) : null}
			{cursor !== undefined && page !== undefined && page.items.length > 0 ? (
				<button className="load-older" disabled={loading} onClick={onLoadMore}>
					{t("加载更多")}
				</button>
			) : null}
		</SettingsSection>
	);
}

function ComingSoon({ label }: { readonly label: string }): JSX.Element {
	const t = useT();
	return (
		<div className="settings-coming-soon">
			<div className="settings-coming-soon-icon">
				<SettingsIcon size={22} />
			</div>
			<h2>{label}</h2>
			<p>{t("该分组的设置项即将推出。当前版本可先使用外观、模型、供应商与归档管理等分组。")}</p>
		</div>
	);
}

function SettingsSection({
	title,
	description,
	children,
}: {
	readonly title: string;
	readonly description: string;
	readonly children: ReactNode;
}): JSX.Element {
	return (
		<section className="settings-section-block">
			<h2 className="settings-section-heading">{title}</h2>
			<p className="settings-section-desc">{description}</p>
			{children}
		</section>
	);
}

function SettingsCard({ children }: { readonly children: ReactNode }): JSX.Element {
	return <div className="settings-card">{children}</div>;
}

function SettingsRow({
	label,
	description,
	control,
}: {
	readonly label: string;
	readonly description: string;
	readonly control: ReactNode;
}): JSX.Element {
	const descRef = useRef<HTMLDivElement>(null);
	const [overflowing, setOverflowing] = useState(false);

	// 说明文字单行省略，只有真正被截断时才挂气泡，避免悬停出现与正文重复的提示。
	useEffect(() => {
		const element = descRef.current;
		if (element === null) return;
		const measure = (): void => setOverflowing(element.scrollWidth > element.clientWidth + 1);
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		return () => observer.disconnect();
	}, [description]);

	return (
		<div className="settings-row">
			<div className="settings-row-text">
				<div className="settings-row-label">{label}</div>
				<div
					ref={descRef}
					className="settings-row-desc"
					data-tooltip={overflowing ? description : undefined}
					data-tooltip-tone={overflowing ? "help" : undefined}
				>
					{description}
				</div>
			</div>
			<div className="settings-row-control">{control}</div>
		</div>
	);
}

function Toggle({
	checked,
	disabled,
	onChange,
}: {
	readonly checked: boolean;
	readonly disabled?: boolean;
	/** 提供时开关可点击；缺省时保持只读展示（编辑器预览等占位项使用）。 */
	readonly onChange?: (checked: boolean) => void;
}): JSX.Element {
	const readOnly = disabled === true || onChange === undefined;
	return (
		<button
			type="button"
			role="switch"
			aria-checked={checked}
			disabled={readOnly}
			className={`settings-toggle ${checked ? "is-on" : ""} ${readOnly ? "is-disabled" : ""}`}
			onClick={() => {
				if (!readOnly) onChange(!checked);
			}}
		>
			<span className="settings-toggle-knob" />
		</button>
	);
}

const CODE_THEME_LABELS: Readonly<Record<string, string>> = {
	"github-light": "GitHub Light",
	"one-light": "One Light",
	"github-dark": "GitHub Dark",
	"one-dark": "One Dark",
};

function CodePreview({
	title,
	themeId,
	current,
}: {
	readonly title: string;
	readonly themeId: string;
	readonly current: boolean;
}): JSX.Element {
	const t = useT();
	return (
		<div className={`code-preview ${current ? "is-current" : ""}`}>
			<div className="code-preview-head">
				<div>
					<div className="code-preview-title">{title}</div>
					<div className="code-preview-theme">{CODE_THEME_LABELS[themeId] ?? themeId}</div>
				</div>
				<span className={`code-preview-badge ${current ? "is-current" : ""}`}>
					{current ? t("当前生效") : t("备选")}
				</span>
			</div>
			<pre className="code-preview-code" data-code-theme={themeId}>
				<code>
					<span className="tok-key">const</span> themePreview: <span className="tok-type">ThemeConfig</span> = {"{"}
					{"\n"} surfaces: <span className="tok-string">"sidebar"</span>,{"\n"} accent:{" "}
					<span className="tok-string">"#3390FF"</span>,{"\n"} contrast: <span className="tok-number">45</span>,{"\n"}
					{"}"};
				</code>
			</pre>
		</div>
	);
}
