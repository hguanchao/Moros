import type { JSX, PointerEvent as ReactPointerEvent } from "react";

import { useT } from "../i18n/index.tsx";
import { DESKTOP_COMMANDS } from "../utils/command-list.ts";
import {
	ChevronRightIcon,
	FolderIcon,
	FolderOpenIcon,
	PlugIcon,
	SparklesIcon,
	TerminalIcon,
	UploadIcon,
} from "./Icons.tsx";
import { WorkspaceFileMenu } from "./WorkspaceFileMenu.tsx";

export type AttachSubmenuKey = "local" | "workspace" | "commands" | "skills" | "connectors";

export interface AttachMenuItem {
	readonly name: string;
	readonly description: string;
}

export interface ComposerAttachMenuProps {
	readonly closing: boolean;
	readonly openSubmenu: AttachSubmenuKey | undefined;
	readonly skillItems: readonly AttachMenuItem[] | undefined;
	readonly connectorItems: readonly AttachMenuItem[] | undefined;
	readonly loadFiles: () => Promise<readonly string[]>;
	readonly onBackdropClick: () => void;
	readonly onCloseSubmenus: () => void;
	readonly onHover: (key: AttachSubmenuKey) => void;
	readonly onToggle: (key: AttachSubmenuKey) => void;
	readonly onPickLocal: (source: "file" | "folder") => void;
	readonly onPickWorkspaceFile: (path: string) => void;
	readonly onRequestClose: () => void;
	readonly onPinWorkspace: () => void;
	readonly onInsertChip: (kind: "command" | "skill" | "mcp", value: string, label: string) => void;
}

/** 二级菜单容器与带二级菜单的一级项：点击这些区域不收起二级菜单。 */
const SUBMENU_SELECTOR =
	".attach-local-submenu, .attach-command-submenu, .attach-skill-submenu, .attach-connector-submenu, .attach-workspace-panel, .attach-local-group, .attach-command-group, .attach-skill-group, .attach-connector-group, .attach-sub-item";

/** Composer「+」附件与引用菜单：本地文件 / 工作区文件 / 命令 / 技能 / 连接器。 */
export function ComposerAttachMenu({
	closing,
	openSubmenu,
	skillItems,
	connectorItems,
	loadFiles,
	onBackdropClick,
	onCloseSubmenus,
	onHover,
	onToggle,
	onPickLocal,
	onPickWorkspaceFile,
	onRequestClose,
	onPinWorkspace,
	onInsertChip,
}: ComposerAttachMenuProps): JSX.Element {
	const t = useT();
	const closingClass = closing ? "is-closing" : "";

	const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>): void => {
		const target = event.target as Element;
		// 二级菜单内部与带二级菜单的一级项自己处理点击；点击其它区域时收起二级菜单。
		if (target.closest(SUBMENU_SELECTOR) !== null) return;
		onCloseSubmenus();
	};

	return (
		<>
			<div className={`menu-backdrop ${closingClass}`} onClick={onBackdropClick} />
			<div
				className={`attach-menu menu-surface ${closingClass}`}
				data-menu-direction="up"
				onPointerDown={handlePointerDown}
			>
				<div
					className={`attach-local-group${openSubmenu === "local" ? " is-open" : ""}`}
					onPointerEnter={() => onHover("local")}
				>
					<button className="attach-row" aria-expanded={openSubmenu === "local"} onClick={() => onToggle("local")}>
						<UploadIcon size={15} />
						{t("本地文件")}
						<span className="attach-row-arrow">
							<ChevronRightIcon size={13} />
						</span>
					</button>
					<div className="attach-local-submenu" onPointerEnter={() => onHover("local")}>
						<button className="attach-row" onClick={() => onPickLocal("file")}>
							<UploadIcon size={15} />
							{t("选择文件")}
						</button>
						<button className="attach-row" onClick={() => onPickLocal("folder")}>
							<FolderIcon size={15} />
							{t("选择文件夹")}
						</button>
					</div>
				</div>
				<div
					className={`attach-sub-item${openSubmenu === "workspace" ? " is-open" : ""}`}
					onPointerEnter={() => onHover("workspace")}
				>
					<button
						className="attach-row"
						aria-expanded={openSubmenu === "workspace"}
						onClick={() => onToggle("workspace")}
					>
						<FolderOpenIcon size={15} />
						{t("工作区文件")}
						<span className="attach-row-arrow">
							<ChevronRightIcon size={13} />
						</span>
					</button>
					<WorkspaceFileMenu
						loadFiles={loadFiles}
						onPick={onPickWorkspaceFile}
						onRequestClose={onRequestClose}
						onPin={onPinWorkspace}
					/>
				</div>
				<div className="attach-menu-separator" />
				<div
					className={`attach-command-group${openSubmenu === "commands" ? " is-open" : ""}`}
					onPointerEnter={() => onHover("commands")}
				>
					<button
						className="attach-row"
						aria-expanded={openSubmenu === "commands"}
						onClick={() => onToggle("commands")}
					>
						<TerminalIcon size={15} />
						{t("命令")}
						<span className="attach-row-arrow">
							<ChevronRightIcon size={13} />
						</span>
					</button>
					<div className="attach-command-submenu" onPointerEnter={() => onHover("commands")}>
						{DESKTOP_COMMANDS.map((command) => (
							<button
								key={command.name}
								className="attach-row"
								title={t(command.description)}
								onClick={() => {
									onRequestClose();
									onInsertChip("command", command.name, `/${command.name}`);
								}}
							>
								<span className="attach-command-name">/{command.name}</span>
								<span className="attach-command-desc">{t(command.description)}</span>
							</button>
						))}
					</div>
				</div>
				<div
					className={`attach-skill-group${openSubmenu === "skills" ? " is-open" : ""}`}
					onPointerEnter={() => onHover("skills")}
				>
					<button className="attach-row" aria-expanded={openSubmenu === "skills"} onClick={() => onToggle("skills")}>
						<SparklesIcon size={15} />
						{t("技能")}
						<span className="attach-row-arrow">
							<ChevronRightIcon size={13} />
						</span>
					</button>
					<div className="attach-skill-submenu" onPointerEnter={() => onHover("skills")}>
						{skillItems === undefined ? (
							<div className="attach-empty">{t("加载中…")}</div>
						) : skillItems.length === 0 ? (
							<div className="attach-empty">{t("暂无技能")}</div>
						) : (
							skillItems.map((item) => (
								<button
									key={item.name}
									className="attach-row"
									title={item.description}
									onClick={() => {
										onRequestClose();
										onInsertChip("skill", item.name, item.name);
									}}
								>
									<SparklesIcon size={15} />
									<span className="attach-connector-name">{item.name}</span>
								</button>
							))
						)}
					</div>
				</div>
				<div
					className={`attach-connector-group${openSubmenu === "connectors" ? " is-open" : ""}`}
					onPointerEnter={() => onHover("connectors")}
				>
					<button
						className="attach-row"
						aria-expanded={openSubmenu === "connectors"}
						onClick={() => onToggle("connectors")}
					>
						<PlugIcon size={15} />
						{t("连接器")}
						<span className="attach-row-arrow">
							<ChevronRightIcon size={13} />
						</span>
					</button>
					<div className="attach-connector-submenu" onPointerEnter={() => onHover("connectors")}>
						{connectorItems === undefined ? (
							<div className="attach-empty">{t("加载中…")}</div>
						) : connectorItems.length === 0 ? (
							<div className="attach-empty">{t("暂无连接器")}</div>
						) : (
							connectorItems.map((item) => (
								<button
									key={item.name}
									className="attach-row"
									title={item.description}
									onClick={() => {
										onRequestClose();
										onInsertChip("mcp", item.name, item.name);
									}}
								>
									<PlugIcon size={15} />
									<span className="attach-connector-name">{item.name}</span>
								</button>
							))
						)}
					</div>
				</div>
			</div>
		</>
	);
}
