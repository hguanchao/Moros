import { type JSX } from "react";

import type { SettingsPatch, SettingsSnapshot } from "@moros/core/config/settings.ts";

import { Dropdown } from "../../components/Dropdown.tsx";

import { MonitorIcon, MoonIcon, SunIcon } from "../../components/Icons.tsx";
import { NumberStepper, SettingsCard, SettingsRow, SettingsSection, Toggle } from "./primitives.tsx";

import { useT } from "../../i18n/index.tsx";

export function AppearanceSettings({
	settings,
	onUpdate,
	resolvedTheme,
}: {
	readonly settings: SettingsSnapshot;
	readonly onUpdate: (patch: SettingsPatch, message?: string) => Promise<SettingsSnapshot | undefined>;
	readonly resolvedTheme: "light" | "dark";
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

			<SettingsSection
				title={t("工作步骤与视图")}
				description={t("控制对话流中工具调用细节、步骤折叠行为与代码工作视图。")}
			>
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
					<SettingsRow
						label={t("工作步骤收起时机")}
						description={t("选择何时自动收起工作步骤。")}
						control={
							<Dropdown
								value={ui.collapseTiming === "afterToolCall" ? "immediately" : ui.collapseTiming}
								options={[
									{ value: "never", label: t("不自动收起") },
									{ value: "immediately", label: t("工具完成后") },
									{ value: "afterAnswer", label: t("回答结束后") },
								]}
								onChange={(value) => {
									void onUpdate(
										{
											ui: {
												collapseTiming: value as "never" | "immediately" | "afterAnswer",
											},
										},
										t("收起时机已更新"),
									);
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("收起后显示的回复")}
						description={t("工作步骤收起后，保留哪些助手回复。")}
						control={
							<Dropdown
								value={ui.collapsedReplies === "key" ? "last" : ui.collapsedReplies}
								options={[
									{ value: "all", label: t("全部回复") },
									{ value: "last", label: t("仅最后一条") },
									{ value: "none", label: t("无") },
								]}
								onChange={(value) => {
									void onUpdate({ ui: { collapsedReplies: value as "all" | "last" | "none" } }, t("收起后回复已更新"));
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("显示代码工作视图")}
						description={t("开启后，在工作台显示轨迹与本轮代码差异入口，可切换 Agent 预设。")}
						control={
							<Toggle
								checked={ui.codeWorkspace}
								onChange={(checked) => {
									void onUpdate({ ui: { codeWorkspace: checked } }, t("代码工作视图已更新"));
								}}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection title={t("编辑器")} description={t("代码区的配色与排版，独立于界面字号设置。")}>
				<SettingsCard>
					<SettingsRow
						label={t("浅色代码主题")}
						description={t("浅色外观下代码与语法高亮采用的配色。")}
						control={
							<Dropdown
								value={ui.codeThemeLight}
								options={CODE_THEME_LIGHT_OPTIONS}
								onChange={(value) => {
									void onUpdate(
										{ ui: { codeThemeLight: value as "github-light" | "one-light" } },
										t("浅色代码主题已更新"),
									);
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("深色代码主题")}
						description={t("深色外观下代码与语法高亮采用的配色。")}
						control={
							<Dropdown
								value={ui.codeThemeDark}
								options={CODE_THEME_DARK_OPTIONS}
								onChange={(value) => {
									void onUpdate(
										{ ui: { codeThemeDark: value as "github-dark" | "one-dark" } },
										t("深色代码主题已更新"),
									);
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("显示行号")}
						description={t("在代码内容、文件预览与差异视图中显示行号。")}
						control={
							<Toggle
								checked={ui.codeLineNumbers}
								onChange={(checked) => {
									void onUpdate({ ui: { codeLineNumbers: checked } }, t("行号设置已更新"));
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("自动换行")}
						description={t("超出可视宽度的代码行自动折行；差异视图始终不换行以保留对齐。")}
						control={
							<Toggle
								checked={ui.codeWrap}
								onChange={(checked) => {
									void onUpdate({ ui: { codeWrap: checked } }, t("自动换行已更新"));
								}}
							/>
						}
					/>
					<SettingsRow
						label={t("代码字号")}
						description={t("代码块、文件预览与差异视图的默认字号。")}
						control={
							<NumberStepper
								value={ui.codeFontSize}
								min={11}
								max={18}
								suffix="px"
								onChange={(parsed) => void onUpdate({ ui: { codeFontSize: parsed } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection title={t("主题预览")} description={t("并排预览浅色与深色代码主题，当前生效的主题会标注出来。")}>
				<div className="code-preview-grid">
					<CodePreview title={t("浅色预览")} themeId={ui.codeThemeLight} current={resolvedTheme === "light"} />
					<CodePreview title={t("深色预览")} themeId={ui.codeThemeDark} current={resolvedTheme === "dark"} />
				</div>
			</SettingsSection>
		</>
	);
}

const CODE_THEME_LIGHT_OPTIONS = [
	{ value: "github-light", label: "GitHub Light" },
	{ value: "one-light", label: "One Light" },
] as const;

const CODE_THEME_DARK_OPTIONS = [
	{ value: "github-dark", label: "GitHub Dark" },
	{ value: "one-dark", label: "One Dark" },
] as const;

const CODE_THEME_LABELS: Readonly<Record<string, string>> = {
	"github-light": "GitHub Light",
	"one-light": "One Light",
	"github-dark": "GitHub Dark",
	"one-dark": "One Dark",
};

function CodePreview({
	title,
	themeId,
	current,
}: {
	readonly title: string;
	readonly themeId: string;
	readonly current: boolean;
}): JSX.Element {
	const t = useT();
	return (
		<div className={`code-preview ${current ? "is-current" : ""}`}>
			<div className="code-preview-head">
				<div>
					<div className="code-preview-title">{title}</div>
					<div className="code-preview-theme">{CODE_THEME_LABELS[themeId] ?? themeId}</div>
				</div>
				<span className={`code-preview-badge ${current ? "is-current" : ""}`}>
					{current ? t("当前生效") : t("备选")}
				</span>
			</div>
			<pre className="code-preview-code" data-code-theme={themeId}>
				<code>
					<span className="tok-key">const</span> themePreview: <span className="tok-type">ThemeConfig</span> = {"{"}
					{"\n"} surfaces: <span className="tok-string">"sidebar"</span>,{"\n"} accent:{" "}
					<span className="tok-string">"#3390FF"</span>,{"\n"} contrast: <span className="tok-number">45</span>,{"\n"}
					{"}"};
				</code>
			</pre>
		</div>
	);
}
