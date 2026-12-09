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
import { createPortal } from "react-dom";

import type { SettingsPatch } from "@moros/core/config/settings.ts";

import type { PreparedImage, SessionView } from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { currentNavigationEpoch, useDesktopActions } from "../hooks/actions.ts";
import { effortText } from "../utils/labels.ts";
import { Dropdown, type DropdownOption } from "./Dropdown.tsx";
import { ProjectPicker } from "./ProjectPicker.tsx";
import {
	ArrowUpIcon,
	ChevronLeftIcon,
	FolderIcon,
	GlobeIcon,
	ImageIcon,
	LightbulbIcon,
	LinkIcon,
	PauseIcon,
	PlayIcon,
	PlugIcon,
	PlusIcon,
	PointerIcon,
	ShieldAlertIcon,
	ShieldCheckIcon,
	StopIcon,
	TerminalIcon,
	XIcon,
} from "./Icons.tsx";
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

const MAX_IMAGE_BYTES = 8 * 1024 * 1024;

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
	const [showUrlInput, setShowUrlInput] = useState(false);
	const [imageUrl, setImageUrl] = useState("");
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
				kind: c.kind === "skill" ? "skill" : c.kind === "mcp" ? "mcp" : "file",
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
	/** @ 文件数据源缓存（会话内复用）。 */
	const fileListCache = useRef<readonly string[] | undefined>(undefined);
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
	const paused = current !== undefined && state.runStates[current.meta.id] === "paused" && !awaitingApproval;
	const stoppable = running || paused || awaitingApproval;
	const disabled =
		!state.ready ||
		state.isNavigating ||
		readOnly ||
		trustBlocked ||
		(editingMessage && (messageEdit.loading || isSending));
	const hasMessage = text.trim().length > 0 || images.length > 0 || quotes.length > 0 || mentions.length > 0;
	const canSend =
		!disabled &&
		!isSending &&
		(hasMessage || commands.length > 0) &&
		(!editingMessage || !hasMessage || canEditUserMessages(state));
	const queued = state.queue[current?.meta.id ?? ""] ?? [];
	// 草稿默认值用「草稿目标工作区的生效配置」（含 project.toml 且经过信任门控）；
	// 尚未取回时回退全局设置。切换目标项目后由下方 effect 重新拉取。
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

	/** 递归列举项目文件（深度≤3、全局上限 2000、忽略常见目录），结果缓存复用。 */
	const listProjectFiles = useCallback(async (): Promise<readonly string[]> => {
		if (fileListCache.current !== undefined) return fileListCache.current;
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
		fileListCache.current = found;
		return found;
	}, []);

	/** 命令处理器：只保留桌面端没有专门 UI 入口的两条命令。 */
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
			try {
				const result = await call(window.moros.workspaceRead(mention.value));
				if (result.binary || result.text === null) {
					files.push({ path: mention.value, text: "", note: `(binary or unreadable; use the Read tool)` });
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
				files.push({ path: mention.value, text: "", note: `(not found or unreadable; use the Read tool)` });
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

	const attach = async (): Promise<void> => {
		setAttachMenu(false);
		const generation = state.draftGeneration;
		try {
			const image = await call(window.moros.imagesPick());
			if (image !== null) addImage(image, generation);
		} catch (error) {
			report(error);
		}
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

	const addImageUrl = async (): Promise<void> => {
		const url = imageUrl.trim();
		if (url.length === 0) return;
		const generation = state.draftGeneration;
		try {
			addImage(await call(window.moros.imagesFromUrl(url)), generation);
			setImageUrl("");
			setShowUrlInput(false);
		} catch (error) {
			report(error);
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
						<ProjectPicker />
					</div>
				) : null}
				{showUrlInput ? (
					<div className="url-attach">
						<LinkIcon size={14} />
						<input
							autoFocus
							value={imageUrl}
							placeholder="https://example.com/image.png"
							onChange={(event) => setImageUrl(event.target.value)}
							onKeyDown={(event) => {
								if (event.key === "Enter") {
									event.preventDefault();
									void addImageUrl();
								}
								if (event.key === "Escape") {
									setShowUrlInput(false);
									setImageUrl("");
								}
							}}
						/>
						<button className="ghost-button small" onClick={() => void addImageUrl()}>
							{t("添加")}
						</button>
						<button
							className="icon-button"
							aria-label={t("取消")}
							onClick={() => {
								setShowUrlInput(false);
								setImageUrl("");
							}}
						>
							<XIcon size={14} />
						</button>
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
							className="icon-button"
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
								data-tooltip={t("添加附件")}
								aria-label={t("添加附件")}
								aria-expanded={attachMenu}
								disabled={disabled}
								onClick={() => setAttachMenu(!attachMenu)}
							>
								<PlusIcon size={16} />
							</button>
							{attachMenu ? (
								<>
									<div className="menu-backdrop" onClick={() => setAttachMenu(false)} />
									<div className="attach-menu">
										<button
											onClick={() => {
												void attach();
											}}
										>
											<ImageIcon size={15} />
											{t("图片文件")}
										</button>
										<button
											onClick={() => {
												setAttachMenu(false);
												setShowUrlInput(true);
											}}
										>
											<LinkIcon size={15} />
											{t("图片链接")}
										</button>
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
							isDraft={current === undefined}
							disabled={disabled || isSending}
							onModelChange={changeModel}
							onEffortChange={(value) => void changeEffort(value)}
						/>
						{running && !awaitingApproval ? (
							<button
								className="icon-button"
								data-tooltip={t("暂停当前回合")}
								aria-label={t("暂停当前回合")}
								disabled={disabled}
								onClick={() => void call(window.moros.chatPause()).catch(report)}
							>
								<PauseIcon size={16} />
							</button>
						) : null}
						{paused ? (
							<button
								className="icon-button"
								data-tooltip={t("继续当前回合")}
								aria-label={t("继续当前回合")}
								disabled={disabled}
								onClick={() => void call(window.moros.chatResume()).catch(report)}
							>
								<PlayIcon size={16} />
							</button>
						) : null}
						<button
							className={`send-button ${stoppable ? "is-stop" : canSend ? "is-ready" : ""}`}
							data-tooltip={stoppable ? t("停止当前回合") : t("发送")}
							aria-label={stoppable ? t("停止当前回合") : t("发送")}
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

/**
 * 完全访问权限的二次确认弹窗：列出高风险能力并要求显式勾选后确认。
 * 用 portal 挂到 body，避免被输入栏的层叠上下文裁切。
 */
function YoloConfirmModal({
	onCancel,
	onConfirm,
}: {
	readonly onCancel: () => void;
	readonly onConfirm: () => void;
}): JSX.Element {
	const t = useT();
	const [acknowledged, setAcknowledged] = useState(false);
	return createPortal(
		<div className="modal-backdrop" onClick={onCancel}>
			<div
				className="rename-dialog yolo-dialog"
				role="dialog"
				aria-label={t("确认切换到不逐条询问")}
				onClick={(event) => event.stopPropagation()}
			>
				<div className="modal-head">
					<h2>{t("启用不逐条询问模式？")}</h2>
					<button className="icon-button" aria-label={t("关闭")} onClick={onCancel}>
						<XIcon size={16} />
					</button>
				</div>
				<p className="yolo-intro">
					{t("此模式下 Agent 执行操作不再逐条征求确认，仅危险命令仍由策略拦截。请确认你了解以下影响：")}
				</p>
				<ul className="yolo-risk-list">
					<li>
						<FolderIcon size={15} />
						<div>
							<strong>{t("文件读写")}</strong>
							<span>{t("可在工作区内外读取、修改或删除文件")}</span>
						</div>
					</li>
					<li>
						<TerminalIcon size={15} />
						<div>
							<strong>{t("Shell 命令")}</strong>
							<span>{t("可直接执行终端命令、安装依赖、改动系统设置")}</span>
						</div>
					</li>
					<li>
						<GlobeIcon size={15} />
						<div>
							<strong>{t("联网与工具")}</strong>
							<span>{t("可访问网络、调用已启用的 MCP 工具并向外发送数据")}</span>
						</div>
					</li>
				</ul>
				<label className="discover-check yolo-confirm-check">
					<input type="checkbox" checked={acknowledged} onChange={(event) => setAcknowledged(event.target.checked)} />
					<span>{t("我已知晓风险，愿意自行承担数据安全责任")}</span>
				</label>
				<div className="modal-actions">
					<button className="ghost-button" onClick={onCancel}>
						{t("取消")}
					</button>
					<button className="danger-button" disabled={!acknowledged} onClick={onConfirm}>
						{t("仍要启用")}
					</button>
				</div>
			</div>
		</div>,
		document.body,
	);
}

const EFFORT_VALUES: readonly SessionView["effort"][] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/**
 * 模型与推理强度合并菜单：两级。第一级选供应商，第二级选模型与推理强度。
 * 已选模型时默认直接落在它的供应商上（模型列表 + 强度），切换供应商才需要多走一级；
 * 未选模型或供应商已失效时从供应商列表开始。选模型保持菜单开启（可继续选强度），选强度后关闭。
 */
function ModelEffortPicker({
	model,
	effort,
	isDraft,
	disabled,
	onModelChange,
	onEffortChange,
}: {
	readonly model: SessionView["model"];
	readonly effort: SessionView["effort"];
	readonly isDraft: boolean;
	readonly disabled: boolean;
	readonly onModelChange: (value: string) => Promise<void>;
	readonly onEffortChange: (value: SessionView["effort"]) => void;
}): JSX.Element {
	const { state } = useApp();
	const t = useT();
	const providers = state.models.providers;
	// 打开菜单时的默认层级：跟随当前模型的供应商；未选模型或供应商已删除时退回供应商列表。
	const defaultProviderName =
		model === undefined ? undefined : providers.find((item) => item.name === model.provider)?.name;
	const [providerName, setProviderName] = useState<string | undefined>(defaultProviderName);
	const provider = providerName === undefined ? undefined : providers.find((item) => item.name === providerName);
	const selectedValue = model === undefined ? "" : JSON.stringify([model.provider, model.model]);
	const selectedEntry =
		model === undefined
			? undefined
			: providers.find((item) => item.name === model.provider)?.models.find((entry) => entry.id === model.model);
	// 触发器显示模型名称（无名称回退 ID）；下拉列表里才显示 ID，ID 是供应商间的唯一标识。
	const modelLabel = model === undefined ? t("选择模型") : (selectedEntry?.name ?? model.model);
	const title =
		providers.length === 0
			? t("暂无可用供应商，请先在设置中添加")
			: isDraft
				? t("模型与推理强度（选择后写回默认，之后的新任务沿用）")
				: t("切换当前会话的模型与推理强度，同时写回默认供新任务使用");

	useEffect(() => {
		if (providerName === undefined) return;
		if (!providers.some((item) => item.name === providerName)) setProviderName(undefined);
	}, [providers, providerName]);

	const providerOptions: DropdownOption[] = providers.map((item) => ({
		value: item.name,
		label: item.name,
		group: t("供应商"),
		selected: item.name === model?.provider,
	}));

	const modelOptions: DropdownOption[] =
		provider === undefined
			? []
			: provider.models.length === 0
				? [{ value: "__no_models__", label: t("该供应商暂无模型"), group: t("模型"), disabled: true }]
				: provider.models.map((entry) => {
						const value = JSON.stringify([provider.name, entry.id]);
						return {
							value,
							label: entry.id,
							group: t("模型"),
							selected: value === selectedValue,
						};
					});

	// 推理档位按模型配置列出，判断顺序固定：显式关闭（reasoning=false）→ 只有 Off；
	// 配置了档位时列 Off + 这些档位（关闭推理不依赖模型声明档位）；档位为空数组 → 只有 Off；
	// 未配置档位（旧版配置）→ 全档位可选。没有模型时不显示推理强度——档位依附于具体模型。
	const effortValues: readonly SessionView["effort"][] =
		selectedEntry === undefined
			? []
			: selectedEntry.reasoning === false
				? ["off"]
				: selectedEntry.reasoningEfforts === undefined
					? EFFORT_VALUES
					: selectedEntry.reasoningEfforts.length === 0
						? ["off"]
						: ["off", ...selectedEntry.reasoningEfforts];
	const effortOptions: DropdownOption[] = effortValues.map((value) => ({
		value,
		label: effortLabel(value),
		group: t("推理强度"),
		selected: value === effort,
	}));

	return (
		<Dropdown
			className="model-picker"
			variant="inline"
			disabled={disabled}
			tooltip={title}
			value={provider === undefined ? (model?.provider ?? "") : selectedValue}
			options={provider === undefined ? providerOptions : [...modelOptions, ...effortOptions]}
			emptyState={
				providers.length === 0 ? (
					<div className="dropdown-empty">
						<PlugIcon size={18} />
						<span className="dropdown-empty-title">{t("暂无可用供应商")}</span>
						<span>{t("请先在设置中添加供应商与模型")}</span>
					</div>
				) : undefined
			}
			keepOpenOnSelect={(value) => !EFFORT_VALUES.some((effortValue) => effortValue === value)}
			onOpenChange={(open) => {
				// 每次打开都回到默认层级：跟随当前模型的供应商，不停留在上次浏览的位置。
				if (open) setProviderName(defaultProviderName);
			}}
			menuHeader={
				provider === undefined ? undefined : (
					<button
						type="button"
						className="dropdown-menu-back"
						data-tooltip={t("返回供应商列表")}
						onClick={() => setProviderName(undefined)}
					>
						<ChevronLeftIcon size={13} />
						<span>{provider.name}</span>
					</button>
				)
			}
			trigger={
				model === undefined ? (
					<span>{t("选择模型 · 推理")}</span>
				) : (
					<>
						<span className="model-picker-model">{modelLabel}</span>
						{/* 模型已不可用时（供应商下无此模型）不显示推理强度，档位依附于具体模型。 */}
						{selectedEntry === undefined ? null : (
							<span className="model-picker-effort">{` · ${effortLabel(effort)}`}</span>
						)}
					</>
				)
			}
			onChange={(value) => {
				if (provider === undefined) {
					setProviderName(value);
					return;
				}
				if (EFFORT_VALUES.some((effortValue) => effortValue === value)) {
					onEffortChange(value as SessionView["effort"]);
					return;
				}
				void onModelChange(value);
			}}
		/>
	);
}

function ApprovalPicker({
	approval,
	plan,
	disabled,
	planDisabled,
	onChange,
	onSelectPlan,
}: {
	readonly approval: SessionView["approval"];
	readonly plan: boolean;
	readonly disabled: boolean;
	readonly planDisabled: boolean;
	readonly onChange: (value: SessionView["approval"]) => void;
	readonly onSelectPlan: () => void;
}): JSX.Element {
	const t = useT();
	return (
		<Dropdown
			className={`permission ${plan ? "is-plan" : `is-${approval}`}`}
			variant="inline"
			tooltip={t("权限模式（仅本会话，不回写配置）")}
			disabled={disabled}
			value={plan ? "plan" : approval}
			options={[
				{
					value: "ask",
					label: t("每次询问"),
					description: t("每次操作前都询问你"),
					icon: <PointerIcon size={14} />,
				},
				{
					value: "auto",
					label: t("自动批准"),
					description: t("低中风险自动放行高风险先审查"),
					icon: <ShieldCheckIcon size={14} />,
				},
				{
					value: "yolo",
					label: t("完全访问"),
					description: t("不再询问但危险命令仍会被拦截"),
					icon: <ShieldAlertIcon size={14} />,
				},
			]}
			actions={[
				{
					label: t("计划模式"),
					value: "plan",
					description: t("只探索并提交计划不修改文件"),
					icon: <LightbulbIcon size={14} />,
					selected: plan,
					disabled: planDisabled,
					onSelect: onSelectPlan,
				},
			]}
			trigger={
				<>
					{plan ? <LightbulbIcon size={16} /> : approvalIcon(approval)}
					<span>{plan ? t("计划模式") : approvalLabel(approval)}</span>
				</>
			}
			onChange={(value) => onChange(value as SessionView["approval"])}
		/>
	);
}

function approvalLabel(mode: SessionView["approval"]): string {
	if (mode === "ask") return tr("每次询问");
	if (mode === "auto") return tr("自动批准");
	return tr("完全访问");
}

function approvalIcon(mode: SessionView["approval"]): JSX.Element {
	if (mode === "ask") return <PointerIcon size={16} />;
	if (mode === "auto") return <ShieldCheckIcon size={16} />;
	return <ShieldAlertIcon size={16} />;
}

function effortLabel(effort: SessionView["effort"]): string {
	return effortText(effort);
}
