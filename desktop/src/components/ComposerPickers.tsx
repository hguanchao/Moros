import { useEffect, useState, type JSX } from "react";

import type { SessionView } from "../shared/contract.ts";
import { Modal } from "./Modal.tsx";
import { effortText } from "../utils/labels.ts";
import { Dropdown, type DropdownOption } from "./Dropdown.tsx";
import {
	ChevronLeftIcon,
	FolderIcon,
	GlobeIcon,
	LightbulbIcon,
	PlugIcon,
	PointerIcon,
	ShieldAlertIcon,
	ShieldCheckIcon,
	TerminalIcon,
} from "./Icons.tsx";
import { useApp } from "../store/state.tsx";
import { useT, t as tr } from "../i18n/index.tsx";

/**
 * 完全访问权限的二次确认弹窗：列出高风险能力并要求显式勾选后确认。
 * 用 portal 挂到 body，避免被输入栏的层叠上下文裁切。
 */
export function YoloConfirmModal({
	onCancel,
	onConfirm,
}: {
	readonly onCancel: () => void;
	readonly onConfirm: () => void;
}): JSX.Element {
	const t = useT();
	const [acknowledged, setAcknowledged] = useState(false);
	return (
		<Modal
			className="rename-dialog yolo-dialog"
			title={t("允许 Moros 使用完全访问？")}
			icon={<ShieldAlertIcon size={18} />}
			headClassName="yolo-head"
			onClose={onCancel}
			footer={(close) => (
				<>
					<button className="ghost-button" autoFocus onClick={close}>
						{t("取消")}
					</button>
					<button
						className="danger-button"
						disabled={!acknowledged}
						onClick={() => {
							onConfirm();
							close();
						}}
					>
						{t("确认")}
					</button>
				</>
			)}
		>
			<p className="yolo-intro">
				{t("开启后，Agent 可在当前设备上直接执行高权限操作，包括文件处理、命令执行和联网访问。主要范围包括：")}
			</p>
			<div className="yolo-scope-card">
				<div className="yolo-scope-row">
					<FolderIcon size={16} />
					<div>
						<strong>{t("文件和文件夹")}</strong>
						<span>{t("查看、新建、更新或移除工作区内外的文件与文件夹")}</span>
					</div>
				</div>
				<div className="yolo-scope-row">
					<TerminalIcon size={16} />
					<div>
						<strong>{t("Shell 命令")}</strong>
						<span>{t("可直接执行终端命令、安装依赖、改动系统设置")}</span>
					</div>
				</div>
				<div className="yolo-scope-row">
					<GlobeIcon size={16} />
					<div>
						<strong>{t("互联网和已连接的应用")}</strong>
						<span>{t("打开网页、传输数据，并调用已启用的 MCP 工具或连接应用")}</span>
					</div>
				</div>
			</div>
			<p className="yolo-warning">
				{t("请只在信任当前任务和上下文时开启；该权限可能增加敏感数据暴露、误操作或提示注入风险，可随时关闭。")}
			</p>
			<label className="discover-check yolo-confirm-check">
				<input type="checkbox" checked={acknowledged} onChange={(event) => setAcknowledged(event.target.checked)} />
				<span>{t("我已知晓风险，愿意自行承担数据安全责任")}</span>
			</label>
		</Modal>
	);
}

const EFFORT_VALUES: readonly SessionView["effort"][] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

function effortDescription(effort: SessionView["effort"], t: (source: string) => string): string {
	switch (effort) {
		case "off":
			return t("关闭推理，速度最快");
		case "minimal":
			return t("少量推理，响应更快");
		case "low":
			return t("较少推理，节省额度");
		case "medium":
			return t("平衡速度与推理深度");
		case "high":
			return t("更多推理，适合复杂任务");
		case "xhigh":
			return t("深度推理，耗时更长");
		case "max":
			return t("使用额度消耗更快");
	}
}

/**
 * 模型与推理强度合并菜单：两级。第一级选供应商，第二级选模型与推理强度。
 * 已选模型时默认直接落在它的供应商上（模型列表 + 强度），切换供应商才需要多走一级；
 * 未选模型或供应商已失效时从供应商列表开始。选模型保持菜单开启（可继续选强度），选强度后关闭。
 */
export function ModelEffortPicker({
	model,
	effort,
	disabled,
	onModelChange,
	onEffortChange,
}: {
	readonly model: SessionView["model"];
	readonly effort: SessionView["effort"];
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
	// 触发按钮显示模型名称（无名称回退 ID）；悬停提示才展示供应商 + 模型 ID + 推理强度。
	const modelLabel = model === undefined ? t("选择模型") : (selectedEntry?.name ?? model.model);
	const tooltipLabel =
		model === undefined ? t("模型与推理强度") : `[${model.provider}] ${model.model} · ${effortLabel(effort)}`;
	const title = providers.length === 0 ? t("暂无可用供应商，请先在设置中添加") : tooltipLabel;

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
		description: effortDescription(value, t),
		group: t("推理强度"),
		layout: "slider",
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
			scrollableGroup={provider === undefined ? t("供应商") : t("模型")}
			menuAlign="right"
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
						{/* 模型不可用或推理关闭时不显示档位，输入框只保留模型名。 */}
						{selectedEntry === undefined || effort === "off" ? null : (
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

export function ApprovalPicker({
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
