import { useEffect, useRef, useState, type JSX } from "react";

import type { SettingsPatch, SettingsSnapshot } from "@moros/core/config/settings.ts";

import { call, errorMessage } from "../../api/api.ts";

import { Dropdown } from "../../components/Dropdown.tsx";
import { useSettingsRowLabel } from "../../components/settings-row-label.ts";

import { NumberStepper, SettingsCard, SettingsRow, SettingsSection, Toggle } from "./primitives.tsx";

import { useT, t as tr, type Translate } from "../../i18n/index.tsx";

const APPROVAL_OPTIONS = (
	t: Translate,
): ReadonlyArray<{ readonly value: "ask" | "auto" | "yolo"; readonly label: string }> => [
	{ value: "ask", label: t("每次询问") },
	{ value: "auto", label: t("自动（高危审查）") },
	{ value: "yolo", label: t("不逐条询问") },
];

const CLIENT_IDENTITY_OPTIONS = (
	t: Translate,
): ReadonlyArray<{
	readonly value: "default" | "codex" | "claude-code" | "opencode" | "zcode" | "antigravity";
	readonly label: string;
}> => [
	{ value: "default", label: t("保持默认") },
	{ value: "codex", label: "Codex" },
	{ value: "claude-code", label: "Claude Code" },
	{ value: "opencode", label: "OpenCode" },
	{ value: "zcode", label: "ZCode" },
	{ value: "antigravity", label: "Antigravity" },
];

const NOTIFY_OPTIONS = (
	t: Translate,
): ReadonlyArray<{ readonly value: "auto" | "bell" | "desktop" | "off"; readonly label: string }> => [
	{ value: "auto", label: t("自动") },
	{ value: "bell", label: t("提示音") },
	{ value: "desktop", label: t("桌面通知") },
	{ value: "off", label: t("关闭提醒") },
];

const PROXY_MODE_OPTIONS = (
	t: Translate,
): ReadonlyArray<{
	readonly value: "direct" | "system" | "manual";
	readonly label: string;
}> => [
	{ value: "direct", label: t("直接连接") },
	{ value: "system", label: t("跟随系统") },
	{ value: "manual", label: t("手动配置") },
];

/** 校验函数：返回 undefined 表示合法，否则返回面向用户的错误原因。 */
type FieldValidator = (value: string) => string | undefined;

function validateHttpProxy(value: string): string | undefined {
	if (!value.trim()) return undefined;
	try {
		const url = new URL(value);
		if (url.protocol !== "http:" && url.protocol !== "https:") return tr("仅支持 http / https");
	} catch {
		return tr("URL 格式不正确");
	}
	return undefined;
}

function validateShellPath(value: string): string | undefined {
	const trimmed = value.trim();
	if (trimmed.length === 0) return undefined;
	// 应为可执行文件路径：绝对路径或含路径分隔符；不允许包含空字节。
	if (trimmed.includes("\0")) return tr("路径不合法");
	if (!trimmed.includes("/") && !trimmed.includes("\\")) return tr("需为可执行文件的完整路径");
	return undefined;
}

/** 通用自动保存输入框：本地草稿 + 校验 + 防抖提交；非法值不保存并在失焦时回退。 */
function AutoSaveInput({
	value,
	validate,
	onCommit,
	placeholder,
}: {
	readonly value: string;
	readonly validate: FieldValidator;
	readonly onCommit: (value: string) => void;
	readonly placeholder?: string;
}): JSX.Element {
	const labelId = useSettingsRowLabel();
	const [draft, setDraft] = useState(value);
	const timer = useRef<number | undefined>(undefined);
	useEffect(() => setDraft(value), [value]);
	useEffect(() => () => window.clearTimeout(timer.current), []);
	const error = validate(draft);
	const onChange = (next: string): void => {
		setDraft(next);
		window.clearTimeout(timer.current);
		if (validate(next) !== undefined) return;
		timer.current = window.setTimeout(() => onCommit(next), 500);
	};
	return (
		<div className="validated-input">
			<input
				className={`text-input general-input ${error === undefined ? "" : "is-invalid"}`}
				value={draft}
				placeholder={placeholder}
				aria-labelledby={labelId}
				aria-invalid={error !== undefined}
				onChange={(event) => onChange(event.target.value)}
				onBlur={() => {
					window.clearTimeout(timer.current);
					if (validate(draft) === undefined) onCommit(draft);
					else setDraft(value);
				}}
			/>
			{error === undefined ? null : <span className="validated-input-error">{error}</span>}
		</div>
	);
}

/** 常规页：会话默认行为、运行环境与运行参数；均为用户日常可改的全局默认值。 */
export function GeneralSettings({
	settings,
	onUpdate,
}: {
	readonly settings: SettingsSnapshot;
	readonly onUpdate: (patch: SettingsPatch, message?: string) => Promise<SettingsSnapshot | undefined>;
}): JSX.Element {
	const config = settings.config;
	const t = useT();
	const [diagnostics, setDiagnostics] = useState<string | undefined>(undefined);
	const [diagnosing, setDiagnosing] = useState(false);

	return (
		<>
			<SettingsSection title={t("语言")} description={t("选择界面显示语言；系统默认跟随操作系统。")}>
				<SettingsCard>
					<SettingsRow
						label={t("界面语言")}
						description={t("选择界面显示语言；系统默认跟随操作系统。")}
						control={
							<Dropdown
								value={config.ui.language}
								options={[
									{ value: "auto", label: t("系统默认") },
									{ value: "zh-CN", label: "简体中文" },
									{ value: "en", label: "English" },
								]}
								onChange={(value) => {
									void onUpdate({ ui: { language: value as "auto" | "zh-CN" | "en" } }, t("语言已更新"));
								}}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("默认行为")}
				description={t("新建会话时采用的审批、标题与通知默认值；修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("模型生成会话标题")}
						description={t("关闭时标题直接取首条用户输入的首行；开启后由后台模型调用生成，失败会回退到首行。")}
						control={
							<Toggle
								checked={config.ui.llmTitle === true}
								onChange={(checked) => void onUpdate({ ui: { llmTitle: checked } }, t("标题策略已更新"))}
							/>
						}
					/>
					<SettingsRow
						label={t("审批档位")}
						description={t(
							"工具调用前是否询问：每次询问、自动执行（高危交由审查模型）、不逐条询问（仍保留危险命令拦截与路径沙箱）。",
						)}
						control={
							<Dropdown
								value={config.approval}
								options={APPROVAL_OPTIONS(t).map((option) => ({ value: option.value, label: option.label }))}
								onChange={(value) => void onUpdate({ approval: value as SettingsPatch["approval"] })}
							/>
						}
					/>
					<SettingsRow
						label={t("客户端标识")}
						description={t("调用模型时呈现的 UA；保持默认则不修改供应商 headers，仅用 Moros 默认 UA。")}
						control={
							<Dropdown
								value={config.clientIdentity}
								options={CLIENT_IDENTITY_OPTIONS(t).map((option) => ({ value: option.value, label: option.label }))}
								onChange={(value) => void onUpdate({ clientIdentity: value as SettingsPatch["clientIdentity"] })}
							/>
						}
					/>
					<SettingsRow
						label={t("通知方式")}
						description={t("任务结束时的提醒方式；自动按系统能力选择。")}
						control={
							<Dropdown
								value={config.ui.notify}
								options={NOTIFY_OPTIONS(t).map((option) => ({ value: option.value, label: option.label }))}
								onChange={(value) =>
									void onUpdate({
										ui: { notify: value as "auto" | "bell" | "desktop" | "off" },
									})
								}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection title={t("长期记忆")} description={t("按项目保存偏好、反馈与决策；只注入索引，主题按需读取。")}>
				<SettingsCard>
					<SettingsRow
						label={t("启用长期记忆")}
						description={t("关闭后不注入索引，也不提供记忆工具；已有记忆不会删除。")}
						control={
							<Toggle
								checked={config.memory.enabled}
								onChange={(checked) => void onUpdate({ memory: { enabled: checked } }, t("记忆设置已更新"))}
							/>
						}
					/>
					<SettingsRow
						label={t("写入方式")}
						description={t("增量：定期后台提取；仅显式：模型明确调用记忆工具时写入；关闭：不写入。")}
						control={
							<Dropdown
								value={config.memory.mode}
								options={[
									{ value: "incremental", label: t("增量") },
									{ value: "explicit_only", label: t("仅显式") },
									{ value: "off", label: t("关闭") },
								]}
								onChange={(value) =>
									void onUpdate(
										{ memory: { mode: value as NonNullable<SettingsPatch["memory"]>["mode"] } },
										t("记忆设置已更新"),
									)
								}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("沙箱与并发")}
				description={t("工具执行边界与单次模型步骤的并行上限；修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("沙箱模式")}
						description={t("只读、仅工作区可写或完全访问；完全访问会移除沙箱限制。")}
						control={
							<Dropdown
								value={config.sandbox.mode}
								options={[
									{ value: "read-only", label: t("只读") },
									{ value: "workspace-write", label: t("仅工作区可写") },
									{ value: "full-access", label: t("完全访问") },
								]}
								onChange={(value) =>
									void onUpdate(
										{ sandbox: { mode: value as NonNullable<SettingsPatch["sandbox"]>["mode"] } },
										t("沙箱设置已更新"),
									)
								}
							/>
						}
					/>
					<SettingsRow
						label={t("沙箱后端")}
						description={t("进程级基线、Linux bwrap 或 macOS Seatbelt；系统后端不可用时命令会直接失败。")}
						control={
							<Dropdown
								value={config.sandbox.runner}
								options={[
									{ value: "process", label: t("进程级基线") },
									{ value: "bwrap", label: "bwrap" },
									{ value: "sandbox-exec", label: "Seatbelt" },
								]}
								onChange={(value) =>
									void onUpdate(
										{ sandbox: { runner: value as NonNullable<SettingsPatch["sandbox"]>["runner"] } },
										t("沙箱设置已更新"),
									)
								}
							/>
						}
					/>
					<SettingsRow
						label={t("并行工具上限")}
						description={t("单个模型步骤中最多同时执行多少个声明为并发安全的工具。")}
						control={
							<NumberStepper
								value={config.limits.maxParallelToolCalls}
								min={1}
								max={32}
								onChange={(value) => void onUpdate({ limits: { maxParallelToolCalls: value } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("运行环境")}
				description={t("Shell 与网络代理；修改代理后需重启应用生效，修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("终端 Shell")}
						description={t("留空使用系统默认 Shell。")}
						control={
							<AutoSaveInput
								value={config.shellPath ?? ""}
								validate={validateShellPath}
								onCommit={(value) => void onUpdate({ shellPath: value.trim().length === 0 ? null : value.trim() })}
								placeholder={t("留空使用系统默认")}
							/>
						}
					/>
					<SettingsRow
						label={t("网络代理")}
						description={t("直接连接不使用代理；跟随系统读取 HTTPS_PROXY 环境变量；手动配置使用下方地址。")}
						control={
							<Dropdown
								value={config.proxyMode}
								options={PROXY_MODE_OPTIONS(t)}
								onChange={(value) => {
									// 切离手动模式时清掉旧地址，避免残留配置在未来的手动切换中被误用。
									void onUpdate(
										value === "manual"
											? { proxyMode: "manual" }
											: { proxyMode: value as "system" | "direct", httpProxy: null },
										t("网络代理已更新"),
									);
								}}
							/>
						}
					/>
					{config.proxyMode === "manual" ? (
						<SettingsRow
							label={t("代理地址")}
							description={t("例如 http://127.0.0.1:7890；留空会静默改为直连，请填写地址或切换模式。")}
							control={
								<AutoSaveInput
									value={config.httpProxy ?? ""}
									validate={validateHttpProxy}
									onCommit={(value) => void onUpdate({ httpProxy: value.trim().length === 0 ? null : value.trim() })}
									placeholder="http://127.0.0.1:7890"
								/>
							}
						/>
					) : null}
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("运行限制")}
				description={t("单回合步数上限、工具输出落盘阈值与流式空闲超时（秒）；0 的含义见各项说明。修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("最大步数")}
						description={t("单回合最多执行的步数；0 为不限制。")}
						control={
							<NumberStepper
								value={config.limits.maxTurns}
								min={0}
								max={1000}
								onChange={(value) => void onUpdate({ limits: { maxTurns: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("输出落盘阈值")}
						description={t("工具输出超过该字节数时写入文件而非内联；0 为不落盘，默认 32 KB。")}
						control={
							<NumberStepper
								value={config.limits.spillThreshold}
								min={0}
								max={100_000_000}
								step={1024}
								onChange={(value) => void onUpdate({ limits: { spillThreshold: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("流式空闲超时（秒）")}
						description={t("流式响应无增量的等待上限；0 为使用默认。")}
						control={
							<NumberStepper
								value={config.limits.streamIdleTimeoutSec}
								min={0}
								max={3600}
								onChange={(value) => void onUpdate({ limits: { streamIdleTimeoutSec: value } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("重试策略")}
				description={t("模型请求失败时的重试次数与最大退避间隔；修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("最大重试次数")}
						description={t("单次请求失败后的重试上限。")}
						control={
							<NumberStepper
								value={config.retry.maxRetries}
								min={0}
								max={10}
								onChange={(value) => void onUpdate({ retry: { maxRetries: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("最大退避（毫秒）")}
						description={t("重试间隔的上限。")}
						control={
							<NumberStepper
								value={config.retry.maxDelayMs}
								min={0}
								max={600_000}
								step={1000}
								onChange={(value) => void onUpdate({ retry: { maxDelayMs: value } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection
				title={t("上下文压缩")}
				description={t("上下文占用达到阈值时自动压缩；保留最近比例用于避免丢失近期信息。修改后自动保存。")}
			>
				<SettingsCard>
					<SettingsRow
						label={t("压缩阈值")}
						description={t("上下文占用达到该百分比时自动压缩，如 80%。")}
						control={
							<NumberStepper
								value={config.compaction.compactAt}
								min={0}
								max={1}
								step={0.05}
								percent
								onChange={(value) => void onUpdate({ compaction: { compactAt: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("保留最近比例")}
						description={t("压缩时保留的最近上下文百分比。")}
						control={
							<NumberStepper
								value={config.compaction.keepRecent}
								min={0}
								max={1}
								step={0.05}
								percent
								onChange={(value) => void onUpdate({ compaction: { keepRecent: value } })}
							/>
						}
					/>
					<SettingsRow
						label={t("摘要超时（秒）")}
						description={t("压缩摘要的模型调用时限；0 为使用默认。")}
						control={
							<NumberStepper
								value={config.compaction.summaryTimeoutSec}
								min={0}
								max={600}
								onChange={(value) => void onUpdate({ compaction: { summaryTimeoutSec: value } })}
							/>
						}
					/>
				</SettingsCard>
			</SettingsSection>

			<SettingsSection title={t("运行诊断")} description={t("检查配置、供应商、MCP 与本机工具探测；不启动 MCP 进程。")}>
				<SettingsCard>
					<SettingsRow
						label={t("环境诊断")}
						description={t("运行与终端 moros doctor 相同的检查，结果显示在下方。")}
						control={
							<button
								className="secondary-button"
								disabled={diagnosing}
								onClick={() => {
									setDiagnosing(true);
									void call(window.moros.doctor())
										.then((report) => {
											const lines = [
												t("Node {version} · 配置{state}", {
													version: report.nodeVersion,
													state: report.configLoaded ? t("已加载") : t("未加载"),
												}),
												...report.providers.map((provider) =>
													t("供应商 {name}: {state} · {count} 个模型", {
														name: provider.name,
														state: provider.available ? t("可用") : t("不可用"),
														count: provider.modelCount,
													}),
												),
												...report.mcpServers.map(
													(server) => `MCP ${server.name}: ${server.type} · ${server.enabled ? t("启用") : t("禁用")}`,
												),
												...report.errors.map((error) => t("错误: {message}", { message: error })),
											];
											setDiagnostics(lines.join("\n"));
										})
										.catch((error: unknown) => setDiagnostics(errorMessage(error)))
										.finally(() => setDiagnosing(false));
								}}
							>
								{diagnosing ? t("检查中…") : t("开始检查")}
							</button>
						}
					/>
					{diagnostics === undefined ? null : <pre className="diagnostics-view">{diagnostics}</pre>}
				</SettingsCard>
			</SettingsSection>
		</>
	);
}
