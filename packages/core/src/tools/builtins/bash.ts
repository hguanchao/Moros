import { spawn } from "node:child_process";
import { constants } from "node:fs";
import { access } from "node:fs/promises";
import { StringDecoder } from "node:string_decoder";

import { z } from "zod";

import {
	assertSandboxCwd,
	createSandboxProvider,
	isSandboxDenied,
	sandboxEnvironment,
	terminateProcessTree,
	type SandboxMode,
	type SandboxProvider,
} from "../../harness/system-sandbox.ts";
import type { ToolContext, ToolDefinition, ToolResult } from "../../harness/types.ts";
import { asToolArguments } from "../tool-utils.ts";

const BASH_SCHEMA = z.object({
	command: z.string().min(1).describe("Command to execute; the workspace root is the working directory."),
	timeout: z.number().positive().max(86_400).optional().describe("Optional timeout in seconds; defaults to 120."),
});
const MAX_OUTPUT_BYTES = 16 * 1024 * 1024;

export interface BashToolOptions {
	readonly shellPath?: string;
	readonly platform?: NodeJS.Platform;
	readonly env?: NodeJS.ProcessEnv;
	readonly timeoutMs?: number;
	readonly now?: () => number;
	readonly sandboxProvider?: SandboxProvider;
	readonly sandboxMode?: SandboxMode;
	readonly additionalWritableRoots?: readonly string[];
}

/**
 * 建立单个 shell 工具；配置的 shellPath 只用于同类型的工具。
 * @param kind 工具名与解释器类型。
 * @param options Shell 可执行文件、环境、超时及时钟配置。
 * @returns 交由统一 Harness 管线控制的 Shell 工具。
 */
export function createShellTool(kind: "bash" | "powershell", options: BashToolOptions = {}): ToolDefinition {
	const platform = options.platform ?? process.platform;
	const env = options.env ?? process.env;
	const configured = options.shellPath ?? env.MOROS_SHELL;
	const shellPath =
		configured !== undefined && shellKind(configured) === kind ? configured : defaultShellFor(kind, platform, env);
	return {
		name: kind,
		description:
			kind === "powershell"
				? "Run a PowerShell command from the workspace root. Use it for git, builds, tests, package managers, and other CLI work; use read, glob, or grep to inspect files and edit or write to change them. Commands require approval and are audited; the shell is not an OS-level sandbox."
				: "Run a Bash command from the workspace root. Use it for git, builds, tests, package managers, and other CLI work; use read, glob, or grep to inspect files and edit or write to change them. Commands require approval and are audited; the shell is not an OS-level sandbox.",
		schema: BASH_SCHEMA,
		resource: "shell",
		command: (args) => asToolArguments(args).command as string,
		execute: (args, context) => executeCommand(asToolArguments(args), context, shellPath, platform, options),
	};
}

/**
 * 按运行平台装载单个 shell 工具：Windows 用 PowerShell，其余平台用 Bash。
 * 显式配置的 shellPath 优先决定工具类型，便于使用 Git Bash 或 pwsh。
 * @param options Shell 可执行文件、环境、超时及时钟配置。
 * @returns 当前平台对应的 shell 工具定义。
 */
export function createShellToolForPlatform(options: BashToolOptions = {}): ToolDefinition {
	const platform = options.platform ?? process.platform;
	const env = options.env ?? process.env;
	const configured = options.shellPath ?? env.MOROS_SHELL;
	const kind = configured !== undefined ? shellKind(configured) : platform === "win32" ? "powershell" : "bash";
	return createShellTool(kind, options);
}

async function executeCommand(
	args: Record<string, unknown>,
	context: ToolContext,
	shellPath: string,
	platform: NodeJS.Platform,
	options: BashToolOptions,
): Promise<ToolResult> {
	if (context.signal?.aborted) throw abortError();
	const roots = context.roots ?? [context.projectRoot];
	await assertSandboxCwd(context.projectRoot, roots);
	await access(context.projectRoot, constants.F_OK);
	const timeoutMs = args.timeout === undefined ? (options.timeoutMs ?? 120_000) : (args.timeout as number) * 1000;
	const shellArgs = createShellArguments(shellPath, args.command as string, platform);
	const provider = options.sandboxProvider ?? createSandboxProvider("process");
	const confined = await provider.confine(
		[shellPath, ...shellArgs],
		{
			mode: options.sandboxMode ?? "workspace-write",
			workspaceRoot: context.projectRoot,
			...(options.additionalWritableRoots?.length ? { additionalWritableRoots: options.additionalWritableRoots } : {}),
			sessionId: context.sessionId,
		},
		context.signal,
	);
	const [program, ...programArgs] = confined.argv;
	if (program === undefined) throw new Error("Sandbox returned an empty argv");
	const child = spawn(program, programArgs, {
		cwd: context.projectRoot,
		env: sandboxEnvironment(options.env, { roots, cwd: context.projectRoot }),
		stdio: ["ignore", "pipe", "pipe"],
		windowsHide: true,
		detached: platform !== "win32",
	});
	const decoder = new StringDecoder("utf8");
	const startedAt = (options.now ?? Date.now)();
	let outputBytes = 0;
	let sandboxOutput = "";
	let outputTruncated = false;
	let timedOut = false;
	let outputError: unknown;
	let pendingWrite: Promise<void> = Promise.resolve();
	const abort = () => terminateProcessTree(child, platform);
	const timeout = setTimeout(() => {
		timedOut = true;
		terminateProcessTree(child, platform);
	}, timeoutMs);
	context.signal?.addEventListener("abort", abort, { once: true });

	const writeChunk = (chunk: Buffer): void => {
		const remaining = MAX_OUTPUT_BYTES - outputBytes;
		if (remaining <= 0) {
			outputTruncated = true;
			return;
		}
		const accepted = chunk.length > remaining ? chunk.subarray(0, remaining) : chunk;
		outputBytes += accepted.length;
		if (accepted.length < chunk.length) outputTruncated = true;
		const decoded = decoder.write(accepted);
		sandboxOutput += decoded;
		if (!decoded || !context.writeOutput) return;
		child.stdout.pause();
		child.stderr.pause();
		pendingWrite = pendingWrite
			.then(() => context.writeOutput!(decoded))
			.catch((error: unknown) => {
				outputError = error;
				terminateProcessTree(child, platform);
			})
			.finally(() => {
				child.stdout.resume();
				child.stderr.resume();
			});
	};
	child.stdout.on("data", writeChunk);
	child.stderr.on("data", writeChunk);

	try {
		const exitCode = await waitForChild(child);
		await pendingWrite;
		if (outputError) throw outputError;
		if (context.signal?.aborted) throw abortError();
		const finalChunk = decoder.end();
		sandboxOutput += finalChunk;
		if (finalChunk && context.writeOutput) await context.writeOutput(finalChunk);
		const durationMs = Math.max(0, (options.now ?? Date.now)() - startedAt);
		const denied = exitCode !== 0 && isSandboxDenied(sandboxOutput, confined);
		const status = timedOut ? "timeout" : denied ? "sandbox-denied" : `exit=${exitCode}`;
		return {
			content: `${status} duration=${durationMs}ms${outputTruncated ? " output-truncated" : ""}`,
			isError: timedOut || exitCode !== 0,
		};
	} finally {
		clearTimeout(timeout);
		context.signal?.removeEventListener("abort", abort);
	}
}

export function createShellArguments(shellPath: string, command: string, platform: NodeJS.Platform): string[] {
	if (platform === "win32" && isPowerShell(shellPath)) {
		// Windows PowerShell 5.1 把管道输出按控制台 OEM 代码页编码（中文机器常为 936），
		// Node 侧按 UTF-8 解码会得到乱码。执行前把控制台输出编码切到 UTF-8；命令文本
		// 保持原样，审批卡与工具行里看到的仍是模型给出的那条命令。
		return [
			"-NoLogo",
			"-NoProfile",
			"-NonInteractive",
			"-Command",
			`[Console]::OutputEncoding = [Text.Encoding]::UTF8; ${command}`,
		];
	}
	if (platform === "win32" && isCmd(shellPath)) {
		// cmd.exe 不认 bash 的 --noprofile/-lc。管道输出没有控制台代码页，chcp 改不了
		// 已创建管道的字节编码，因此统一按 UTF-8 解码；git/node 等本机工具本身就是 UTF-8，
		// 只有 cmd 内建命令的中文可能乱码，需要中文时建议 shell_path 指 PowerShell。
		return ["/d", "/s", "/c", command];
	}
	if (platform === "win32") return ["--noprofile", "-lc", command];
	return ["-lc", command];
}

function isPowerShell(shellPath: string): boolean {
	return /(?:^|[\\/])(?:pwsh|powershell)(?:\.exe)?$/i.test(shellPath);
}

function isCmd(shellPath: string): boolean {
	return /(?:^|[\\/])cmd(?:\.exe)?$/i.test(shellPath);
}

function shellKind(shellPath: string): "bash" | "powershell" {
	return isPowerShell(shellPath) ? "powershell" : "bash";
}

function defaultShellFor(kind: "bash" | "powershell", platform: NodeJS.Platform, env: NodeJS.ProcessEnv): string {
	if (kind === "powershell") return platform === "win32" ? "powershell.exe" : "pwsh";
	return platform === "win32" ? "bash" : (env.SHELL ?? "/bin/sh");
}

function waitForChild(child: ReturnType<typeof spawn>): Promise<number> {
	return new Promise((resolve, reject) => {
		child.once("error", reject);
		child.once("close", (code) => resolve(code ?? 1));
	});
}

function abortError(): Error {
	const error = new Error("Shell execution aborted");
	error.name = "AbortError";
	return error;
}
