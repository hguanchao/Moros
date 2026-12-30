import {
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useState,
	type ClipboardEvent as ReactClipboardEvent,
	type DragEvent,
	type JSX,
	type KeyboardEvent,
} from "react";

import type { SettingsPatch } from "@moros/core";

import type { PreparedImage, SessionView } from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { currentNavigationEpoch, useDesktopActions } from "../hooks/actions.ts";
import { useMenuPresence } from "../hooks/use-menu-presence.ts";
import { ProjectPicker } from "./ProjectPicker.tsx";
import {
	ArrowUpIcon,
	ChevronRightIcon,
	FolderIcon,
	FolderOpenIcon,
	PlugIcon,
	PlusIcon,
	SparklesIcon,
	StopIcon,
	TerminalIcon,
	UploadIcon,
	XIcon,
} from "./Icons.tsx";
import { WorkspaceFileMenu } from "./WorkspaceFileMenu.tsx";
import { canEditUserMessages, useApp } from "../store/state.tsx";
import type { DraftCommand, DraftMention, DraftQuote } from "../store/draft.ts";
import { availableModel, clampEffortToModel, configuredModel } from "../utils/model.ts";
import { workspaceTarget, workspaceTargetsMatch } from "../utils/workspace.ts";
import {
	buildModelInput,
	MAX_FILE_INLINE_BYTES,
	MAX_TOTAL_INLINE_BYTES,
	truncateToBudget,
	type InlineFile,
} from "../utils/model-input.ts";
import { ComposerEditor, type ComposerEditorHandle } from "./editor/ComposerEditor.tsx";
import { QueuePanel } from "./QueuePanel.tsx";
import type { ChipData } from "./editor/ChipNode.tsx";
import {
	filterCommands,
	filterConnectors,
	filterFiles,
	filterSkills,
	findAtToken,
	findSkillToken,
	findSlashToken,
	type TriggerToken,
} from "../utils/inline-completion.ts";
import { DESKTOP_COMMANDS } from "../utils/command-list.ts";
import { runDesktopCommand, splitCommand, type CommandHandlers } from "../utils/command-runner.ts";
import { InlineCompletion, type CompletionOption, type CompletionTrigger } from "./InlineCompletion.tsx";
import { useT, t as tr } from "../i18n/index.tsx";
import { ApprovalPicker, ModelEffortPicker, YoloConfirmModal } from "./ComposerPickers.tsx";

const MAX_IMAGE_BYTES = 8 * 1024 * 1024;

/** 绝对路径判定：盘符或根斜杠开头（工作区相对路径不会命中）。 */
function isExternalPath(value: string): boolean {
	return /^([A-Za-z]:[\\/]|\/)/.test(value);
}

/** MCP 连接状态的标签；连接器没有 detail 时作为说明文字。 */
function mcpStatusLabel(status: "connecting" | "connected" | "unreachable" | "disabled"): string {
	switch (status) {
		case "connected":
			return tr("已连接");
		case "connecting":
			return tr("连接中");
		case "unreachable":
			return tr("未连接");
		case "disabled":
			return tr("已禁用");
	}
}

/** 行内补全的当前状态（同时写入 state 与 ref，见 completionRef）。 */
interface CompletionState {
	readonly trigger: CompletionTrigger;
	readonly token: TriggerToken;
	readonly options: readonly CompletionOption[];
	readonly activeIndex: number;
	readonly rect: { left: number; bottom: number; top: number };
}

/** 输入框与首发/运行控制；信任页由 ChatPage 负责，新任务首次有效发送才创建会话。 */
export function Composer(): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const actions = useDesktopActions();
	const current = state.current;
	const project = state.project;
	const { text, images, quotes, mentions, commands, chipsFirst } = state.draft;
	const { draftGeneration, isSending, messageEdit } = state;
	const editingMessage = messageEdit !== undefined;
	const editDescription =
		messageEdit === undefined
			? undefined
			: messageEdit.loading
				? t("图片加载中…")
				: t("重发会移除后续对话，文件改动和外部操作不会撤销。");
	const [dragging, setDragging] = useState(false);
	const [attachMenu, setAttachMenu] = useState(false);
	const { mounted: attachMounted, closing: attachClosing } = useMenuPresence(attachMenu);
	/** 工作区文件浏览面板与「本地文件」「连接器」二级选择的展开状态；本地文件悬停由 CSS 负责。 */
	const [localMenuOpen, setLocalMenuOpen] = useState(false);
	const [attachPanelOpen, setAttachPanelOpen] = useState(false);
	const [connectorMenuOpen, setConnectorMenuOpen] = useState(false);
	const [connectorItems, setConnectorItems] = useState<
		readonly { readonly name: string; readonly description: string }[] | undefined
	>(undefined);
	const [skillMenuOpen, setSkillMenuOpen] = useState(false);
	const [skillItems, setSkillItems] = useState<
		readonly { readonly name: string; readonly description: string }[] | undefined
	>(undefined);
	const [commandMenuOpen, setCommandMenuOpen] = useState(false);
	const skillLoadPending = useRef(false);
	const connectorLoadPending = useRef(false);
	const [yoloConfirmOpen, setYoloConfirmOpen] = useState(false);
	const [submitError, setSubmitError] = useState<string | undefined>(undefined);
	const editorRef = useRef<ComposerEditorHandle | null>(null);
	const isSubmitting = useRef(false);
	const pendingSessionSetting = useRef<Promise<boolean> | undefined>(undefined);
	/** 草稿期默认写回串行执行，避免快速切换时旧快照覆盖新快照。 */
	const pendingDefaults = useRef<Promise<void>>(Promise.resolve());
	// 编辑器 draft：正文 + chip（编辑器是 chip 真相，回写 draft.quotes/mentions/commands）。
	const editorDraft = useMemo(
		() => ({
			text,
			quotes: quotes.map((q) => ({ id: q.id, kind: "quote" as const, value: q.text, label: q.display })),
			mentions: mentions.map((m) => ({ id: m.id, kind: m.kind, value: m.value, label: m.display })),
			commands: commands.map((c) => ({ id: c.id, kind: "command" as const, value: c.value, label: c.display })),
			chipsFirst: chipsFirst === true,
		}),
		[text, quotes, mentions, commands, chipsFirst],
	);
	const handleEditorChange = useCallback(
		(next: {
			text: string;
			quotes: readonly ChipData[];
			mentions: readonly ChipData[];
			commands: readonly ChipData[];
		}): void => {
			const nextQuotes: DraftQuote[] = next.quotes.map((c) => ({
				id: c.id,
				text: c.value,
				display: c.label,
			}));
			const nextMentions: DraftMention[] = next.mentions.map((c) => ({
				id: c.id,
				kind: c.kind === "skill" ? "skill" : c.kind === "mcp" ? "mcp" : c.kind === "directory" ? "directory" : "file",
				value: c.value,
				display: c.label,
			}));
			const nextCommands: DraftCommand[] = next.commands.map((c) => ({
				id: c.id,
				value: c.value,
				display: c.label,
			}));
			dispatch({
				type: "draft-sync",
				generation: draftGeneration,
				text: next.text,
				quotes: nextQuotes,
				mentions: nextMentions,
				commands: nextCommands,
			});
		},
		[dispatch, draftGeneration],
	);
	// 行内补全状态；Esc 关闭后记住 dismissed，输入变化才重置。
	const [completion, setCompletion] = useState<CompletionState | undefined>(undefined);
	// 键盘事件（捕获阶段）与异步补全计算之间可能有竞态：state 更新尚未渲染时 Enter
	// 读到旧值会误走发送。用 ref 镜像最新值，keydown 一律读 ref，保证与浮层一致。
	const completionRef = useRef<CompletionState | undefined>(undefined);
	const setCompletionSafe = useCallback((next: CompletionState | undefined): void => {
		completionRef.current = next;
		setCompletion(next);
	}, []);
	const completionDismissed = useRef(false);
	/** @ 文件数据源缓存（绑定工作区键，切换工作区或会话后失效）。 */
	const fileListCache = useRef<{ readonly key: string; readonly files: readonly string[] } | undefined>(undefined);
	const fileListKey =
		current !== undefined
			? (current.meta.workspaceRoot ?? current.meta.projectRoot ?? "")
			: (state.draft.project?.root ?? "");
	const platform = state.app?.platform ?? "win32";
	const isDraftPrepared =
		state.draftWorkspace !== undefined &&
		workspaceTargetsMatch(state.draftWorkspace, workspaceTarget(state.draft.project), platform);
	const trustBlocked =
		(current !== undefined || isDraftPrepared) && project?.trust.required === true && project.trust.decision === null;
	const readOnly = current?.readOnly === true;
	const running =
		current?.running === true || (current !== undefined && state.runStates[current.meta.id] === "running");
	// 回合挂起在审批断点上也必须能停止：此时合并按钮切到停止态，作为「放弃等待」的出口
	const awaitingApproval = current !== undefined && state.approvals.some((card) => card.sessionId === current.meta.id);
	const stoppable = running || awaitingApproval;
	const disabled =
		!state.ready ||
		state.isNavigating ||
		readOnly ||
		trustBlocked ||
		(editingMessage && (messageEdit.loading || isSending));
	const hasMessage = text.trim().length > 0 || images.length > 0 || quotes.length > 0 || mentions.length > 0;
	const queued = state.queue[current?.meta.id ?? ""] ?? [];
	// 草稿默认值用「草稿目标工作区的生效配置」（含 project.toml 且经过信任门控）；
	// 尚未取回时回退全局设置。切换目标工作区后由下方 effect 重新拉取。
	const draftConfig = state.draftConfig;
	const projectDefaultModel =
		draftConfig?.provider !== undefined && draftConfig.model !== undefined
			? availableModel(state.models, { provider: draftConfig.provider, model: draftConfig.model })
			: undefined;
	const model =
		current === undefined
			? (availableModel(state.models, state.draft.model) ??
				projectDefaultModel ??
				configuredModel(state.models, state.settings))
			: availableModel(state.models, current.model);
	// 真正发给模型的消息必须已选定模型；纯命令（无正文/附件/引用）不经过模型，不受此限。
	const modelReady = !hasMessage || model !== undefined;
	const canSend =
		!disabled &&
		!isSending &&
		(hasMessage || commands.length > 0) &&
		modelReady &&
		(!editingMessage || !hasMessage || canEditUserMessages(state));
	const effort =
		current?.effort ??
		state.draft.effort ??
		draftConfig?.reasoningEffort ??
		state.settings?.config.reasoningEffort ??
		"off";
	const approval =
		current?.approval ?? state.draft.approval ?? draftConfig?.approval ?? state.settings?.config.approval ?? "ask";
	const plan = current?.plan ?? state.draft.plan;

	useEffect(() => {
		if (!disabled) editorRef.current?.focus();
	}, [current?.meta.id, state.draftGeneration, disabled]);

	// 草稿目标变化时读取该工作区的生效默认配置；只读 IPC，不切换工作区。
	const draftProject = state.draft.project;
	useEffect(() => {
		if (current !== undefined) return;
		let cancelled = false;
		void call(window.moros.workspaceDefaults(workspaceTarget(draftProject)))
			.then((config) => {
				if (!cancelled) dispatch({ type: "draft-config", config });
			})
			.catch(() => {
				if (!cancelled) dispatch({ type: "draft-config", config: undefined });
			});
		return () => {
			cancelled = true;
		};
	}, [draftProject, current, dispatch]);

	// 补全浮层打开时，点击编辑器与浮层之外即关闭（等价于"失去焦点"）。
	// 浮层用 portal 渲染到 body，不在 .composer 内，故用 role=listbox 判定。
	useEffect(() => {
		if (completion === undefined) return;
		const onPointerDown = (event: PointerEvent): void => {
			const target = event.target as Node;
			const editorEl = document.querySelector(".composer .composer-input");
			const inCompletion = target instanceof Element && target.closest('[role="listbox"]') !== null;
			if ((editorEl === null || !editorEl.contains(target)) && !inCompletion) {
				completionDismissed.current = true;
				setCompletionSafe(undefined);
			}
		};
		document.addEventListener("pointerdown", onPointerDown);
		return () => document.removeEventListener("pointerdown", onPointerDown);
	}, [completion, setCompletionSafe]);

	const report = (error: unknown): void => {
		const message = errorMessage(error);
		if (current !== undefined) {
			dispatch({ type: "inline-notice", sessionId: current.meta.id, tone: "error", text: message });
		} else {
			console.error(`[moros] ${message}`);
			setSubmitError(message);
		}
	};

	// ---------- 行内补全（/ @ $）----------
	const IGNORED_DIRS = new Set(["node_modules", ".git", ".moros", "dist", "build", "coverage"]);

	/** 递归列举工作区文件（深度≤3、全局上限 2000、忽略常见目录），结果按工作区缓存复用。 */
	const listProjectFiles = useCallback(async (): Promise<readonly string[]> => {
		const cached = fileListCache.current;
		if (cached !== undefined && cached.key === fileListKey) return cached.files;
		const keyAtStart = fileListKey;
		const found: string[] = [];
		const walk = async (dir: string, depth: number): Promise<void> => {
			if (depth > 3 || found.length >= 2000) return;
			let entries;
			try {
				entries = await call(window.moros.workspaceList(dir));
			} catch {
				return;
			}
			for (const entry of entries) {
				if (found.length >= 2000) break;
				if (entry.kind === "directory") {
					if (IGNORED_DIRS.has(entry.name)) continue;
					await walk(entry.path, depth + 1);
				} else if (entry.kind === "file") {
					found.push(entry.path);
				}
			}
		};
		await walk("", 0);
		// 读取期间已切换工作区时不回写旧缓存，避免新工作区拿到上一次的空列表。
		if (keyAtStart === fileListKey) fileListCache.current = { key: keyAtStart, files: found };
		return found;
	}, [fileListKey]);

	/** 命令处理器：只保留桌面端没有专门 UI 入口的命令。 */
	const commandHandlers: CommandHandlers = {
		compact: async () => {
			const result = await call(window.moros.sessionsCompact());
			if (!result.degraded || current === undefined) return;
			dispatch({
				type: "inline-notice",
				sessionId: current.meta.id,
				tone: "warn",
				text: t("上下文摘要失败，旧消息已被直接丢弃；请检查压缩模型后重试。"),
			});
		},
		review: async (args) => {
			await call(window.moros.sessionsReview(args));
		},
		spec: async (args) => {
			if (current === undefined) throw new Error(t("当前没有会话，/spec 需要在一个会话里使用"));
			const sessionId = current.meta.id;
			const arg = args.trim();
			if (arg === "leave" || arg === "off") {
				await call(window.moros.sessionSpecLeave());
				return;
			}
			const resume = /^resume\s+(\S.*)$/i.exec(arg);
			if (resume !== null) {
				const result = await call(window.moros.sessionSpecResume(resume[1]!.trim()));
				await call(window.moros.chatSend({ sessionId, text: result.prompt }));
				return;
			}
			// 空参数或只有 "resume" 没给名称：提示用法，别把它当成新规格的目标
			if (arg.length === 0 || /^resume$/i.test(arg))
				throw new Error(t("用法：/spec <目标> · /spec resume <名称> · /spec leave"));
			// 目标原文作为首条用户输入；阶段与产出要求由系统提示词段承担
			await call(window.moros.sessionSpecStart(arg));
			await call(window.moros.chatSend({ sessionId, text: arg }));
		},
	};

	/**
	 * 读取 file mention 的内容并按预算内联；失败/二进制/超预算降级为占位文本，不阻断发送。
	 * 必须在会话确定（工作区已切换）之后调用，否则首条消息会读到旧工作区。
	 */
	const collectInlineFilesFromMentions = async (activeMentions: readonly DraftMention[]): Promise<InlineFile[]> => {
		const files: InlineFile[] = [];
		let used = 0;
		for (const mention of activeMentions) {
			if (mention.kind !== "file") continue;
			// 外部文件（系统对话框挑过的绝对路径）与工作区文件读取来源不同，预算与降级共用
			const external = isExternalPath(mention.value);
			try {
				const result = external
					? await call(window.moros.fileReadPicked(mention.value))
					: await call(window.moros.workspaceRead(mention.value));
				if (result.binary || result.text === null) {
					files.push({
						path: mention.value,
						text: "",
						note: external ? "(binary file; content not inlined)" : "(binary or unreadable; use the Read tool)",
					});
					continue;
				}
				const remaining = MAX_TOTAL_INLINE_BYTES - used;
				const budget = Math.min(MAX_FILE_INLINE_BYTES, remaining);
				if (budget <= 0) {
					files.push({ path: mention.value, text: "", note: `(skipped: inline budget reached; use the Read tool)` });
					continue;
				}
				const clipped = truncateToBudget(result.text, budget);
				used += new TextEncoder().encode(clipped.text).length;
				files.push({ path: mention.value, text: clipped.text, truncated: clipped.truncated || result.truncated });
			} catch {
				files.push({
					path: mention.value,
					text: "",
					note: external
						? "(unavailable; pick the file again to attach it)"
						: `(not found or unreadable; use the Read tool)`,
				});
			}
		}
		return files;
	};

	const send = async (): Promise<void> => {
		if (!canSend || isSubmitting.current) return;
		const epoch = currentNavigationEpoch();
		const isCurrent = (): boolean => epoch === currentNavigationEpoch();
		const generation = draftGeneration;
		const revision = state.draftRevision;
		const imageIds = images.map((image) => image.id);
		isSubmitting.current = true;
		setSubmitError(undefined);
		dispatch({ type: "sending", isSending: true });
		let activeSession = current;
		try {
			const setting = pendingSessionSetting.current;
			if (setting !== undefined && (!(await setting) || !isCurrent())) return;
			// / 命令 chip 在发送时才执行：value 可能带说明（"/review 审查 API"），拆成名与参数。
			for (const command of commands) {
				const { name, args } = splitCommand(command.value);
				const execution = runDesktopCommand(name, args, commandHandlers);
				if (messageEdit === undefined) {
					void execution.catch(report);
				} else {
					// 历史替换要求会话空闲，先等本次提交的本地命令结束。
					await execution;
					if (!isCurrent()) return;
				}
			}
			// 只有命令、没有消息内容时，执行完即清空草稿，不建会话也不发消息。
			if (!hasMessage) {
				dispatch({ type: "draft-sent", generation, revision, imageIds });
				return;
			}
			let session = current;
			if (session === undefined) {
				const draftProject = state.draft.project;
				const draftBranch = state.draft.branch;
				const target = workspaceTarget(draftProject);
				const prepared = await actions.prepareTask(target, generation);
				if (prepared === undefined || epoch !== currentNavigationEpoch()) return;
				if (prepared.trust.required && prepared.trust.decision === null) {
					// 信任确认由 TrustGate 界面呈现，不再额外弹提示。
					return;
				}
				if (draftProject !== null && draftBranch !== undefined) {
					await call(window.moros.gitCheckout(draftProject.root, draftBranch));
					if (epoch !== currentNavigationEpoch()) return;
				}
				const context = await actions.createTask(
					{
						target,
						...(state.draft.model === undefined ? {} : { model: state.draft.model }),
						...(state.draft.effort === undefined ? {} : { effort: state.draft.effort }),
						...(state.draft.approval === undefined ? {} : { approval: state.draft.approval }),
						plan: state.draft.plan,
					},
					generation,
				);
				if (context === undefined || epoch !== currentNavigationEpoch()) return;
				session = context.session;
				activeSession = context.session;
			}
			// chip 由编辑器真相同步到 draft，直接全用；text 已是纯正文（不含 chip 显示文字）。
			const files = await collectInlineFilesFromMentions(mentions);
			const message = buildModelInput({ text: text.trim(), quotes, mentions, files });
			const input = {
				sessionId: messageEdit?.source.sessionId ?? session.meta.id,
				text: message,
				...(imageIds.length === 0 ? {} : { imageIds }),
			};
			if (messageEdit !== undefined) {
				if (!isCurrent()) return;
				await call(window.moros.chatReplaceUserMessage({ ...input, inputSeq: messageEdit.source.inputSeq }));
				if (isCurrent()) dispatch({ type: "message-edit-sent", generation });
			} else {
				await call(window.moros.chatSend(input));
				dispatch({ type: "draft-sent", generation, revision, imageIds });
			}
		} catch (error) {
			const message = t("发送失败：{message}", { message: errorMessage(error) });
			if (editingMessage) {
				if (isCurrent()) setSubmitError(message);
			} else if (activeSession !== undefined) {
				dispatch({ type: "inline-notice", sessionId: activeSession.meta.id, tone: "error", text: message });
			} else {
				console.error(`[moros] ${message}`);
				setSubmitError(message);
			}
		} finally {
			isSubmitting.current = false;
			dispatch({ type: "sending", isSending: false });
		}
	};

	/** 根据编辑器提供的正文/光标/位置重算补全浮层。 */
	const updateCompletion = (value: string, cursor: number, rect: DOMRect | undefined): void => {
		if (completionDismissed.current) return;
		// 先算 / 命令补全：它容忍尾随空格（"/ "），用户敲 / 后顺手带的空格不该
		// 让浮层消失——否则浮层看着还开着、回车时 completion 却已清空而误发送。
		const slash = findSlashToken(value, cursor);
		if (slash === undefined && cursor > 0 && /\s/.test(value[cursor - 1] ?? "")) {
			// @/$ 的尾随空格：chip 已插入，不该再弹补全。
			setCompletionSafe(undefined);
			return;
		}
		const detected = slash ?? findAtToken(value, cursor) ?? findSkillToken(value, cursor);
		if (detected === undefined || rect === undefined) {
			setCompletionSafe(undefined);
			return;
		}
		const trigger: CompletionTrigger = value[detected.start] === "/" ? "/" : value[detected.start] === "@" ? "@" : "$";
		const anchor = { left: rect.left, bottom: rect.bottom, top: rect.top };
		void (async () => {
			let options: CompletionOption[] = [];
			if (trigger === "/") {
				// 命令菜单分三组：命令 / 技能 / MCP 连接器，都支持按 query 过滤。
				const commandOptions: CompletionOption[] = filterCommands(DESKTOP_COMMANDS, detected.query).map((command) => ({
					value: command.name,
					label: `/${command.name}`,
					description: t(command.description),
					group: t("命令"),
					kind: "command",
				}));
				let skillOptions: CompletionOption[] = [];
				let connectorOptions: CompletionOption[] = [];
				try {
					const skills = await call(window.moros.skillsList());
					skillOptions = filterSkills(skills, detected.query).map((skill) => ({
						value: skill.name,
						// 展示带 $ 前缀（与 $mention 一致）；value 保持原名供 chip 序列化。
						label: `$${skill.name}`,
						...(skill.description ? { description: skill.description } : { meta: skill.scope }),
						group: t("技能"),
						kind: "skill",
					}));
				} catch {
					skillOptions = [];
				}
				try {
					const connectors = await call(window.moros.mcpStatus());
					connectorOptions = filterConnectors(
						connectors.map((connector) => ({
							name: connector.name,
							description: connector.detail.length > 0 ? connector.detail : mcpStatusLabel(connector.status),
						})),
						detected.query,
					).map((connector) => ({
						value: connector.name,
						label: connector.name,
						meta: connector.description,
						group: t("MCP 连接器"),
						kind: "mcp",
					}));
				} catch {
					connectorOptions = [];
				}
				options = [...commandOptions, ...skillOptions, ...connectorOptions];
			} else if (trigger === "@") {
				const files = await listProjectFiles();
				options = filterFiles(files, detected.query).map((path) => ({ value: path, label: path }));
			} else {
				try {
					const skills = await call(window.moros.skillsList());
					options = filterSkills(skills, detected.query).map((skill) => ({
						value: skill.name,
						label: skill.name,
						...(skill.description ? { description: skill.description } : { meta: skill.scope }),
					}));
				} catch {
					options = [];
				}
			}
			setCompletionSafe({ trigger, token: detected, options, activeIndex: 0, rect: anchor });
		})();
	};

	/** 收起「+」菜单里的所有二级选择。 */
	const closeAttachSubmenus = (): void => {
		setLocalMenuOpen(false);
		setAttachPanelOpen(false);
		setConnectorMenuOpen(false);
		setSkillMenuOpen(false);
		setCommandMenuOpen(false);
	};

	/** 读取已配置的 MCP 连接器；尚未加载且没有请求在途时才发起。 */
	const loadConnectorItems = (): void => {
		if (connectorItems !== undefined || connectorLoadPending.current) return;
		connectorLoadPending.current = true;
		void call(window.moros.mcpStatus())
			.then((items) =>
				setConnectorItems(
					items.map((item) => ({
						name: item.name,
						description: item.detail.length > 0 ? item.detail : mcpStatusLabel(item.status),
					})),
				),
			)
			.catch(() => setConnectorItems([]))
			.finally(() => {
				connectorLoadPending.current = false;
			});
	};

	/** 展开本地文件二级选择（悬停即开；离开不收起，切换或点击外部才收起）。 */
	const openLocalMenu = (): void => {
		closeAttachSubmenus();
		setLocalMenuOpen(true);
	};

	/** 展开工作区文件面板（悬停即开；离开不收起，切换或点击外部才收起）。 */
	const openWorkspacePanel = (): void => {
		closeAttachSubmenus();
		setAttachPanelOpen(true);
	};

	/** 展开连接器列表并加载数据（悬停即开；离开不收起，切换或点击外部才收起）。 */
	const openConnectorMenu = (): void => {
		closeAttachSubmenus();
		setConnectorMenuOpen(true);
		loadConnectorItems();
	};

	/** 读取可用技能；尚未加载且没有请求在途时才发起。 */
	const loadSkillItems = (): void => {
		if (skillItems !== undefined || skillLoadPending.current) return;
		skillLoadPending.current = true;
		void call(window.moros.skillsList())
			.then((items) => setSkillItems(items.map((item) => ({ name: item.name, description: item.description }))))
			.catch(() => setSkillItems([]))
			.finally(() => {
				skillLoadPending.current = false;
			});
	};

	/** 展开技能列表并加载数据（悬停即开；离开不收起，切换或点击外部才收起）。 */
	const openSkillMenu = (): void => {
		closeAttachSubmenus();
		setSkillMenuOpen(true);
		loadSkillItems();
	};

	/** 展开命令列表（悬停即开；离开不收起，切换或点击外部才收起）。 */
	const openCommandMenu = (): void => {
		closeAttachSubmenus();
		setCommandMenuOpen(true);
	};

	/** 选中补全项：插入对应 chip（/命令、@文件、$技能、MCP 连接器）；命令发送时才执行。 */
	const selectCompletion = (index: number): void => {
		const current = completionRef.current;
		if (current === undefined) return;
		const option = current.options[index];
		if (option === undefined) return;
		const { trigger, token } = current;
		completionDismissed.current = true;
		setCompletionSafe(undefined);
		// 命令菜单里可能混着命令/技能/MCP，优先用选项自带 kind；其余按 trigger 推断。
		const kind: ChipData["kind"] = option.kind ?? (trigger === "/" ? "command" : trigger === "@" ? "file" : "skill");
		const isCommand = kind === "command";
		// /命令可带说明：value 存「命令名 + 空格 + 说明」，发送时用 splitCommand 拆开。
		const commandValue = isCommand && (token.args ?? "").length > 0 ? `${option.value} ${token.args}` : option.value;
		const chip: ChipData = {
			id: crypto.randomUUID(),
			kind,
			value: isCommand ? commandValue : option.value,
			label: isCommand
				? `/${commandValue}`
				: kind === "file"
					? (option.value.split("/").at(-1) ?? option.value)
					: option.value,
		};
		// 先删触发 token，再插入 chip（编辑器原生保证光标与原子删除）。
		editorRef.current?.deleteTriggerToken(token.end - token.start);
		requestAnimationFrame(() => editorRef.current?.insertChip(chip));
	};

	/** 编辑器键盘：补全打开时拦截方向键/Enter/Tab/Esc；返回是否已消费。 */
	const handleCompletionKeyDown = (event: KeyboardEvent<HTMLElement>): boolean => {
		// 读 ref 而非 state：异步补全刚算完、state 尚未渲染时，浮层已可见而 state 还是旧值，
		// 用 state 会让 Enter 漏过补全拦截、误走发送。
		const current = completionRef.current;
		if (current === undefined) return false;
		if (event.key === "ArrowDown") {
			event.preventDefault();
			event.stopPropagation();
			setCompletionSafe({
				...current,
				activeIndex: Math.min(current.activeIndex + 1, Math.max(0, current.options.length - 1)),
			});
			return true;
		}
		if (event.key === "ArrowUp") {
			event.preventDefault();
			event.stopPropagation();
			setCompletionSafe({ ...current, activeIndex: Math.max(current.activeIndex - 1, 0) });
			return true;
		}
		if (event.key === "Enter" || event.key === "Tab") {
			// 没有候选时别吞掉按键：此时 selectCompletion 什么都不做，会变成「回车无反应」。
			if (current.options.length === 0) return false;
			event.preventDefault();
			event.stopPropagation();
			selectCompletion(current.activeIndex);
			return true;
		}
		if (event.key === "Escape") {
			event.preventDefault();
			event.stopPropagation();
			setCompletionSafe(undefined);
			completionDismissed.current = true;
			return true;
		}
		return false;
	};

	const addImage = (image: PreparedImage, generation: number): void => {
		dispatch({ type: "draft-image-added", image, generation });
	};

	/** 关闭「+」菜单并收起工作区文件面板。 */
	const closeAttachMenu = (): void => {
		setAttachMenu(false);
		closeAttachSubmenus();
	};

	useEffect(() => {
		if (!attachMenu) return;
		const onKeyDown = (event: globalThis.KeyboardEvent): void => {
			if (event.key !== "Escape") return;
			event.preventDefault();
			closeAttachMenu();
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, [attachMenu]);

	/** 「本地文件 / 本地文件夹」：系统对话框挑选；图片进附件，文件与文件夹插入 @ 引用 chip。 */
	const pickLocalAttachment = async (source: "file" | "folder"): Promise<void> => {
		closeAttachMenu();
		const generation = state.draftGeneration;
		try {
			const picked = await call(source === "file" ? window.moros.filesPick() : window.moros.filesPickFolder());
			if (picked === null) return;
			if (picked.kind === "image") {
				addImage(picked.image, generation);
				return;
			}
			insertMention(picked.kind, picked.path, picked.name);
		} catch (error) {
			report(error);
		}
	};

	/** 把文件/文件夹引用作为 @ chip 写进输入框；工作区相对路径与挑选过的外部绝对路径共用。 */
	const insertMention = (kind: "file" | "directory", value: string, label: string): void => {
		editorRef.current?.insertChip({ id: crypto.randomUUID(), kind, value, label });
		editorRef.current?.focus();
	};

	/** 工作区文件浏览面板的点击：图片按附件准备，其余文件插入 @ 引用。 */
	const pickWorkspaceFile = (path: string): void => {
		closeAttachMenu();
		if (/\.(png|jpe?g|webp|gif)$/i.test(path)) {
			const generation = state.draftGeneration;
			void call(window.moros.imagesFromWorkspace(path))
				.then((image) => addImage(image, generation))
				.catch(report);
			return;
		}
		insertMention("file", path, path.split("/").filter(Boolean).at(-1) ?? path);
	};

	const addFiles = async (files: FileList | readonly File[]): Promise<void> => {
		const generation = state.draftGeneration;
		for (const file of Array.from(files)) {
			if (!file.type.startsWith("image/")) continue;
			if (file.size > MAX_IMAGE_BYTES) {
				// 超过单张图片上限时跳过该文件，不再弹提示。
				continue;
			}
			try {
				const bytes = new Uint8Array(await file.arrayBuffer());
				addImage(await call(window.moros.imagesFromBytes(bytes, file.type)), generation);
			} catch (error) {
				report(error);
			}
		}
	};

	const onDrop = (event: DragEvent<HTMLDivElement>): void => {
		event.preventDefault();
		setDragging(false);
		if (!disabled && event.dataTransfer.files.length > 0) void addFiles(event.dataTransfer.files);
	};

	/**
	 * 粘贴：图片走附件；文本一律按纯文本插入。
	 *
	 * 编辑器的富文本粘贴会按来源的 text/html 还原加粗、链接、引用块等格式，
	 * 这些格式对模型输入没有意义，还会让输入框看起来忽大忽小，因此这里统一降级为纯文本。
	 */
	const handlePaste = (event: ReactClipboardEvent<HTMLElement>): void => {
		if (disabled) return;
		const clipboard = event.clipboardData;
		const images = Array.from(clipboard.files).filter((file) => file.type.startsWith("image/"));
		const text = clipboard.getData("text/plain");
		if (images.length > 0) void addFiles(images);
		if (text.length === 0) {
			// 纯图片剪贴板：拦下，避免把图片自带的 HTML/文件名粘进正文
			if (images.length > 0) {
				event.preventDefault();
				event.stopPropagation();
			}
			return;
		}
		event.preventDefault();
		event.stopPropagation();
		editorRef.current?.insertPlainText(text);
	};

	/** 最后一次会话设置提交完成后才能启动下一轮，避免重发抢在档位切换之前。 */
	const updateSessionSetting = (apply: (isCurrent: () => boolean) => Promise<unknown>): Promise<boolean> => {
		const epoch = currentNavigationEpoch();
		const isCurrent = (): boolean => epoch === currentNavigationEpoch();
		const previous = pendingSessionSetting.current;
		const pending = (async () => {
			if (previous !== undefined) await previous;
			if (!isCurrent()) return false;
			try {
				await apply(isCurrent);
				return true;
			} catch (error) {
				if (isCurrent()) report(error);
				return false;
			}
		})().finally(() => {
			if (pendingSessionSetting.current === pending) pendingSessionSetting.current = undefined;
		});
		pendingSessionSetting.current = pending;
		return pending;
	};

	/** 草稿期没有会话可挂载选择，只能写全局默认；串行写回避免快照乱序，失败只提示。 */
	const saveDefaults = (patch: SettingsPatch): void => {
		pendingDefaults.current = pendingDefaults.current
			.then(() => call(window.moros.settingsUpdate(patch)))
			.then((settings) => dispatch({ type: "settings", settings }))
			.catch((error: unknown) => report(error));
	};

	const changeModel = async (value: string): Promise<void> => {
		const selected = state.models.providers
			.flatMap((provider) => provider.models.map((entry) => ({ provider: provider.name, model: entry.id })))
			.find((entry) => JSON.stringify([entry.provider, entry.model]) === value);
		if (selected === undefined) {
			report(new Error(t("所选模型已不可用，请重新选择")));
			return;
		}
		// 新模型可能不支持当前推理强度（如 Max 遇到只到 High 的模型），钳到最近档位保持与菜单一致
		const nextEffort = clampEffortToModel(state.models, selected, effort);
		if (current === undefined) {
			dispatch({
				type: "draft-options",
				options: nextEffort === effort ? { model: selected } : { model: selected, effort: nextEffort },
			});
			// 草稿期选择同样写回全局默认：重启后首次打开的新任务沿用这次选择。
			saveDefaults({
				provider: selected.provider,
				model: selected.model,
				...(nextEffort === effort ? {} : { reasoningEffort: nextEffort }),
			});
			return;
		}
		await updateSessionSetting(async (isCurrent) => {
			await call(window.moros.sessionSelectModel(selected.provider, selected.model));
			if (nextEffort !== effort && isCurrent()) await call(window.moros.sessionSelectEffort(nextEffort));
		});
	};

	const changeEffort = async (value: SessionView["effort"]): Promise<void> => {
		if (current === undefined) {
			dispatch({ type: "draft-options", options: { effort: value } });
			saveDefaults({ reasoningEffort: value });
		} else await updateSessionSetting(() => call(window.moros.sessionSelectEffort(value)));
	};

	// 权限项与计划模式互斥：选择任一审批档位会退出计划模式。
	// 切到完全访问时二次确认；当前已是完全访问（且非计划模式）则重复选择不再询问。
	const changeApproval = async (value: SessionView["approval"]): Promise<void> => {
		if (value === "yolo" && (approval !== "yolo" || plan)) {
			setYoloConfirmOpen(true);
			return;
		}
		await applyApproval(value);
	};

	const applyApproval = async (value: SessionView["approval"]): Promise<void> => {
		if (current === undefined) {
			dispatch({ type: "draft-options", options: { approval: value, plan: false } });
			return;
		}
		await updateSessionSetting(async (isCurrent) => {
			if (plan) await call(window.moros.sessionSetPlan(false));
			if (isCurrent()) await call(window.moros.sessionSelectApproval(value));
		});
	};

	const selectPlan = (): void => {
		if (plan) return;
		if (current === undefined) dispatch({ type: "draft-options", options: { plan: true } });
		else void updateSessionSetting(() => call(window.moros.sessionSetPlan(true)));
	};

	return (
		<div
			className={`composer-wrap ${dragging ? "is-dragging" : ""}`}
			onDragOver={(event) => {
				event.preventDefault();
				if (!disabled) setDragging(true);
			}}
			onDragLeave={() => setDragging(false)}
			onDrop={onDrop}
		>
			{current !== undefined && queued.length > 0 ? <QueuePanel sessionId={current.meta.id} items={queued} /> : null}

			<div className="composer">
				{messageEdit === undefined ? null : (
					<div className="composer-edit-banner">
						<div className="composer-edit-copy" role="status">
							<strong>{t("正在编辑历史消息")}</strong>
							<span
								className={messageEdit.loading ? undefined : "text-help"}
								data-tooltip={editDescription}
								data-tooltip-tone={messageEdit.loading ? undefined : "help"}
							>
								{editDescription}
							</span>
						</div>
						<button
							type="button"
							className="ghost-button small"
							disabled={isSending}
							onClick={() => dispatch({ type: "message-edit-cancel", generation: draftGeneration })}
						>
							{t("取消")}
						</button>
					</div>
				)}
				{current === undefined ? (
					<div className="composer-project">
						<ProjectPicker onError={report} />
					</div>
				) : null}
				{images.length > 0 ? (
					<div className="attachments">
						{images.map((image) => (
							<div className="attachment" key={image.id}>
								<img src={image.dataUrl} alt="" />
								<button
									className="attachment-remove"
									aria-label={t("移除图片")}
									onClick={() => dispatch({ type: "draft-image-removed", id: image.id })}
								>
									<XIcon size={12} />
								</button>
							</div>
						))}
					</div>
				) : null}
				{submitError !== undefined ? (
					<div className="inline-notice notice-error" role="alert">
						<span>{submitError}</span>
						<button
							type="button"
							className="icon-button icon-close"
							aria-label={t("关闭错误提示")}
							onClick={() => setSubmitError(undefined)}
						>
							<XIcon size={12} />
						</button>
					</div>
				) : null}
				<ComposerEditor
					ref={editorRef}
					draft={editorDraft}
					onChange={handleEditorChange}
					disabled={disabled}
					placeholder={
						trustBlocked
							? t("请先确认工作区信任")
							: readOnly
								? t("该会话正在另一个窗口中使用，当前为只读")
								: t("描述你的任务，/调用指令，@文件，$技能")
					}
					onPasteCapture={handlePaste}
					onKeyDown={(event) => {
						if (handleCompletionKeyDown(event)) return;
						if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
						event.preventDefault();
						// 捕获阶段必须 stopPropagation：否则事件继续到 contenteditable 上 Lexical 的
						// 原生 keydown，触发 KEY_ENTER_COMMAND 插入换行（rich-text 处理器不检查
						// defaultPrevented），造成「既发送又换行」。Shift+Enter 不拦截，交给 Lexical
						// 走 INSERT_LINE_BREAK_COMMAND 正常换行。
						event.stopPropagation();
						void send();
					}}
					onSelectionChange={(value, cursor, rect) => {
						completionDismissed.current = false;
						updateCompletion(value, cursor, rect);
					}}
				/>
				{completion === undefined ? null : (
					<InlineCompletion
						trigger={completion.trigger}
						token={completion.token}
						options={completion.options}
						activeIndex={completion.activeIndex}
						rect={completion.rect}
						onSelect={selectCompletion}
						onHover={(index) => setCompletionSafe({ ...completion, activeIndex: index })}
					/>
				)}

				<div className="composer-toolbar">
					<div className="composer-left">
						<div className="attach-wrap">
							<button
								className="add-button"
								data-tooltip={t("添加附件与引用")}
								aria-label={t("添加附件与引用")}
								aria-expanded={attachMenu}
								disabled={disabled}
								onClick={() => (attachMenu ? closeAttachMenu() : setAttachMenu(true))}
							>
								<PlusIcon size={16} />
							</button>
							{attachMounted ? (
								<>
									<div className={`menu-backdrop ${attachClosing ? "is-closing" : ""}`} onClick={closeAttachMenu} />
									<div
										className={`attach-menu menu-surface ${attachClosing ? "is-closing" : ""}`}
										data-menu-direction="up"
										onPointerDown={(event) => {
											const target = event.target as Element;
											// 二级菜单内部与带二级菜单的一级项自己处理点击；点击其它区域时收起二级菜单。
											if (
												target.closest(
													".attach-local-submenu, .attach-command-submenu, .attach-skill-submenu, .attach-connector-submenu, .attach-workspace-panel, .attach-local-group, .attach-command-group, .attach-skill-group, .attach-connector-group, .attach-sub-item",
												) !== null
											) {
												return;
											}
											closeAttachSubmenus();
										}}
									>
										<div
											className={`attach-local-group${localMenuOpen ? " is-open" : ""}`}
											onPointerEnter={openLocalMenu}
										>
											<button
												className="attach-row"
												aria-expanded={localMenuOpen}
												onClick={() => (localMenuOpen ? closeAttachSubmenus() : openLocalMenu())}
											>
												<UploadIcon size={15} />
												{t("本地文件")}
												<span className="attach-row-arrow">
													<ChevronRightIcon size={13} />
												</span>
											</button>
											<div className="attach-local-submenu" onPointerEnter={openLocalMenu}>
												<button className="attach-row" onClick={() => void pickLocalAttachment("file")}>
													<UploadIcon size={15} />
													{t("选择文件")}
												</button>
												<button className="attach-row" onClick={() => void pickLocalAttachment("folder")}>
													<FolderIcon size={15} />
													{t("选择文件夹")}
												</button>
											</div>
										</div>
										<div
											className={`attach-sub-item${attachPanelOpen ? " is-open" : ""}`}
											onPointerEnter={openWorkspacePanel}
										>
											<button
												className="attach-row"
												aria-expanded={attachPanelOpen}
												onClick={() => (attachPanelOpen ? closeAttachSubmenus() : openWorkspacePanel())}
											>
												<FolderOpenIcon size={15} />
												{t("工作区文件")}
												<span className="attach-row-arrow">
													<ChevronRightIcon size={13} />
												</span>
											</button>
											<WorkspaceFileMenu
												loadFiles={listProjectFiles}
												onPick={pickWorkspaceFile}
												onRequestClose={closeAttachMenu}
												onPin={() => setAttachPanelOpen(true)}
											/>
										</div>
										<div className="attach-menu-separator" />
										<div
											className={`attach-command-group${commandMenuOpen ? " is-open" : ""}`}
											onPointerEnter={openCommandMenu}
										>
											<button
												className="attach-row"
												aria-expanded={commandMenuOpen}
												onClick={() => (commandMenuOpen ? closeAttachSubmenus() : openCommandMenu())}
											>
												<TerminalIcon size={15} />
												{t("命令")}
												<span className="attach-row-arrow">
													<ChevronRightIcon size={13} />
												</span>
											</button>
											<div className="attach-command-submenu" onPointerEnter={openCommandMenu}>
												{DESKTOP_COMMANDS.map((command) => (
													<button
														key={command.name}
														className="attach-row"
														title={t(command.description)}
														onClick={() => {
															closeAttachMenu();
															editorRef.current?.insertChip({
																id: crypto.randomUUID(),
																kind: "command",
																value: command.name,
																label: `/${command.name}`,
															});
															editorRef.current?.focus();
														}}
													>
														<span className="attach-command-name">/{command.name}</span>
														<span className="attach-command-desc">{t(command.description)}</span>
													</button>
												))}
											</div>
										</div>
										<div
											className={`attach-skill-group${skillMenuOpen ? " is-open" : ""}`}
											onPointerEnter={openSkillMenu}
										>
											<button
												className="attach-row"
												aria-expanded={skillMenuOpen}
												onClick={() => (skillMenuOpen ? closeAttachSubmenus() : openSkillMenu())}
											>
												<SparklesIcon size={15} />
												{t("技能")}
												<span className="attach-row-arrow">
													<ChevronRightIcon size={13} />
												</span>
											</button>
											<div className="attach-skill-submenu" onPointerEnter={openSkillMenu}>
												{skillItems === undefined ? (
													<div className="attach-empty">{t("加载中…")}</div>
												) : skillItems.length === 0 ? (
													<div className="attach-empty">{t("暂无技能")}</div>
												) : (
													skillItems.map((item) => (
														<button
															key={item.name}
															className="attach-row"
															title={item.description}
															onClick={() => {
																closeAttachMenu();
																editorRef.current?.insertChip({
																	id: crypto.randomUUID(),
																	kind: "skill",
																	value: item.name,
																	label: item.name,
																});
																editorRef.current?.focus();
															}}
														>
															<SparklesIcon size={15} />
															<span className="attach-connector-name">{item.name}</span>
														</button>
													))
												)}
											</div>
										</div>
										<div
											className={`attach-connector-group${connectorMenuOpen ? " is-open" : ""}`}
											onPointerEnter={openConnectorMenu}
										>
											<button
												className="attach-row"
												aria-expanded={connectorMenuOpen}
												onClick={() => (connectorMenuOpen ? closeAttachSubmenus() : openConnectorMenu())}
											>
												<PlugIcon size={15} />
												{t("连接器")}
												<span className="attach-row-arrow">
													<ChevronRightIcon size={13} />
												</span>
											</button>
											<div className="attach-connector-submenu" onPointerEnter={openConnectorMenu}>
												{connectorItems === undefined ? (
													<div className="attach-empty">{t("加载中…")}</div>
												) : connectorItems.length === 0 ? (
													<div className="attach-empty">{t("暂无连接器")}</div>
												) : (
													connectorItems.map((item) => (
														<button
															key={item.name}
															className="attach-row"
															title={item.description}
															onClick={() => {
																closeAttachMenu();
																editorRef.current?.insertChip({
																	id: crypto.randomUUID(),
																	kind: "mcp",
																	value: item.name,
																	label: item.name,
																});
																editorRef.current?.focus();
															}}
														>
															<PlugIcon size={15} />
															<span className="attach-connector-name">{item.name}</span>
														</button>
													))
												)}
											</div>
										</div>
									</div>
								</>
							) : null}
						</div>
						<ApprovalPicker
							approval={approval}
							plan={plan}
							disabled={disabled || isSending}
							planDisabled={running || disabled || isSending}
							onChange={(value) => void changeApproval(value)}
							onSelectPlan={selectPlan}
						/>
					</div>
					<div className="composer-right">
						<ModelEffortPicker
							model={model}
							effort={effort}
							disabled={disabled || isSending}
							onModelChange={changeModel}
							onEffortChange={(value) => void changeEffort(value)}
						/>
						<button
							className={`send-button ${stoppable ? "is-stop" : canSend ? "is-ready" : ""}`}
							data-tooltip={
								stoppable ? t("停止当前回合") : model === undefined && hasMessage ? t("请先选择模型") : t("发送")
							}
							aria-label={
								stoppable ? t("停止当前回合") : model === undefined && hasMessage ? t("请先选择模型") : t("发送")
							}
							disabled={!stoppable && !canSend}
							onClick={() => {
								if (stoppable) {
									void call(window.moros.chatAbort()).catch(report);
									return;
								}
								void send();
							}}
						>
							<span className="send-glyph">
								<ArrowUpIcon size={19} className="glyph-arrow" />
								<StopIcon size={15} className="glyph-stop" />
							</span>
						</button>
					</div>
				</div>
			</div>
			{dragging ? <div className="drop-hint">{t("松开以添加图片")}</div> : null}
			{yoloConfirmOpen ? (
				<YoloConfirmModal
					onCancel={() => setYoloConfirmOpen(false)}
					onConfirm={() => {
						setYoloConfirmOpen(false);
						void applyApproval("yolo");
					}}
				/>
			) : null}
		</div>
	);
}
