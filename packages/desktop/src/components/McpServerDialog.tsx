import { useEffect, useId, useRef, useState, type JSX } from "react";

import type { McpServerDetail, McpServerDraftInput } from "../shared/contract.ts";
import { errorMessage } from "../api/api.ts";
import { formatKeyValueLines, parseArgumentLines, parseKeyValueLines } from "../utils/mcp-form.ts";
import { XIcon } from "./Icons.tsx";
import { useModalFocus } from "../hooks/use-modal-focus.ts";
import { useDialogPresence } from "../hooks/use-dialog-presence.ts";
import { useT } from "../i18n/index.tsx";

type Transport = "stdio" | "http" | "sse";

/**
 * 添加/编辑 MCP server 的对话框。
 * 只采集表单暴露的字段；timeout/disabled 等高级项由 core writer 编辑时原位保留。
 */
export function McpServerDialog({
	open,
	detail,
	onClose,
	onSave,
}: {
	readonly open: boolean;
	/** 编辑目标；缺省为新增。 */
	readonly detail: McpServerDetail | undefined;
	onClose(): void;
	onSave(name: string, draft: McpServerDraftInput): Promise<void>;
}): JSX.Element | null {
	const t = useT();
	const hintId = useId();
	const editing = detail !== undefined;
	const [name, setName] = useState("");
	const [transport, setTransport] = useState<Transport>("stdio");
	const [command, setCommand] = useState("");
	const [args, setArgs] = useState("");
	const [env, setEnv] = useState("");
	const [url, setUrl] = useState("");
	const [headers, setHeaders] = useState("");
	const [error, setError] = useState<string | undefined>(undefined);
	const [saving, setSaving] = useState(false);
	const cardRef = useRef<HTMLDivElement | null>(null);
	const { closing, requestClose } = useDialogPresence(onClose);
	useModalFocus(open, () => requestClose(), cardRef);

	useEffect(() => {
		if (!open) return;
		setName(detail?.name ?? "");
		setTransport(detail?.type ?? "stdio");
		setCommand(detail?.type === "stdio" ? detail.command : "");
		setArgs(detail?.type === "stdio" ? (detail.args ?? []).join("\n") : "");
		setEnv(detail?.type === "stdio" ? formatKeyValueLines(detail.env) : "");
		setUrl(detail !== undefined && detail.type !== "stdio" ? detail.url : "");
		setHeaders(detail !== undefined && detail.type !== "stdio" ? formatKeyValueLines(detail.headers) : "");
		setError(undefined);
		setSaving(false);
	}, [open, detail]);

	if (!open) return null;

	const submit = async (): Promise<void> => {
		if (saving) return;
		const trimmedName = name.trim();
		if (trimmedName.length === 0) {
			setError(t("请填写名称"));
			return;
		}
		let draft: McpServerDraftInput;
		if (transport === "stdio") {
			if (command.trim().length === 0) {
				setError(t("stdio 需要填写启动命令"));
				return;
			}
			const parsed = parseKeyValueLines(env);
			if (!parsed.ok) {
				setError(t("环境变量：{message}", { message: parsed.error }));
				return;
			}
			draft = { type: "stdio", command: command.trim(), args: parseArgumentLines(args), env: parsed.value };
		} else {
			if (url.trim().length === 0) {
				setError(t("http / sse 需要填写地址"));
				return;
			}
			const parsed = parseKeyValueLines(headers);
			if (!parsed.ok) {
				setError(t("请求头：{message}", { message: parsed.error }));
				return;
			}
			draft = { type: transport, url: url.trim(), headers: parsed.value };
		}
		setSaving(true);
		setError(undefined);
		try {
			await onSave(trimmedName, draft);
			requestClose();
		} catch (cause) {
			setError(errorMessage(cause));
		} finally {
			setSaving(false);
		}
	};

	return (
		<div className={`modal-backdrop ${closing ? "is-closing" : ""}`} onClick={() => requestClose()}>
			<div
				ref={cardRef}
				className={`modal discover-modal ${closing ? "is-closing" : ""}`}
				role="dialog"
				aria-modal="true"
				aria-label={editing ? t("编辑 MCP 服务器") : t("添加 MCP 服务器")}
				onClick={(event) => event.stopPropagation()}
			>
				<div className="modal-head">
					<h2>{editing ? t("编辑 MCP 服务器") : t("添加 MCP 服务器")}</h2>
					<button className="icon-button icon-close" aria-label={t("关闭")} onClick={() => requestClose()}>
						<XIcon size={16} />
					</button>
				</div>
				<div className="mcp-dialog-body">
					<label className="mcp-field">
						<span className="detail-label">{t("名称")}</span>
						<input
							className="form-input"
							value={name}
							disabled={editing}
							autoFocus={!editing}
							onChange={(event) => setName(event.target.value)}
							placeholder="docs"
							aria-label={t("服务器名称")}
						/>
						{editing ? <span className="form-hint">{t("编辑时名称不可改")}</span> : null}
					</label>

					<div className="mcp-field">
						<span className="detail-label">{t("传输方式")}</span>
						<div className="mcp-transport-switch" role="group" aria-label={t("传输方式")}>
							{(["stdio", "http", "sse"] as const).map((item) => (
								<button
									key={item}
									type="button"
									className={`settings-tab ${transport === item ? "is-active" : ""}`}
									aria-pressed={transport === item}
									onClick={() => setTransport(item)}
								>
									{item}
								</button>
							))}
						</div>
					</div>

					{transport === "stdio" ? (
						<>
							<label className="mcp-field">
								<span className="detail-label">{t("启动命令")}</span>
								<input
									className="form-input"
									value={command}
									onChange={(event) => setCommand(event.target.value)}
									placeholder="npx"
									aria-label={t("启动命令")}
								/>
							</label>
							<label className="mcp-field">
								<span className="detail-label">
									{t("参数")}
									<span className="text-help" id={`${hintId}-args`}>
										{t("（每行一个）")}
									</span>
								</span>
								<textarea
									className="form-area"
									value={args}
									onChange={(event) => setArgs(event.target.value)}
									rows={3}
									aria-label={t("启动参数")}
									aria-describedby={`${hintId}-args`}
								/>
							</label>
							<label className="mcp-field">
								<span className="detail-label">
									{t("环境变量")}
									<span className="text-help" id={`${hintId}-env`}>
										{t("（KEY=VALUE，每行一个）")}
									</span>
								</span>
								<textarea
									className="form-area"
									value={env}
									onChange={(event) => setEnv(event.target.value)}
									rows={3}
									aria-label={t("环境变量")}
									aria-describedby={`${hintId}-env`}
								/>
							</label>
						</>
					) : (
						<>
							<label className="mcp-field">
								<span className="detail-label">{t("地址")}</span>
								<input
									className="form-input"
									value={url}
									onChange={(event) => setUrl(event.target.value)}
									placeholder="https://example.com/mcp"
									aria-label={t("服务器地址")}
								/>
							</label>
							<label className="mcp-field">
								<span className="detail-label">
									{t("请求头")}
									<span className="text-help" id={`${hintId}-headers`}>
										{t("（KEY=VALUE，每行一个）")}
									</span>
								</span>
								<textarea
									className="form-area"
									value={headers}
									onChange={(event) => setHeaders(event.target.value)}
									rows={3}
									aria-label={t("请求头")}
									aria-describedby={`${hintId}-headers`}
								/>
							</label>
						</>
					)}

					{error === undefined ? null : <div className="inline-notice notice-error">{error}</div>}
				</div>
				<div className="modal-actions">
					<button className="ghost-button" onClick={() => requestClose()}>
						{t("取消")}
					</button>
					<button className="primary-button" disabled={saving} onClick={() => void submit()}>
						{saving ? t("保存中…") : editing ? t("保存") : t("添加")}
					</button>
				</div>
			</div>
		</div>
	);
}
