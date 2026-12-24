import type { AppConfig } from "./config/schema.ts";
/**
 * 工作区信任：项目配置与项目技能只有在明确信任后才生效。
 *
 * 信任决定持久化在全局 `config.toml` 的 `[trusts]` 表（路径键 → true/false）；一次性的
 * “仅本次运行信任”只存在进程内存。解析顺序：session-only 决定 → [trusts] 表（含祖先
 * 最近条目继承）→ 项目没有需要信任的资源时视为可信 → 否则未决定（端侧询问）。
 */
/** 项目里需要信任才会生效的资源。 */
export interface WorkspaceTrustResources {
	/** `<root>/.moros/project.toml` 的绝对路径；不存在时省略。 */
	readonly projectConfig?: string;
	/** `<root>/.moros/skills` 的绝对路径；不存在时省略。 */
	readonly skillsDirectory?: string;
	/** `<root>/AGENTS.md` 的绝对路径（工作区指令，ADR-16）；不存在时省略。 */
	readonly agentsFile?: string;
}
/** 列出项目的信任需求资源（只看存在性，不读内容）。 */
export declare function workspaceTrustResources(projectRoot: string): Promise<WorkspaceTrustResources>;
/** 是否需要信任才加载项目层：存在 project.toml、skills 目录或 AGENTS.md（工作区指令，ADR-16）。 */
export declare function requiresWorkspaceTrust(projectRoot: string): Promise<boolean>;
/**
 * 从 `[trusts]` 表查路径决定，向上找最近的祖先条目（子目录继承父目录的信任结论）。
 * 表键先归一化（win32 小写）再比较，手写的非规范键也能命中。
 */
export declare function storedTrustDecision(config: AppConfig, projectRoot: string): boolean | undefined;
/**
 * 解析工作区信任结论。
 * @param config 合并后的配置（含 `[trusts]` 表）。
 * @param projectRoot 项目根目录。
 * @param sessionTrusted 本进程内的一次性信任路径集合（已归一化）。
 * @returns true 已信任；false 已拒绝；null 尚未决定（端侧应询问）。
 */
export declare function resolveWorkspaceTrust(
	config: AppConfig,
	projectRoot: string,
	sessionTrusted?: ReadonlySet<string>,
): Promise<boolean | null>;
/** 多根工作区：任一根目录存在需信任资源即需要确认；全部已信任才算信任。 */
export declare function resolveWorkspaceTrustForRoots(
	config: AppConfig,
	projectRoots: readonly string[],
	sessionTrusted?: ReadonlySet<string>,
): Promise<boolean | null>;
/** 信任页要展示的 SKILL.md 清单：项目 skills 目录下含 SKILL.md 的技能（不递归进技能内部）。 */
export declare function trustPromptSkillFiles(skillsDirectory: string): Promise<readonly string[]>;
