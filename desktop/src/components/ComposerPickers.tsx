import { useMemo, useState, type JSX } from "react";

import type { SessionView } from "../shared/contract.ts";
import { Modal } from "./Modal.tsx";
import { Dropdown } from "./Dropdown.tsx";
import { EffortSliderButton } from "./EffortSlider.tsx";
import { ModelPickerButton } from "./ModelPicker.tsx";
import {
	FolderIcon,
	GlobeIcon,
	LightbulbIcon,
	PointerIcon,
	ShieldAlertIcon,
	ShieldCheckIcon,
	TerminalIcon,
} from "./Icons.tsx";
import { useApp } from "../store/state.tsx";
import { useT, t as tr } from "../i18n/index.tsx";
import { effortStepsForModel } from "../utils/model.ts";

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

/**
 * 模型与思考强度胶囊（Loopline 1:1）：拆成两个独立入口——模型胶囊打开 Scalable Model Picker，
 * 思考强度胶囊打开 Loopline Effort Slider 浮层；档位少于两档的模型不显示强度入口。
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
	const steps = useMemo(() => effortStepsForModel(state.models, model), [state.models, model]);
	return (
		<>
			<ModelPickerButton model={model} disabled={disabled} onModelChange={onModelChange} />
			<EffortSliderButton effort={effort} steps={steps} disabled={disabled} onEffortChange={onEffortChange} />
		</>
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
