import { useCallback, useRef } from "react";

import { call } from "../api/api.ts";

/** 工作区文件遍历时忽略的目录。 */
const IGNORED_DIRS = new Set(["node_modules", ".git", ".moros", "dist", "build", "coverage"]);

/**
 * 递归列举工作区文件（深度≤3、全局上限 2000、忽略常见目录），结果按工作区 key 缓存复用。
 * key 变化后的缓存隔离在回调内通过 keyAtStart 校验，避免旧工作区请求回写新工作区缓存。
 */
export function useProjectFiles(fileListKey: string): () => Promise<readonly string[]> {
	const cache = useRef<{ readonly key: string; readonly files: readonly string[] } | undefined>(undefined);
	return useCallback(async (): Promise<readonly string[]> => {
		const cached = cache.current;
		if (cached !== undefined && cached.key === fileListKey) return cached.files;
		const keyAtStart = fileListKey;
		const found: string[] = [];
		const walk = async (dir: string, depth: number): Promise<void> => {
			if (depth > 3 || found.length >= 2000) return;
			let entries;
			try {
				entries = await call(window.moros.workspaceList(dir));
			} catch {
				return;
			}
			for (const entry of entries) {
				if (found.length >= 2000) break;
				if (entry.kind === "directory") {
					if (IGNORED_DIRS.has(entry.name)) continue;
					await walk(entry.path, depth + 1);
				} else if (entry.kind === "file") {
					found.push(entry.path);
				}
			}
		};
		await walk("", 0);
		// 读取期间已切换工作区时不回写旧缓存，避免新工作区拿到上一次的空列表。
		if (keyAtStart === fileListKey) cache.current = { key: keyAtStart, files: found };
		return found;
	}, [fileListKey]);
}
