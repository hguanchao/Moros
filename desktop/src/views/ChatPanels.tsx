import {
	useCallback,
	useEffect,
	useRef,
	useState,
	type Dispatch,
	type JSX,
	type PointerEvent as ReactPointerEvent,
} from "react";

import {
	MAX_PANEL_WIDTH,
	MIN_PANEL_WIDTH,
	type ApprovalCard,
	type PlanPreviewInput,
	type QuestionCard,
} from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { displayPath, fileName } from "../utils/format.ts";
import { approvalReasonText } from "../utils/labels.ts";
import { useDialogPresence } from "../hooks/use-dialog-presence.ts";
import {
	ArrowRightIcon,
	ArrowUpIcon,
	CircleAlertIcon,
	CircleCheckIcon,
	ChevronDownIcon,
	ChevronLeftIcon,
	ChevronRightIcon,
	FolderIcon,
	ShieldAlertIcon,
	XIcon,
} from "../components/Icons.tsx";
import { Markdown } from "../components/Markdown.tsx";
import { Modal } from "../components/Modal.tsx";
import { useApp, type Action } from "../store/state.tsx";
import type { PlanBlock } from "../components/Transcript.tsx";
import { planDocumentParts } from "../utils/plan.ts";
import { useT } from "../i18n/index.tsx";

export const approvalKey = (card: ApprovalCard): string => card.id;
export const questionKey = (card: QuestionCard): string => card.id;

/** 审批卡槽位：入场先渲染折叠态，下一帧切展开触发高度过渡；离场反向收起。 */
export function ApprovalSlot({
	card,
	leaving,
	currentSessionId,
	sessionName,
}: {
	readonly card: ApprovalCard;
	readonly leaving: boolean;
	readonly currentSessionId: string | undefined;
	readonly sessionName: string | undefined;
}): JSX.Element {
	const [entered, setEntered] = useState(false);
	useEffect(() => {
		const frame = requestAnimationFrame(() => setEntered(true));
		return () => cancelAnimationFrame(frame);
	}, []);
	return (
		<div className={`approval-slot ${leaving ? "is-leaving" : entered ? "" : "is-entering"}`}>
			<div className="approval-slot-inner">
				<ApprovalPanel card={card} currentSessionId={currentSessionId} sessionName={sessionName} />
			</div>
		</div>
	);
}

function ApprovalPanel({
	card,
	currentSessionId,
	sessionName,
}: {
	readonly card: ApprovalCard;
	readonly currentSessionId: string | undefined;
	readonly sessionName: string | undefined;
}): JSX.Element {
	const { dispatch } = useApp();
	const t = useT();
	const [expanded, setExpanded] = useState(false);
	const [busy, setBusy] = useState(false);
	const reason = approvalReasonText(card.reason);

	const respond = async (decision: "allow" | "deny" | "allow-session"): Promise<void> => {
		if (busy) return;
		setBusy(true);
		try {
			await call(window.moros.approvalRespond(card.id, decision));
		} catch (error) {
			if (currentSessionId !== undefined) {
				dispatch({ type: "inline-notice", sessionId: currentSessionId, tone: "error", text: errorMessage(error) });
			} else {
				console.error(`[moros] ${errorMessage(error)}`);
			}
		} finally {
			setBusy(false);
		}
	};
	return (
		<div className="decision-card approval-card">
			<div className="card-head">
				<div className="card-title">
					{sessionName === undefined ? null : (
						<span className="decision-session">{t("来自：{name}", { name: sessionName })}</span>
					)}
					{t("需要审批 · {tool}", { tool: card.tool })}
					<small>{reason}</small>
				</div>
				<span
					className={`risk-pill ${card.risk === "high" ? "high" : card.risk === "medium" ? "mid" : "low"}`}
					title={t("风险等级")}
				>
					{card.risk === "high" ? t("高风险") : card.risk === "medium" ? t("中风险") : t("低风险")}
				</span>
			</div>
			<div className="card-body approval-body">
				<pre className="cmd-block">{card.summary}</pre>
				{expanded ? <pre className="cmd-block">{card.preview}</pre> : null}
				<button className="cmd-toggle" onClick={() => setExpanded(!expanded)}>
					{expanded ? t("收起参数") : t("查看参数")}
					<ChevronDownIcon size={12} />
				</button>
			</div>
			<div className="card-actions">
				<button className="act primary" disabled={busy} onClick={() => void respond("allow")}>
					{t("允许一次")}
				</button>
				{card.saveShort !== undefined ? (
					<button className="act" disabled={busy} onClick={() => void respond("allow-session")}>
						{t("本会话允许")}
					</button>
				) : null}
				<button className="act danger" disabled={busy} onClick={() => void respond("deny")}>
					{t("拒绝")}
				</button>
			</div>
		</div>
	);
}

/** 单题的作答状态：选项 label 集合 + Other 自由文本。 */
interface QuestionDraft {
	readonly selected: readonly string[];
	readonly custom: string;
}

/**
 * 提问卡槽位：入场先渲染折叠态，下一帧切展开触发高度过渡；离场反向收起。
 * 用户回答后通过 RPC 回灌 Core，等待工具结果，不作为 user.input 落盘。
 */
export function QuestionSlot({
	card,
	leaving,
	currentSessionId,
	sessionName,
}: {
	readonly card: QuestionCard;
	readonly leaving: boolean;
	readonly currentSessionId: string | undefined;
	readonly sessionName: string | undefined;
}): JSX.Element {
	const [entered, setEntered] = useState(false);
	useEffect(() => {
		const frame = requestAnimationFrame(() => setEntered(true));
		return () => cancelAnimationFrame(frame);
	}, []);
	return (
		<div className={`approval-slot ${leaving ? "is-leaving" : entered ? "" : "is-entering"}`}>
			<div className="approval-slot-inner">
				<QuestionPanel card={card} currentSessionId={currentSessionId} sessionName={sessionName} />
			</div>
		</div>
	);
}

/** 待批准计划槽位：与提问/审批卡同一套入场动画，占据输入框位置。 */
export function PlanSlot({
	plan,
	running,
	onApprove,
	onRevise,
	onOpenPlan,
}: {
	readonly plan: PlanBlock;
	readonly running: boolean;
	readonly onApprove: () => Promise<void>;
	readonly onRevise: (text: string) => Promise<void>;
	readonly onOpenPlan: (input: PlanPreviewInput) => void;
}): JSX.Element {
	const [entered, setEntered] = useState(false);
	useEffect(() => {
		const frame = requestAnimationFrame(() => setEntered(true));
		return () => cancelAnimationFrame(frame);
	}, []);
	return (
		<div className={`approval-slot ${entered ? "" : "is-entering"}`}>
			<div className="approval-slot-inner">
				<PlanPanel plan={plan} running={running} onApprove={onApprove} onRevise={onRevise} onOpenPlan={onOpenPlan} />
			</div>
		</div>
	);
}

function PlanPanel({
	plan,
	running,
	onApprove,
	onRevise,
	onOpenPlan,
}: {
	readonly plan: PlanBlock;
	readonly running: boolean;
	readonly onApprove: () => Promise<void>;
	readonly onRevise: (text: string) => Promise<void>;
	readonly onOpenPlan: (input: PlanPreviewInput) => void;
}): JSX.Element {
	const t = useT();
	const { heading, body } = planDocumentParts(plan.text);
	const [revision, setRevision] = useState("");
	const [busy, setBusy] = useState(false);
	const inputRef = useRef<HTMLTextAreaElement | null>(null);
	const canSubmit = revision.trim().length > 0 && !busy && !running;

	const approve = async (): Promise<void> => {
		if (busy || running) return;
		setBusy(true);
		try {
			await onApprove();
		} finally {
			setBusy(false);
		}
	};

	const submitRevision = async (): Promise<void> => {
		if (!canSubmit) return;
		setBusy(true);
		try {
			await onRevise(revision.trim());
			setRevision("");
		} finally {
			setBusy(false);
		}
	};

	const open = (): void => onOpenPlan({ text: plan.text });

	return (
		<div className="decision-card plan-card">
			<div className="card-head">
				<div className="card-title">{heading.length > 0 ? heading : t("实施计划")}</div>
				<span className="plan-status is-pending">{t("待批准")}</span>
				<button
					className="card-close"
					aria-label={t("继续修改计划")}
					data-tooltip={t("继续修改计划")}
					onClick={() => inputRef.current?.focus()}
				>
					<XIcon size={14} />
				</button>
			</div>
			<div className="card-body">
				<div
					className="plan-steps is-preview"
					role="button"
					tabIndex={0}
					onClick={open}
					onKeyDown={(event) => {
						if (event.key !== "Enter" && event.key !== " ") return;
						event.preventDefault();
						open();
					}}
				>
					<Markdown text={body.trim()} />
				</div>
				<div className="plan-verify">
					<CircleCheckIcon size={14} />
					<span>{t("批准后按此计划执行；步骤可在对话中继续修改。")}</span>
				</div>
				<div className="plan-actions">
					<button className="opt-row" disabled={busy || running} onClick={() => void approve()}>
						<span className="opt-num">1</span>
						<span className="opt-label">{t("批准并实施")}</span>
						<span className="opt-desc">{t("按此计划开始执行")}</span>
						<ArrowRightIcon size={16} className="opt-arrow" />
					</button>
					<div className="other-row">
						<span className="opt-num">2</span>
						<textarea
							ref={inputRef}
							className="custom-input"
							rows={1}
							value={revision}
							disabled={busy || running}
							placeholder={t("继续修改计划：说明要调整的地方…")}
							onChange={(event) => setRevision(event.target.value)}
							onKeyDown={(event) => {
								// 与提问卡一致：Enter 发送，Shift+Enter 换行，输入法合成期间不拦截。
								if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
								event.preventDefault();
								void submitRevision();
							}}
						/>
					</div>
				</div>
				<div className="card-actions">
					<button className="act primary next-button" disabled={!canSubmit} onClick={() => void submitRevision()}>
						{t("发送")}
						<ArrowUpIcon size={14} />
					</button>
				</div>
			</div>
		</div>
	);
}

function QuestionPanel({
	card,
	currentSessionId,
	sessionName,
}: {
	readonly card: QuestionCard;
	readonly currentSessionId: string | undefined;
	readonly sessionName: string | undefined;
}): JSX.Element {
	const { dispatch } = useApp();
	const t = useT();
	const [drafts, setDrafts] = useState<readonly QuestionDraft[]>(() =>
		card.questions.map(() => ({ selected: [], custom: "" })),
	);
	const [busy, setBusy] = useState(false);
	const [page, setPage] = useState(0);

	/**
	 * 应答失败：贴到当前查看的会话（与审批卡失败同一约定），失败原因不静默。
	 * 没有可见会话时退回控制台——那种情况下界面里没有承载提示的位置。
	 */
	const report = (error: unknown): void => {
		if (currentSessionId !== undefined) {
			dispatch({ type: "inline-notice", sessionId: currentSessionId, tone: "error", text: errorMessage(error) });
		} else {
			console.error(`[moros] ${errorMessage(error)}`);
		}
	};

	const toggle = (questionIndex: number, label: string, multiSelect: boolean): void => {
		setDrafts((current) =>
			current.map((draft, index) => {
				if (index !== questionIndex) return draft;
				if (!multiSelect) return { ...draft, selected: draft.selected.includes(label) ? [] : [label] };
				return {
					...draft,
					selected: draft.selected.includes(label)
						? draft.selected.filter((entry) => entry !== label)
						: [...draft.selected, label],
				};
			}),
		);
	};

	const submit = async (): Promise<void> => {
		if (busy) return;
		setBusy(true);
		try {
			// 只提交真正作答的题：跳过的题不出现在 answers 里，模型能看出哪些题没答。
			const answers = card.questions.flatMap((question, index) => {
				const draft = drafts[index];
				if (draft === undefined) return [];
				const custom = draft.custom.trim();
				const selected = [...draft.selected, ...(custom.length > 0 ? [t("其他")] : [])];
				if (selected.length === 0) return [];
				return [
					{
						question: question.question,
						selected,
						...(custom.length > 0 ? { custom } : {}),
					},
				];
			});
			await call(window.moros.userQuestionRespond(card.id, answers));
		} catch (error) {
			report(error);
			setBusy(false);
		}
	};

	const last = page === card.questions.length - 1;
	const currentDraft = drafts[page];
	const hasAnswer =
		currentDraft !== undefined && (currentDraft.selected.length > 0 || currentDraft.custom.trim().length > 0);

	/** 跳过当前题：清空本题草稿后进入下一题；最后一题没有跳过（只能发送或整份不作答）。 */
	const skipCurrent = (): void => {
		if (busy || last) return;
		setDrafts((current) => current.map((draft, index) => (index === page ? { selected: [], custom: "" } : draft)));
		setPage((current) => Math.min(card.questions.length - 1, current + 1));
	};

	const nextPage = (): void => {
		if (busy || !hasAnswer || last) return;
		setPage((current) => Math.min(card.questions.length - 1, current + 1));
	};

	const decline = async (): Promise<void> => {
		if (busy) return;
		setBusy(true);
		try {
			await call(window.moros.userQuestionDecline(card.id));
		} catch (error) {
			report(error);
			setBusy(false);
		}
	};

	return (
		<div className="decision-card question-card">
			<div className="card-head">
				<div className="card-title">
					{sessionName === undefined ? null : (
						<span className="decision-session">{t("来自：{name}", { name: sessionName })}</span>
					)}
					{card.questions[page]?.question ?? t("请选择以下问题的答案")}
				</div>
				{card.questions.length > 1 ? (
					<div className="card-nav">
						<button
							disabled={page === 0}
							aria-label={t("上一题")}
							onClick={() => setPage((current) => Math.max(0, current - 1))}
						>
							<ChevronLeftIcon size={14} />
						</button>
						<span>
							{page + 1}/{card.questions.length}
						</span>
						<button
							disabled={page === card.questions.length - 1}
							aria-label={t("下一题")}
							onClick={() => setPage((current) => Math.min(card.questions.length - 1, current + 1))}
						>
							<ChevronRightIcon size={14} />
						</button>
					</div>
				) : null}
				<button
					className="card-close"
					aria-label={t("不作答")}
					data-tooltip={t("不作答")}
					onClick={() => void decline()}
				>
					<XIcon size={14} />
				</button>
			</div>
			<div className="card-body">
				{(() => {
					const question = card.questions[page];
					const draft = drafts[page];
					if (question === undefined || draft === undefined) return null;
					return question.options.map((option, index) => {
						const checked = draft.selected.includes(option.label);
						return (
							<button
								className={`opt-row ${checked ? "is-selected" : ""}`}
								key={option.label}
								disabled={busy}
								onClick={() => {
									// 选项只记录选择；翻页/提交由底部「下一步」「发送」触发。
									toggle(page, option.label, question.multiSelect);
								}}
							>
								<span className="opt-num">{index + 1}</span>
								<span className="opt-label">{option.label}</span>
								{option.description === undefined ? null : (
									<span className="opt-desc" title={option.description}>
										{option.description}
									</span>
								)}
								<ArrowRightIcon size={16} className="opt-arrow" />
							</button>
						);
					});
				})()}
				{(() => {
					const question = card.questions[page];
					const draft = drafts[page];
					if (question === undefined || draft === undefined) return null;
					return (
						<div className="other-row">
							<span className="opt-num">{question.options.length + 1}</span>
							<textarea
								className="custom-input"
								value={draft.custom}
								disabled={busy}
								rows={1}
								placeholder={t("其他补充…")}
								onChange={(event) =>
									setDrafts((current) =>
										current.map((entry, i) => (i === page ? { ...entry, custom: event.target.value } : entry)),
									)
								}
								onKeyDown={(event) => {
									// 与主输入框一致：Enter 发送/进入下一题，Shift+Enter 换行；输入法合成期间不拦截。
									if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
									event.preventDefault();
									if (last) {
										if (hasAnswer) void submit();
									} else {
										nextPage();
									}
								}}
							/>
						</div>
					);
				})()}
				<div className="card-actions">
					{last ? null : (
						<button className="act" disabled={busy} onClick={skipCurrent}>
							{t("跳过")}
						</button>
					)}
					{last ? (
						<button className="act primary next-button" disabled={busy || !hasAnswer} onClick={() => void submit()}>
							{t("发送")}
							<ArrowUpIcon size={14} />
						</button>
					) : (
						<button className="act primary next-button" disabled={busy || !hasAnswer} onClick={nextPage}>
							{t("下一步")}
							<ArrowRightIcon size={14} />
						</button>
					)}
				</div>
			</div>
		</div>
	);
}

export function TrustGate(): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const project = state.project;
	const cardRef = useRef<HTMLDivElement | null>(null);
	const primaryRef = useRef<HTMLButtonElement | null>(null);
	const [error, setError] = useState<string | undefined>(undefined);
	const { closing, requestClose } = useDialogPresence(() => undefined);

	// 安全决策弹窗：打开即聚焦主操作，Tab 在三个选项间循环，Escape 视为不信任。
	useEffect(() => {
		if (project === undefined) return;
		primaryRef.current?.focus();
		const previous = document.activeElement as HTMLElement | null;
		const onKeyDown = (event: KeyboardEvent): void => {
			if (event.key === "Escape") {
				event.preventDefault();
				void deny();
				return;
			}
			if (event.key !== "Tab" || cardRef.current === null) return;
			const items = [...cardRef.current.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
			if (items.length === 0) return;
			const index = items.indexOf(document.activeElement as HTMLButtonElement);
			const next = event.shiftKey ? (index <= 0 ? items.length - 1 : index - 1) : (index + 1) % items.length;
			event.preventDefault();
			items[next]?.focus();
		};
		window.addEventListener("keydown", onKeyDown);
		return () => {
			window.removeEventListener("keydown", onKeyDown);
			previous?.focus();
		};
	}, [project]);
	if (project === undefined) return <></>;
	/** 信任操作失败显示在卡片内：信任门是模态遮罩，会话提示会被它挡住。 */
	const accept = async (remember: boolean): Promise<void> => {
		setError(undefined);
		try {
			const trust = await call(window.moros.trustAccept(remember));
			requestClose(() => {
				dispatch({ type: "trust", trust });
				void call(window.moros.modelsList()).then((models) => dispatch({ type: "models", models }));
			});
		} catch (cause) {
			setError(errorMessage(cause));
		}
	};
	const deny = async (): Promise<void> => {
		setError(undefined);
		try {
			const trust = await call(window.moros.trustDeny());
			requestClose(() => {
				dispatch({ type: "trust", trust });
				void call(window.moros.modelsList()).then((models) => dispatch({ type: "models", models }));
			});
		} catch (cause) {
			setError(errorMessage(cause));
		}
	};
	return (
		<div className={`trust-overlay ${closing ? "is-closing" : ""}`}>
			<div
				className={`trust-card ${closing ? "is-closing" : ""}`}
				role="dialog"
				aria-modal="true"
				aria-label={t("信任此文件夹？")}
				ref={cardRef}
			>
				<div className="modal-head trust-heading">
					<span className="trust-icon">
						<ShieldAlertIcon size={20} />
					</span>
					<h2>{t("信任此文件夹？")}</h2>
				</div>
				<p className="trust-intro">
					{t("Moros 和已启用的技能可以读写所列文件夹，并运行相关代码和命令。请仅信任来源可靠的文件夹。")}
				</p>
				<div className="trust-path">
					<FolderIcon size={15} />
					<span>{project.root}</span>
				</div>
				{project.trust.files.length > 0 ? (
					<>
						<div className="trust-files-hint">{t("将加载的工作区文件")}</div>
						<ul className="trust-files">
							{project.trust.files.map((file) => (
								<li key={file} title={file}>
									{fileName(displayPath(file))}
								</li>
							))}
						</ul>
					</>
				) : null}
				<p className="trust-warning">
					{t(
						"信任后，工作区配置、工作区技能与 AGENTS.md 会生效；具体操作仍受审批档位与策略约束。可随时在设置中取消信任。",
					)}
				</p>
				{error !== undefined ? (
					<div className="inline-notice notice-error" role="alert">
						<CircleAlertIcon size={13} />
						<span>{error}</span>
					</div>
				) : null}
				<div className="trust-actions">
					<button className="primary-button" ref={primaryRef} onClick={() => void accept(true)}>
						{t("信任并继续")}
					</button>
					<button className="ghost-button" onClick={() => void accept(false)}>
						{t("仅本次信任")}
					</button>
					<button className="danger-button" onClick={() => void deny()}>
						{t("不信任")}
					</button>
				</div>
			</div>
		</div>
	);
}

export function ReviewModal(): JSX.Element {
	const { state, dispatch } = useApp();
	const t = useT();
	const review = state.review;
	if (review === undefined) return <></>;
	return (
		<Modal className="review-modal" title={t("只读审查")} onClose={() => dispatch({ type: "clear-review" })}>
			{review.state === "running" ? (
				<div className="review-running">
					<span className="spinner" />
					<span>{t("审查子代理运行中…")}</span>
				</div>
			) : review.state === "error" ? (
				<div className="inline-notice notice-error">{review.error}</div>
			) : (
				<Markdown text={review.report ?? ""} />
			)}
		</Modal>
	);
}

/** 右侧面板左缘拖拽手柄：拖动即时更新宽度，松手时持久化（与侧栏手柄行为一致）。 */
export function PanelResizeHandle({
	width,
	dispatch,
	maxWidth = MAX_PANEL_WIDTH,
}: {
	readonly width: number;
	readonly dispatch: Dispatch<Action>;
	readonly maxWidth?: number;
}): JSX.Element {
	const t = useT();
	const [dragging, setDragging] = useState(false);
	const startX = useRef(0);
	const startWidth = useRef(width);
	const latestWidth = useRef(width);

	const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (event.button !== 0) return;
		event.preventDefault();
		event.currentTarget.setPointerCapture(event.pointerId);
		startX.current = event.clientX;
		startWidth.current = width;
		latestWidth.current = width;
		setDragging(true);
		document.documentElement.classList.add("is-resizing-panel");
	};

	const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (!dragging) return;
		// 面板在右侧：向左拖（clientX 减小）应加宽，故用差值取反。
		const next = Math.max(
			MIN_PANEL_WIDTH,
			Math.min(Math.max(MIN_PANEL_WIDTH, maxWidth), startWidth.current - (event.clientX - startX.current)),
		);
		latestWidth.current = next;
		dispatch({ type: "panel-width", width: next });
	};

	const finish = (event: ReactPointerEvent<HTMLDivElement>): void => {
		if (!dragging) return;
		event.currentTarget.releasePointerCapture(event.pointerId);
		setDragging(false);
		document.documentElement.classList.remove("is-resizing-panel");
		void call(window.moros.panelSetWidth(latestWidth.current)).catch((error: unknown) => {
			console.warn(`[moros] 无法保存面板宽度：${errorMessage(error)}`);
		});
	};

	return (
		<div
			className={`panel-resize-handle ${dragging ? "is-dragging" : ""}`}
			role="separator"
			aria-orientation="vertical"
			aria-label={t("调整面板宽度")}
			onPointerDown={onPointerDown}
			onPointerMove={onPointerMove}
			onPointerUp={finish}
			onPointerCancel={finish}
		/>
	);
}

/**
 * 稳定回调：每次渲染把最新闭包写进 ref，对外始终返回同一个函数引用。
 *
 * 会话视图对象在流式输出时每个 token 都会换新，依赖它的回调若用 useCallback([current])
 * 会同步换引用，让 memo 化的历史回合全部失效；这里只让真正调用时读到最新值。
 */
export function useStableCallback<Args extends readonly unknown[], Result>(
	callback: (...args: Args) => Result,
): (...args: Args) => Result {
	const latest = useRef(callback);
	useEffect(() => {
		latest.current = callback;
	});
	return useCallback((...args: Args) => latest.current(...args), []);
}
