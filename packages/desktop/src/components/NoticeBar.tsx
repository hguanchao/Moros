import { useState, type JSX } from "react";

import { CircleAlertIcon, XIcon } from "./Icons.tsx";
import { Modal } from "./Modal.tsx";
import { useT } from "../i18n/index.tsx";
import { runErrorHeadline } from "../shared/run-error.ts";
import type { InlineNotice, RunError } from "../store/state.tsx";

/**
 * 输入框上方的提示区：操作错误（会话内联提示的 error 档） + 最近一次运行错误条。
 *
 * 显示分区：操作错误与运行错误贴输入框显示、可逐条关闭——需要处理的动作就在视线焦点处；
 * 过程性警告留在对话流末尾（chat-notices），不在两处重复。运行错误按「状态码 → 上游错误
 * 类型 → 消息特征」给出一句话标题，详情按钮打开弹窗展示状态码、请求路由与完整消息。
 */
export function NoticeBar({
	error,
	notices,
	request,
	onRetry,
	onSwitchModel,
	onDismissError,
	onDismissNotice,
}: {
	readonly error: RunError | undefined;
	readonly notices: readonly InlineNotice[];
	/** 失败请求的路由信息，来自最近一条 llm.request 事件。 */
	readonly request?:
		| {
				readonly provider?: string;
				readonly model?: string;
				readonly endpoint?: string;
		  }
		| undefined;
	readonly onRetry: () => void;
	readonly onSwitchModel: () => void;
	readonly onDismissError: () => void;
	/** 关闭一条会话内联提示（按文本定位）。 */
	readonly onDismissNotice: (text: string) => void;
}): JSX.Element | null {
	const t = useT();
	const [detailsOpen, setDetailsOpen] = useState(false);
	if (error === undefined && notices.length === 0) return null;
	const headline =
		error === undefined
			? ""
			: error.source === "llm"
				? t(
						runErrorHeadline({
							message: error.text,
							...(error.status === undefined ? {} : { status: error.status }),
							...(error.type === undefined ? {} : { errorType: error.type }),
						}),
					)
				: error.text;
	// 标题后接上游错误消息（冒号分隔）；错误类型只放进详情弹窗。
	const detail = error === undefined || error.source !== "llm" ? undefined : error.text;
	return (
		<div className="notice-bar">
			{notices.map((notice, index) => (
				<div className={`inline-notice notice-${notice.tone}`} key={`notice-${index}`}>
					<CircleAlertIcon size={13} />
					<span>{notice.text}</span>
					<button
						type="button"
						className="icon-button icon-close"
						aria-label={t("关闭错误提示")}
						onClick={() => onDismissNotice(notice.text)}
					>
						<XIcon size={12} />
					</button>
				</div>
			))}
			{error === undefined ? null : (
				<div className="inline-notice notice-error" role="alert">
					<CircleAlertIcon size={13} />
					<span className="notice-bar-text">
						<span className="notice-bar-headline">{headline}</span>
						{detail === undefined ? null : <span className="notice-bar-detail">：{detail}</span>}
					</span>
					<div className="notice-bar-actions">
						{error.retry ? (
							<button type="button" className="ghost-button small" onClick={onRetry}>
								{t("重试")}
							</button>
						) : null}
						{error.switchModel ? (
							<button type="button" className="ghost-button small" onClick={onSwitchModel}>
								{t("切换模型")}
							</button>
						) : null}
						<button type="button" className="ghost-button small" onClick={() => setDetailsOpen(true)}>
							{t("详情")}
						</button>
					</div>
					<button
						type="button"
						className="icon-button icon-close"
						aria-label={t("关闭错误提示")}
						onClick={onDismissError}
					>
						<XIcon size={12} />
					</button>
				</div>
			)}
			{detailsOpen && error !== undefined ? (
				<Modal
					className="error-details-modal"
					title={t("错误详情")}
					onClose={() => setDetailsOpen(false)}
					footer={(close) => (
						<button type="button" className="ghost-button" onClick={close}>
							{t("关闭")}
						</button>
					)}
				>
					<ErrorDetailsBody error={error} request={request} />
				</Modal>
			) : null}
		</div>
	);
}

/** 错误详情主体：状态码、失败请求的路由、完整错误消息；便于用户定位是哪一次请求出的问题。 */
export function ErrorDetailsBody({
	error,
	request,
}: {
	readonly error: RunError;
	readonly request?: { readonly provider?: string; readonly model?: string; readonly endpoint?: string } | undefined;
}): JSX.Element {
	const t = useT();
	return (
		<div className="error-details-body">
			{error.status === undefined ? null : (
				<div className="error-detail-row">
					<span>{t("状态码")}</span>
					<code>{error.status}</code>
				</div>
			)}
			{request?.provider === undefined ? null : (
				<div className="error-detail-row">
					<span>{t("供应商")}</span>
					<code>{request.provider}</code>
				</div>
			)}
			{request?.model === undefined ? null : (
				<div className="error-detail-row">
					<span>{t("模型")}</span>
					<code>{request.model}</code>
				</div>
			)}
			{request?.endpoint === undefined ? null : (
				<div className="error-detail-row">
					<span>{t("请求地址")}</span>
					<code>{request.endpoint}</code>
				</div>
			)}
			<div className="error-detail-row is-block">
				<span>{t("错误信息")}</span>
				<pre>{error.text}</pre>
			</div>
		</div>
	);
}
