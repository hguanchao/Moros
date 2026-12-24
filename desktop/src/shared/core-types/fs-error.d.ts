/** 文件系统错误码判定；仓库内多处读写需要区分「目标不存在」与真正的 I/O 失败。 */
/** 目标文件或目录不存在（ENOENT）。 */
export declare function isMissingPath(error: unknown): boolean;
/** 路径不存在，或路径中间有一段是文件（ENOENT / ENOTDIR）。 */
export declare function isNotFound(error: unknown): boolean;
/** 目标是目录，而调用方按文件读写（EISDIR）。 */
export declare function isDirectoryError(error: unknown): boolean;
/** 排他创建时目标已存在（EEXIST）。 */
export declare function isExists(error: unknown): boolean;
