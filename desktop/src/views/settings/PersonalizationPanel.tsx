import { type JSX } from "react";

import type { UserInstructionsSnapshot } from "../../shared/contract.ts";

import { CopyIcon } from "../../components/Icons.tsx";
import { SettingsSection } from "./primitives.tsx";

import { useT } from "../../i18n/index.tsx";
import { instructionContentChanged } from "../../utils/user-instructions.ts";

export function PersonalizationPanel({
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
			description={t("这些规则会用于本机之后开始的所有回合。工作区级 AGENTS.md 仍受工作区信任设置控制。")}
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
					{t("取消")}
				</button>
				<button
					className="primary-button"
					disabled={!changed || saving || loading || !canEdit || maxBytes === 0 || bytes > maxBytes}
					onClick={onSave}
				>
					{saving ? t("保存中…") : t("保存")}
				</button>
			</div>
		</SettingsSection>
	);
}
