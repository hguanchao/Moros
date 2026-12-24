import { type ChildProcess } from "node:child_process";
/** Windows 用 taskkill 结束整棵树；POSIX 结束 detached 进程组，兜底再杀进程本身。 */
export declare function terminateProcessTree(child: ChildProcess, platform: NodeJS.Platform): void;
