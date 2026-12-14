import { useEffect, useId, useRef, useState, type JSX } from "react";

import type { SkillDraftInput } from "../shared/contract.ts";
import { errorMessage } from "../api/api.ts";
import { XIcon } from "./Icons.tsx";
import { useModalFocus } from "../hooks/use-modal-focus.ts";
import { useDialogPresence } from "../hooks/use-dialog-presence.ts";
import { useT } from "../i18n/index.tsx";

/** 新增用户技能的对话框；技能只能加到 ~/.moros/skills，后端做目录约束。 */
export function SkillDialog({
	open,
	onClose,
	onSave,
}: {
	readonly open: boolean;
	onClose(): void;
	onSave(draft: SkillDraftInput): Promise<void>;
}): JSX.Element | null {
	const t = useT();
	const hintId = useId();
	const [name, setName] = useState("");
	const [description, setDescription] = useState("");
	const [body, setBody] = useState("");
	const [error, setError] = useState<string | undefined>(undefined);
	const [saving, setSaving] = useState(false);
	const cardRef = useRef<HTMLDivElement | null>(null);
	const { closing, requestClose } = useDialogPresence(onClose);
	useModalFocus(open, () => requestClose(), cardRef);

	useEffect(() => {
		if (!open) return;
		setName("");
		setDescription("");
		setBody("");
		setError(undefined);
		setSaving(false);
	}, [open]);

	if (!open) return null;

	const submit = async (): Promise<void> => {
		if (saving) return;
		if (name.trim().length === 0) {
			setError(t("请填写技能名（小写字母、数字、连字符）"));
			return;
		}
		if (body.trim().length === 0) {
			setError(t("指令正文不能为空"));
			return;
		}
		setSaving(true);
		setError(undefined);
		try {
			await onSave({ name: name.trim(), description: description.trim(), body });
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
				aria-label={t("添加技能")}
				onClick={(event) => event.stopPropagation()}
			>
				<div className="modal-head">
					<h2>{t("添加技能")}</h2>
					<button className="icon-button icon-close" aria-label={t("关闭")} onClick={() => requestClose()}>
						<XIcon size={16} />
					</button>
				</div>
				<div className="mcp-dialog-body">
					<label className="mcp-field">
						<span className="detail-label">
							{t("技能名")}
							<span className="text-help" id={`${hintId}-name`}>
								{t("（kebab-case）")}
							</span>
						</span>
						<input
							className="form-input"
							value={name}
							autoFocus
							onChange={(event) => setName(event.target.value)}
							placeholder="deploy-docs"
							aria-label={t("技能名")}
							aria-describedby={`${hintId}-name`}
						/>
					</label>
					<label className="mcp-field">
						<span className="detail-label">{t("一句话描述")}</span>
						<input
							className="form-input"
							value={description}
							onChange={(event) => setDescription(event.target.value)}
							placeholder={t("这个技能在什么场景下使用")}
							aria-label={t("技能描述")}
						/>
					</label>
					<label className="mcp-field">
						<span className="detail-label">
							{t("指令正文")}
							<span className="text-help" id={`${hintId}-body`}>
								{t("（Markdown）")}
							</span>
						</span>
						<textarea
							className="form-area"
							value={body}
							onChange={(event) => setBody(event.target.value)}
							rows={12}
							aria-label={t("指令正文")}
							aria-describedby={`${hintId}-body`}
						/>
					</label>
					{error === undefined ? null : <div className="inline-notice notice-error">{error}</div>}
				</div>
				<div className="modal-actions">
					<button className="ghost-button" onClick={() => requestClose()}>
						{t("取消")}
					</button>
					<button className="primary-button" disabled={saving} onClick={() => void submit()}>
						{saving ? t("添加中…") : t("添加")}
					</button>
				</div>
			</div>
		</div>
	);
}
