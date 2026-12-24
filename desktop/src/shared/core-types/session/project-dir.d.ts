/**
 * 归一化项目根路径：resolve 后在 Windows 上整体小写。
 *
 * 会话目录名由该结果派生；Windows 文件系统大小写不敏感，同一项目因盘符或目录大小写的
 * 写法差异必须落到同一个目录，否则会产生两份互不相见的会话记录。
 */
export declare function normalizeProjectRoot(root: string): string;
/**
 * 项目目录名：归一化路径的 sha256 前 16 位 hex，会话目录（`sessions/<ph>`）据此派生。
 *
 * 刻意不可逆——目录名不还原路径，明文路径保留在每个会话事件流的 `session.created` 里。
 * 确定性派生让启动时可以直接算出项目目录，不需要扫描全部会话。
 */
export declare function projectDirName(root: string): string;
/**
 * 归一化全部可访问的沙箱根：保留原始大小写与路径写法，去重按平台规则。
 * 主根是会话的 workspaceRoot（缺省为 projectRoot），`roots[0]` 必须与之相同；
 * 旧会话未提供 roots 时等价于只有主根。
 */
export declare function normalizeWorkspaceRoots(primaryRoot: string, roots?: readonly string[]): string[];
