/**
 * 工作区指令（ADR-16）：用户级与项目级 AGENTS.md 的发现与读取。
 *
 * 两层语义：用户级（~/.moros/AGENTS.md）是使用者自己的全局偏好，直接生效；项目级
 * （<项目根>/AGENTS.md）是仓库协作约定，属于第三方内容，**必须先过工作区信任**
 * ——信任门由调用方判定，本模块只按 includeProject 决定是否读取。
 * 单文件 32KB 上限：超限截断（按 UTF-8 码点安全截断）并标注，防止上下文膨胀。
 * 读取失败的条目跳过并经 onSkip 上报，不拖累其他层。
 */
/** 单文件的最大字节数；运行时读取超限截断，设置保存超限拒绝。 */
export declare const MAX_INSTRUCTION_BYTES: number;
export interface UserInstructionsSnapshot {
	readonly content: string;
	/** 当前文件内容的 SHA-256；文件不存在或超限未读取内容时为 null。 */
	readonly revision: string | null;
	readonly oversized: boolean;
	readonly maxBytes: number;
}
export declare class UserInstructionsConflictError extends Error {
	constructor();
}
export interface WorkspaceInstructionFile {
	/** 指令文件的绝对路径（展示给模型，标注来源）。 */
	readonly path: string;
	/** 指令正文；超限时按 UTF-8 码点边界安全截断。 */
	readonly content: string;
	/** 是否发生了截断。 */
	readonly truncated: boolean;
}
export interface WorkspaceInstructions {
	/** 用户级全局指令；文件不存在或读取失败时省略。 */
	readonly user?: WorkspaceInstructionFile;
	/** 主项目级指令；仅在已信任且文件存在时提供。 */
	readonly project?: WorkspaceInstructionFile;
	/** 全部工作区根的指令；缺省时等价于只有 project。 */
	readonly projects?: readonly WorkspaceInstructionFile[];
}
export interface WorkspaceInstructionsOptions {
	readonly homeDir: string;
	readonly projectRoot: string;
	/** 全部工作区根；主项目根始终包含在内。 */
	readonly roots?: readonly string[];
	/** 是否读取项目级指令（调用方已做信任判定）；false 时即使文件存在也不读。 */
	readonly includeProject: boolean;
	/** 条目被跳过时的诊断回调（读取失败、非文件等）。 */
	readonly onSkip?: (message: string) => void;
}
/** Read the editable user-level instruction file without runtime truncation. */
export declare function readUserInstructions(homeDir: string): Promise<UserInstructionsSnapshot>;
/** Save user-level instructions only if the file still matches the revision read by the editor. */
export declare function writeUserInstructions(
	homeDir: string,
	content: string,
	expectedRevision: string | null,
): Promise<UserInstructionsSnapshot>;
/**
 * 读取工作区指令（ADR-16）。
 *
 * @param options.homeDir 数据目录根（用户级读 `<homeDir>/.moros/AGENTS.md`）。
 * @param options.projectRoot 项目根（项目级读 `<projectRoot>/AGENTS.md`）。
 * @param options.includeProject 是否读取项目级——调用方先做信任判定：
 *        未信任或未决定的项目一律 false。
 * @param options.onSkip 条目跳过时的诊断回调。
 * @returns 两层指令；缺失的层省略，两层皆缺时返回空对象。
 */
export declare function loadWorkspaceInstructions(
	options: WorkspaceInstructionsOptions,
): Promise<WorkspaceInstructions>;
