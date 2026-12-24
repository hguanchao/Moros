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
export declare function atomicWriteFile(path: string, content: string | Uint8Array): Promise<void>;
