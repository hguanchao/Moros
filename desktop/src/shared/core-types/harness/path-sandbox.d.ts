export interface PathSandboxOptions {
	readonly platform?: NodeJS.Platform;
	readonly realpath?: (path: string) => Promise<string>;
	readonly allowMissingLeaf?: boolean;
	/** `~` 展开用的家目录；缺省取宿主家目录，测试可注入。 */
	readonly homeDir?: string;
	/**
	 * harness 管理的 spill 目录（ADR-9）：只读类工具可以读取其中的落盘文件，即使它
	 * 在项目根之外甚至跨盘符——工具结果超限后模型收到的就是「路径 + 1KB 预览」，
	 * 读不了路径等于这个机制白做。写类与命令不享受此豁免；由管线按工具资源传入。
	 */
	readonly spillDirectory?: string;
}
/** 路径超出任一工作区根、使用 UNC/跨盘符路径或触及受保护目录时抛错。 */
export declare function resolveSandboxPath(
	projectRoot: string | readonly string[],
	inputPath: string,
	options?: PathSandboxOptions,
): Promise<string>;
/**
 * 把绝对路径转成事件与快照里持久化的路径：单根时保持原有相对路径，
 * 多根时用 `root:<序号>/<相对路径>` 区分不同根下的同名文件。
 */
export declare function qualifyWorkspacePath(
	roots: readonly string[],
	absolutePath: string,
	platform?: NodeJS.Platform,
): string;
/** {@link qualifyWorkspacePath} 的逆操作：兼容不带前缀的旧路径（相对主根）。 */
export declare function unqualifyWorkspacePath(
	roots: readonly string[],
	path: string,
	platform?: NodeJS.Platform,
): string;
/**
 * 判断已解析的路径是否落在 harness 管理的 spill 目录内。
 *
 * 管线用它做回读豁免：读取落盘结果时不再二次落盘，断开多级链条。
 * @param spillDirectory harness 的 spill 目录。
 * @param target 已经过 {@link resolveSandboxPath} 解析的绝对路径。
 * @param platform 目标平台；测试可注入。
 */
export declare function isInsideSpillDirectory(
	spillDirectory: string,
	target: string,
	platform?: NodeJS.Platform,
): boolean;
/** 只做不依赖宿主操作系统的 Windows 路径形式预检，供跨平台安全用例使用。 */
export declare function validateWindowsPath(root: string, target: string): void;
