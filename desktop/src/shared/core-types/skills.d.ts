/**
 * 技能（skills）：磁盘上的指令包，按固定目录约定扫描。
 *
 * 目录约定：用户级 `<home>/.{moros,agents,codex,claude}/skills/<name>/SKILL.md`，
 * 项目级 `<root>/.moros/skills/<name>/SKILL.md`。含 SKILL.md 的子目录即一个技能，
 * 不向技能目录内部继续递归。名字与描述取 SKILL.md 开头的 YAML frontmatter
 * （name/description），缺失时用目录名。
 */
/** 技能清单条目。 */
export interface SkillSummary {
	/** 技能名（frontmatter 的 name，缺省为目录名） */
	readonly name: string;
	/** 一句话描述，未声明时为空串 */
	readonly description: string;
	/** 用户级还是项目级 */
	readonly scope: "user" | "project";
	/** SKILL.md 的绝对路径；skill 工具据此加载正文（不注入提示词，模型无需按路径读取） */
	readonly path: string;
}
/** 用户级 Moros 技能目录。 */
export declare function userSkillsDirectory(homeDir: string): string;
/** 用户级技能扫描目录：Moros 原生目录 + 主流 agent 的通用目录。 */
export declare function userSkillDirectories(homeDir: string): readonly string[];
/** 项目级技能目录。 */
export declare function projectSkillsDirectory(projectRoot: string): string;
/**
 * 扫描一个技能目录。
 * @param directory 技能根目录。
 * @param scope 结果标记的来源。
 * @returns 技能清单；目录不存在或不可读时返回空数组。
 */
export declare function scanSkills(directory: string, scope: "user" | "project"): Promise<SkillSummary[]>;
/**
 * 汇总用户级与（可选）项目级技能。
 * @param options.homeDir 用户主目录。
 * @param options.projectRoot 项目根目录。
 * @param options.trusted 项目未被信任时不扫描项目技能目录。
 */
export declare function listSkills(options: {
	readonly homeDir: string;
	readonly projectRoot?: string;
	/** 全部工作区根；项目根始终包含在内。 */
	readonly roots?: readonly string[];
	readonly trusted?: boolean;
}): Promise<SkillSummary[]>;
/** SKILL.md 解析结果：frontmatter 元数据 + 正文。 */
export interface SkillDocument {
	readonly name: string;
	readonly description: string;
	readonly body: string;
}
/** 技能草稿：写回 SKILL.md 的用户可编辑字段（name 单独传，编辑时不可改）。 */
export interface SkillDraft {
	readonly description: string;
	readonly body: string;
}
/**
 * 读取一个技能的 SKILL.md 正文（去掉开头的 YAML frontmatter）。
 * @throws SKILL.md 不存在或超过 {@link MAX_SKILL_BODY_BYTES} 时抛错。
 */
export declare function readSkillBody(skill: SkillSummary): Promise<string>;
/** 读取技能完整文档（名称/描述/正文），供编辑表单回填。 */
export declare function readSkillDocument(skillPath: string): Promise<SkillDocument>;
/** 新建用户技能：name 必须 kebab-case 且目录不存在。 */
export declare function createUserSkill(homeDir: string, name: string, draft: SkillDraft): Promise<SkillSummary>;
/** 更新用户技能：保留原 name，只替换描述与正文；路径必须落在用户技能目录内。 */
export declare function updateUserSkill(homeDir: string, skillPath: string, draft: SkillDraft): Promise<SkillSummary>;
/** 删除用户技能（整个目录），路径必须落在用户技能目录内。 */
export declare function deleteUserSkill(homeDir: string, skillPath: string): Promise<void>;
/**
 * 从本地目录导入技能：目录需含 SKILL.md，名字 kebab-case 且目标不存在。
 * 整个目录拷入 ~/.moros/skills/<name>，保留 SKILL.md 之外的附属文件。
 */
export declare function importSkillFromFolder(homeDir: string, sourceDir: string): Promise<SkillSummary>;
