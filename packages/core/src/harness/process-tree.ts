import { spawn, type ChildProcess } from "node:child_process";

/** Windows 用 taskkill 结束整棵树；POSIX 结束 detached 进程组，兜底再杀进程本身。 */
export function terminateProcessTree(child: ChildProcess, platform: NodeJS.Platform): void {
	if (!child.pid) {
		child.kill();
		return;
	}
	if (platform === "win32") {
		const killer = spawn("taskkill", ["/pid", String(child.pid), "/T", "/F"], { stdio: "ignore", windowsHide: true });
		killer.once("error", () => child.kill());
		return;
	}
	try {
		process.kill(-child.pid, "SIGKILL");
	} catch {
		child.kill("SIGKILL");
	}
}
