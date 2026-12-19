import { type JSX } from "react";

import type { SettingsPatch, SettingsSnapshot } from "@moros/core/config/settings.ts";

import { Dropdown } from "../../components/Dropdown.tsx";

import { MonitorIcon, MoonIcon, SunIcon } from "../../components/Icons.tsx";
import { NumberStepper, SettingsCard, SettingsRow, SettingsSection } from "./primitives.tsx";

import { useT } from "../../i18n/index.tsx";

export function AppearanceSettings({
	settings,
	onUpdate,
}: {
	readonly settings: SettingsSnapshot;
	readonly onUpdate: (patch: SettingsPatch, message?: string) => Promise<SettingsSnapshot | undefined>;
}): JSX.Element {
	const t = useT();
	const ui = settings.config.ui;
	return (
		<>
			<SettingsSection title={t("外观与字体")} description={t("调整界面配色、文字大小与渲染缩放。")}>
				<SettingsCard>
					<SettingsRow
						label={t("颜色主题")}
						description={t("选择浅色、深色，或随系统外观自动切换。")}
						control={
							<Dropdown
								value={ui.theme}
								options={[
									{ value: "auto", label: t("系统"), icon: <MonitorIcon size={14} /> },
									{ value: "light", label: t("浅色"), icon: <SunIcon size={14} /> },
									{ value: "dark", label: t("深色"), icon: <MoonIcon size={14} /> },
								]}
								onChange={(theme) => {
									void onUpdate({ ui: { theme: theme as "auto" | "light" | "dark" } }, t("主题已更新"));
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("界面字号")}
						description={t("以像素为单位，仅缩放文字；图标与布局尺寸不变。")}
						control={
							<NumberStepper
								value={ui.fontSize}
								min={12}
								max={20}
								suffix="px"
								onChange={(parsed) => void onUpdate({ ui: { fontSize: parsed } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection title={t("工作步骤与视图")} description={t("控制对话流中工具调用细节的展示程度。")}>
				<SettingsCard>
					<SettingsRow
						label={t("工作步骤展示")}
						description={t("选择希望看到多少工具调用细节。")}
						control={
							<Dropdown
								value={ui.workStepDetail}
								options={[
									{ value: "minimal", label: t("简洁") },
									{ value: "standard", label: t("标准") },
									{ value: "detailed", label: t("详细") },
									{ value: "full", label: t("全部细节") },
								]}
								onChange={(value) => {
									void onUpdate(
										{ ui: { workStepDetail: value as "minimal" | "standard" | "detailed" | "full" } },
										t("工作步骤展示已更新"),
									);
								}}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>
		</>
	);
}
