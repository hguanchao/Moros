import { randomUUID } from "node:crypto";
import { mkdir, open, rename, rm } from "node:fs/promises";
import { dirname } from "node:path";

/** 替换目标文件的最大尝试次数：Windows 上目标被短暂占用时 rename 会失败。 */
const REPLACE_ATTEMPTS = 5;
/** 退避基数：第 n 次重试等 n × 20ms，总等待不超过 300ms。 */
const REPLACE_BACKOFF_MS = 20;

/**
 * 以同目录临时文件 + rename 原子替换目标文件。
 *
 * 直接写目标文件在崩溃或断电时会留下半截内容；先写临时名、fsync 落盘再 rename，读者
 * 要么看到旧内容，要么看到完整的新内容。临时文件以排他标志创建，避免并发互相覆盖。
 *
 * Windows 上 rename 覆盖目标不是原子操作：目标正被其他句柄读取（并发读投影、杀软扫描）
 * 时会短暂返回 EPERM/EACCES/EBUSY。这类失败重试即可，直接抛出去会让一次正常的列表读取
 * 变成写入失败。
 */
export async function atomicWriteFile(path: string, content: string | Uint8Array): Promise<void> {
	const temporary = `${path}.${randomUUID()}.tmp`;
	await mkdir(dirname(path), { recursive: true });
	try {
		const file = await open(temporary, "wx");
		try {
			await file.writeFile(content);
			await file.sync();
		} finally {
			await file.close();
		}
		await replaceFile(temporary, path);
	} catch (error) {
		await rm(temporary, { force: true });
		throw error;
	}
}

/** rename 覆盖目标；遇到瞬时的占用错误按退避重试。 */
async function replaceFile(from: string, to: string): Promise<void> {
	for (let attempt = 1; ; attempt += 1) {
		try {
			await rename(from, to);
			return;
		} catch (error) {
			if (attempt >= REPLACE_ATTEMPTS || !isTransientReplaceError(error)) throw error;
			await new Promise((resume) => setTimeout(resume, REPLACE_BACKOFF_MS * attempt));
		}
	}
}

/** EPERM/EACCES/EBUSY：目标文件被其他句柄占用，重试通常能成功。 */
function isTransientReplaceError(error: unknown): boolean {
	const code = (error as NodeJS.ErrnoException | null)?.code;
	return code === "EPERM" || code === "EACCES" || code === "EBUSY";
}
