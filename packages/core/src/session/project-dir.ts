import { createHash } from "node:crypto";
import { resolve } from "node:path";

/**
 * 归一化项目根路径：resolve 后在 Windows 上整体小写。
 *
 * 会话目录名由该结果派生；Windows 文件系统大小写不敏感，同一项目因盘符或目录大小写的
 * 写法差异必须落到同一个目录，否则会产生两份互不相见的会话记录。
 */
export function normalizeProjectRoot(root: string): string {
	const resolved = resolve(root);
	return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}

/**
 * 项目目录名：归一化路径的 sha256 前 16 位 hex，会话目录（`sessions/<ph>`）据此派生。
 *
 * 刻意不可逆——目录名不还原路径，明文路径保留在每个会话事件流的 `session.created` 里。
 * 确定性派生让启动时可以直接算出项目目录，不需要扫描全部会话。
 */
export function projectDirName(root: string): string {
	return createHash("sha256").update(normalizeProjectRoot(root)).digest("hex").slice(0, 16);
}

/**
 * 归一化全部可访问的沙箱根：保留原始大小写与路径写法，去重按平台规则。
 * 主根是会话的 workspaceRoot（缺省为 projectRoot），`roots[0]` 必须与之相同；
 * 旧会话未提供 roots 时等价于只有主根。
 */
export function normalizeWorkspaceRoots(primaryRoot: string, roots?: readonly string[]): string[] {
	const primary = resolve(primaryRoot);
	const configured = roots ?? [primary];
	if (configured.length === 0) throw new Error("At least one workspace root is required");
	const normalized = configured.map((root) => resolve(root));
	if (normalizeProjectRoot(normalized[0] as string) !== normalizeProjectRoot(primary)) {
		throw new Error("The first workspace root must be the primary workspace root");
	}
	const seen = new Set<string>();
	const result: string[] = [];
	for (const root of normalized) {
		const key = normalizeProjectRoot(root);
		if (seen.has(key)) continue;
		seen.add(key);
		result.push(root);
	}
	return result;
}
