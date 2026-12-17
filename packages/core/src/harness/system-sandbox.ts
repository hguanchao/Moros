import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

import { resolveSandboxPath } from "./path-sandbox.ts";

export type SandboxMode = "read-only" | "workspace-write" | "full-access";
export type SandboxRunner = "process" | "bwrap" | "sandbox-exec";
export type SandboxEnforcement = "none" | "partial" | "full";

export interface SandboxPolicy {
	readonly mode: SandboxMode;
	readonly workspaceRoot: string;
	readonly additionalWritableRoots?: readonly string[];
	readonly sessionId?: string;
}

export interface RunnerFailureRule {
	readonly fatalSignatures: readonly string[];
}

export interface ConfinedArgv {
	readonly argv: readonly string[];
	readonly enforcement: SandboxEnforcement;
	readonly denialSignatures: readonly string[];
	readonly runnerFailureRules: readonly RunnerFailureRule[];
}

export interface SandboxProvider {
	confine(argv: readonly string[], policy: SandboxPolicy, signal?: AbortSignal): Promise<ConfinedArgv>;
	describe(): { runner: SandboxRunner; enforcement: SandboxEnforcement };
}

export class SandboxUnavailableError extends Error {
	readonly code = "SANDBOX_UNAVAILABLE";

	constructor(message: string) {
		super(message);
		this.name = "SandboxUnavailableError";
	}
}

const SENSITIVE_ENV = /(?:^|_)(?:password|passwd|secret|token|private[_-]?key|api[_-]?key)(?:_|$)/i;
const DENIAL_SIGNATURES = ["Operation not permitted", "Read-only file system", "EPERM", "EACCES", "EROFS"];

export function sandboxEnvironment(
	env: NodeJS.ProcessEnv | undefined,
	options: { readonly roots: readonly string[]; readonly cwd?: string } = { roots: [] },
): NodeJS.ProcessEnv {
	const source = env ?? process.env;
	const result: NodeJS.ProcessEnv = { ...source };
	for (const key of Object.keys(result)) {
		if (SENSITIVE_ENV.test(key)) delete result[key];
	}
	result.MOROS_SANDBOX = "1";
	if (options.cwd) result.PWD = options.cwd;
	return result;
}

export async function assertSandboxCwd(cwd: string, roots: readonly string[]): Promise<string> {
	return await resolveSandboxPath(roots, cwd, { allowMissingLeaf: true });
}

function writableRoots(policy: SandboxPolicy): string[] {
	if (policy.mode !== "workspace-write") return [];
	return [policy.workspaceRoot, ...(policy.additionalWritableRoots ?? [])].map((root) => resolve(root));
}

function processProvider(): SandboxProvider {
	return {
		async confine(argv, policy) {
			if (policy.mode === "full-access") {
				return { argv, enforcement: "none", denialSignatures: [], runnerFailureRules: [] };
			}
			return {
				argv,
				enforcement: "partial",
				denialSignatures: DENIAL_SIGNATURES,
				runnerFailureRules: [],
			};
		},
		describe() {
			return { runner: "process", enforcement: "partial" };
		},
	};
}

function bwrapProvider(): SandboxProvider {
	return {
		async confine(argv, policy, signal) {
			if (policy.mode === "full-access") {
				return { argv, enforcement: "none", denialSignatures: [], runnerFailureRules: [] };
			}
			if (process.platform === "win32") throw new SandboxUnavailableError("bwrap is unavailable on Windows");
			signal?.throwIfAborted();
			const probe = spawnSync("bwrap", ["--version"], { stdio: "ignore" });
			if (probe.error || probe.status !== 0) throw new SandboxUnavailableError("bwrap is not installed or not usable");
			const temp = resolve(tmpdir());
			const args = ["--ro-bind", "/", "/", "--bind", resolve(policy.workspaceRoot), resolve(policy.workspaceRoot)];
			for (const root of writableRoots(policy).slice(1)) args.push("--bind", root, root);
			args.push("--bind", temp, temp, "--dev", "/dev", "--proc", "/proc", "--die-with-parent", "--", ...argv);
			return {
				argv: ["bwrap", ...args],
				enforcement: "full",
				denialSignatures: DENIAL_SIGNATURES,
				runnerFailureRules: [{ fatalSignatures: ["bwrap:", "failed to exec"] }],
			};
		},
		describe() {
			return { runner: "bwrap", enforcement: "full" };
		},
	};
}

function seatbeltProvider(): SandboxProvider {
	return {
		async confine(argv, policy, signal) {
			if (policy.mode === "full-access") {
				return { argv, enforcement: "none", denialSignatures: [], runnerFailureRules: [] };
			}
			if (process.platform !== "darwin") throw new SandboxUnavailableError("sandbox-exec is only available on macOS");
			signal?.throwIfAborted();
			const writes = writableRoots(policy)
				.map((root) => `(allow file-write* (subpath "${root.replaceAll('"', '\\"')}"))`)
				.join("\n");
			const profile = [
				"(version 1)",
				"(deny default)",
				"(allow process*)",
				"(allow file-read*)",
				"(allow network*)",
				writes,
			].join("\n");
			return {
				argv: ["sandbox-exec", "-p", profile, ...argv],
				enforcement: "full",
				denialSignatures: DENIAL_SIGNATURES,
				runnerFailureRules: [{ fatalSignatures: ["sandbox_exec", "operation not permitted"] }],
			};
		},
		describe() {
			return { runner: "sandbox-exec", enforcement: "full" };
		},
	};
}

export function createSandboxProvider(runner: SandboxRunner = "process"): SandboxProvider {
	if (runner === "bwrap") return bwrapProvider();
	if (runner === "sandbox-exec") return seatbeltProvider();
	return processProvider();
}

export function isSandboxDenied(text: string, confined: ConfinedArgv): boolean {
	return confined.denialSignatures.some((signature) => text.toLowerCase().includes(signature.toLowerCase()));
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
