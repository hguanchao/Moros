import { spawn, type ChildProcess } from "node:child_process";
import { resolveSandboxPath } from "./path-sandbox.ts";

/**
 * 进程级沙箱的公共约束：工作区根目录校验、敏感环境变量清洗和进程树终止。
 * 这不是内核级隔离（容器/namespace），但对当前跨平台 CLI 是可验证、无额外依赖的基线。
 */
const SENSITIVE_ENV = /(?:^|_)(?:password|passwd|secret|token|private[_-]?key|api[_-]?key)(?:_|$)/i;

export function sandboxEnvironment(
	env: NodeJS.ProcessEnv | undefined,
	options: { readonly roots: readonly string[]; readonly cwd?: string } = { roots: [] },
): NodeJS.ProcessEnv {
	const source = env ?? process.env;
	const result: NodeJS.ProcessEnv = { ...source };
	for (const key of Object.keys(result)) {
		// 凭据只沿 LLM/API 客户端传递；子进程默认不继承。
		if (SENSITIVE_ENV.test(key)) delete result[key];
	}
	result.MOROS_SANDBOX = "1";
	if (options.cwd) result.PWD = options.cwd;
	return result;
}

export async function assertSandboxCwd(cwd: string, roots: readonly string[]): Promise<string> {
	return await resolveSandboxPath(roots, cwd, { allowMissingLeaf: true });
}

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
