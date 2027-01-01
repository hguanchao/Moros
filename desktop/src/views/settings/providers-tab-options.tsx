import type { JSX, ReactNode } from "react";

import type { ModelCapability, ModelInputType, ProviderView } from "@moros/core";
import type { MultiSelectOption } from "../../components/MultiSelect.tsx";
import { FileTextIcon, HelpCircleIcon, ImageIcon, VideoIcon } from "../../components/Icons.tsx";
import type { ReasoningLevel } from "./providers-model.ts";
import { t as tr, type Translate } from "../../i18n/index.tsx";

export const API_OPTIONS: ReadonlyArray<readonly [ProviderView["api"], string]> = [
	["anthropic-messages", "Anthropic Messages (/v1/messages)"],
	["chat-completions", "OpenAI Chat Completions (/v1/chat/completions)"],
	["responses", "OpenAI Responses (/v1/responses)"],
	["google-generative-ai", "Google Gemini (/v1beta/models)"],
];

export interface ModelPreset {
	readonly label: string;
	readonly value: number;
}

export const CONTEXT_WINDOW_PRESETS: readonly ModelPreset[] = [
	{ label: "64K", value: 64 * 1024 },
	{ label: "256K", value: 256 * 1024 },
	{ label: "500K", value: 500 * 1024 },
	{ label: "1M", value: 1024 * 1024 },
];

export const MAX_TOKEN_PRESETS: readonly ModelPreset[] = [
	{ label: "64K", value: 64 * 1024 },
	{ label: "128K", value: 128 * 1024 },
	{ label: "256K", value: 256 * 1024 },
	{ label: "384K", value: 384 * 1024 },
];

export interface ModelInputOption extends MultiSelectOption {
	readonly value: ModelInputType;
}

export interface ModelCapabilityOption extends MultiSelectOption {
	readonly value: ModelCapability;
}

export const modelInputOptions = (t: Translate): readonly ModelInputOption[] => [
	{ value: "text", label: t("文本"), locked: true },
	{ value: "image", label: t("图片") },
	{ value: "video", label: t("视频") },
	{ value: "pdf", label: "PDF" },
];

export const modelCapabilityOptions = (t: Translate): readonly ModelCapabilityOption[] => [
	{ value: "structured-output", label: t("结构化输出") },
	{ value: "web-search", label: t("原生联网搜索") },
	{ value: "mid-conversation-system", label: t("对话中系统消息") },
];

export const reasoningOptions = (
	t: Translate,
): readonly { readonly value: ReasoningLevel; readonly label: string }[] => [
	{ value: "minimal", label: t("最低") },
	{ value: "low", label: t("低") },
	{ value: "medium", label: t("中") },
	{ value: "high", label: t("高") },
	{ value: "xhigh", label: t("极高") },
	{ value: "max", label: t("最高") },
];

/** 额外输入类型的图标与提示文本；文本为固有能力不在此列。 */
export function inputTypeIcon(type: ModelInputType): { icon: JSX.Element; label: string } | undefined {
	if (type === "image") return { icon: <ImageIcon size={16} />, label: tr("支持图片") };
	if (type === "video") return { icon: <VideoIcon size={16} />, label: tr("支持视频") };
	if (type === "pdf") return { icon: <FileTextIcon size={16} />, label: tr("支持 PDF") };
	return undefined;
}

/** 字段标签 + 问号提示：悬停或键盘聚焦时由全局 Tooltip 显示说明。 */
export function FieldLabel({ children, hint }: { readonly children: ReactNode; readonly hint: string }): JSX.Element {
	return (
		<span className="prov-field-label">
			{children}
			<span
				className="prov-field-help"
				tabIndex={0}
				role="img"
				aria-label={hint}
				data-tooltip={hint}
				data-tooltip-tone="help"
				onClick={(event) => event.preventDefault()}
			>
				<HelpCircleIcon size={13} />
			</span>
		</span>
	);
}

/** 模型容量预设：单选后把对应 Token 数写入输入框，自定义数值仍可直接编辑。 */
export function ModelPresetOptions({
	name,
	ariaLabel,
	value,
	presets,
	onChange,
}: {
	readonly name: string;
	readonly ariaLabel: string;
	readonly value: string;
	readonly presets: readonly ModelPreset[];
	readonly onChange: (value: string) => void;
}): JSX.Element {
	const numeric = Number(value);
	return (
		<div className="prov-preset-group" role="radiogroup" aria-label={ariaLabel}>
			{presets.map((preset) => {
				const checked = value.trim().length > 0 && numeric === preset.value;
				return (
					<label key={preset.label} className={`prov-preset ${checked ? "is-selected" : ""}`}>
						<input
							type="radio"
							name={name}
							value={preset.value}
							checked={checked}
							onChange={() => onChange(String(preset.value))}
						/>
						<span>{preset.label}</span>
					</label>
				);
			})}
		</div>
	);
}
