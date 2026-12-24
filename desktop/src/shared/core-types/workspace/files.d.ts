/** 文件树默认忽略的目录；与 glob/grep 工具保持同一集合。 */
export declare const IGNORED_DIRECTORIES: ReadonlySet<string>;
/** 目录项；path 统一使用 `/` 分隔的项目相对路径。 */
export interface WorkspaceEntry {
	readonly name: string;
	readonly path: string;
	readonly kind: "file" | "directory" | "symlink";
	readonly bytes?: number;
	readonly mtimeMs?: number;
}
export interface ListDirectoryOptions {
	/** 是否包含点文件；默认包含（.git/.moros 仍按目录忽略）。 */
	readonly includeHidden?: boolean;
	readonly maxEntries?: number;
}
export interface ReadTextFileResult {
	readonly path: string;
	readonly bytes: number;
	readonly mtimeMs: number;
	readonly text: string | null;
	readonly binary: boolean;
	readonly truncated: boolean;
}
/** 把操作系统分隔符统一成 `/`，供界面和协议使用。 */
export declare function toPosixPath(value: string): string;
/**
 * 列出项目内一个目录的直接子项，按目录优先、名称排序。
 *
 * 所有路径先过沙箱校验，符号链接只标记不展开（避免循环与越界）。忽略目录与点文件
 * 规则在这里统一执行，宿主不需要重复实现。
 * @param projectRoot 工作区根目录。
 * @param relativeDir 相对目录，空串表示根。
 * @param options 隐藏项与条数上限。
 * @throws 目录越界、受保护目录或不可读时抛出错误。
 */
export declare function listDirectory(
	projectRoot: string | readonly string[],
	relativeDir?: string,
	options?: ListDirectoryOptions,
): Promise<readonly WorkspaceEntry[]>;
/**
 * 读取项目内文本文件预览：二进制与超限都降级返回，不抛错。
 *
 * 二进制判定看前 8 KiB 是否含 NUL；超限按 UTF-8 边界截断。真实路径先 realpath，
 * 确保符号链接不能把读取带出工作区。
 * @param projectRoot 工作区根目录。
 * @param relativePath 项目相对路径。
 * @param options maxBytes 覆盖默认上限。
 */
export declare function readTextFile(
	projectRoot: string | readonly string[],
	relativePath: string,
	options?: {
		maxBytes?: number;
	},
): Promise<ReadTextFileResult>;
/**
 * 按绝对路径读取文本文件（二进制与超限同样降级返回）。
 *
 * 不经过工作区沙箱，供「使用者通过系统对话框显式挑选的文件」这类已确认来源使用；
 * 调用方负责维护自己的访问白名单。
 * @param absolute 文件绝对路径。
 * @param displayPath 结果里的 path 字段（相对路径或显示用路径）。
 * @param options maxBytes 覆盖默认上限。
 */
export declare function readTextFileAt(
	absolute: string,
	displayPath: string,
	options?: {
		maxBytes?: number;
	},
): Promise<ReadTextFileResult>;
/**
 * 读取项目内文件原始字节，供图片/二进制预览。
 * @param projectRoot 工作区根目录。
 * @param relativePath 项目相对路径。
 * @param maxBytes 读取上限，超出截断。
 */
export declare function readFileBytes(
	projectRoot: string | readonly string[],
	relativePath: string,
	options?: {
		maxBytes?: number;
	},
): Promise<{
	path: string;
	bytes: number;
	data: Buffer;
	truncated: boolean;
}>;
/** 确认工作区根仍是可访问目录，且 realpath 后仍与传入路径一致。 */
export declare function assertWorkspaceRoot(projectRoot: string): Promise<string>;
