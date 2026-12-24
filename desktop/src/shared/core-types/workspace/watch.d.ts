export interface WorkspaceWatchOptions {
	readonly debounceMs?: number;
	readonly onError?: (error: Error) => void;
}
export interface WorkspaceWatch {
	/** 停止监听；可重复调用。 */
	close(): void;
}
/**
 * 监听工作区内文件变化，按防抖窗口合并成一批相对路径。
 *
 * 只上报路径，不读内容；读取由界面按需发起。忽略 `.git/.moros/node_modules/dist`
 * 整棵子树。递归监听依赖 Node 的 recursive 支持（Linux 需 Node 20+）。
 * @param projectRoot 工作区根目录。
 * @param listener 合并后的变化路径批次（`/` 分隔的相对路径）。
 * @param options 防抖与错误回调。
 * @returns 可关闭的监听句柄。
 */
export declare function watchWorkspace(
	projectRoot: string | readonly string[],
	listener: (paths: readonly string[]) => void,
	options?: WorkspaceWatchOptions,
): WorkspaceWatch;
