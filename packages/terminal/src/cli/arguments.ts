/** CLI 支持的命令及其解析后参数。 */
export type CliArguments =
	| { readonly command: "help" }
	| { readonly command: "version" }
	| { readonly command: "tui"; readonly sessionId?: string; readonly lastSession?: boolean }
	| {
			readonly command: "exec";
			readonly prompt?: string;
			readonly format: ExecOutputFormat;
			readonly sessionId?: string;
			readonly lastSession?: boolean;
			readonly approval?: ExecApprovalMode;
			readonly sandbox?: ExecSandboxMode;
	  }
	| { readonly command: "doctor" };

export type ExecArguments = Extract<CliArguments, { readonly command: "exec" }>;
export type ExecOutputFormat = "text" | "json";
export type ExecApprovalMode = "ask" | "auto" | "yolo";
export type ExecSandboxMode = "off" | "read-only" | "workspace-write" | "full-access";

/**
 * 解析命令行参数，不执行命令或触碰 Core 状态。
 * @param args 不含可执行文件路径与脚本路径的参数列表。
 * @returns 可直接交给 CLI 分发入口处理的命令与选项。
 * @throws 遇到未知选项、重复选项、缺少参数或不兼容的选项时抛出英文错误。
 */
export function parseCliArguments(args: readonly string[]): CliArguments {
	if (args.includes("--help")) return { command: "help" };
	if (args.includes("--version")) return { command: "version" };
	let command: "tui" | "exec" | "doctor" = "tui";
	let commandSpecified = false;
	let sessionId: string | undefined;
	let lastSession = false;
	let sessionOptionSpecified = false;
	let format: ExecOutputFormat = "text";
	let approval: ExecApprovalMode | undefined;
	let sandbox: ExecSandboxMode | undefined;
	let printSpecified = false;
	let literalPrompt = false;
	const promptParts: string[] = [];
	const combined = "Options --session/--resume/--last cannot be combined or repeated";
	const execOnly = "Options --format/--approval/--sandbox can only be used with exec";

	for (let index = 0; index < args.length; index += 1) {
		const argument = args[index];
		if (argument === undefined) continue;

		if (literalPrompt) {
			promptParts.push(argument);
			continue;
		}
		if (argument === "--") {
			if (command !== "exec") throw new Error("-- can only be used with exec");
			literalPrompt = true;
			continue;
		}
		if (argument === "-p" || argument === "--print") {
			if (printSpecified || commandSpecified) throw new Error("Print mode specified more than once");
			printSpecified = true;
			command = "exec";
			continue;
		}
		if (argument === "exec") {
			if (commandSpecified || printSpecified) throw new Error("Exec command specified more than once");
			command = "exec";
			commandSpecified = true;
			continue;
		}
		if (argument === "doctor") {
			if (commandSpecified || printSpecified) throw new Error("Only one command can be specified");
			command = "doctor";
			commandSpecified = true;
			continue;
		}

		if (argument === "--last") {
			if (sessionOptionSpecified) throw new Error(combined);
			sessionOptionSpecified = true;
			lastSession = true;
			continue;
		}

		if (argument === "--session" || argument === "--resume") {
			const value = args[index + 1];
			const hasValue = value !== undefined && !value.startsWith("--") && value.length > 0;
			// 无参 --resume 恢复当前项目最近会话（与 --last 等价）；--session 仍必须带值，
			// 否则拼错的 ID 会被静默当成「恢复最近」，风险太大。
			if (argument === "--resume" && !hasValue) {
				if (sessionOptionSpecified) throw new Error(combined);
				sessionOptionSpecified = true;
				lastSession = true;
				continue;
			}
			if (!hasValue) throw new Error(`Missing value for ${argument}`);
			index += 1;

			if (sessionOptionSpecified) throw new Error(combined);
			sessionOptionSpecified = true;
			sessionId = value;
			continue;
		}

		if (argument === "--format") {
			if (command !== "exec") throw new Error(execOnly);
			const value = requireValue(args, index, argument);
			if (value !== "text" && value !== "json") throw new Error(`Invalid format: ${value}`);
			format = value;
			index += 1;
			continue;
		}
		if (argument === "--approval") {
			if (command !== "exec") throw new Error(execOnly);
			const value = requireValue(args, index, argument);
			if (value !== "ask" && value !== "auto" && value !== "yolo") throw new Error(`Invalid approval mode: ${value}`);
			approval = value;
			index += 1;
			continue;
		}
		if (argument === "--sandbox") {
			if (command !== "exec") throw new Error(execOnly);
			const value = requireValue(args, index, argument);
			if (!SANDBOX_MODES.has(value)) throw new Error(`Invalid sandbox mode: ${value}`);
			sandbox = value as ExecSandboxMode;
			index += 1;
			continue;
		}

		if (argument.startsWith("-")) throw new Error(`Unknown option: ${argument}`);
		if (command !== "exec") throw new Error(`Unexpected argument: ${argument}`);
		promptParts.push(argument);
	}

	if (command === "doctor") {
		if (sessionId !== undefined || lastSession)
			throw new Error("Options --session/--resume/--last can only be used with the TUI or exec");
		return { command };
	}
	if (command === "exec") {
		return {
			command,
			...(promptParts.length > 0 ? { prompt: promptParts.join(" ") } : {}),
			format,
			...(sessionId !== undefined ? { sessionId } : {}),
			...(lastSession ? { lastSession: true } : {}),
			...(approval === undefined ? {} : { approval }),
			...(sandbox === undefined ? {} : { sandbox }),
		};
	}
	if (approval !== undefined || sandbox !== undefined) throw new Error(execOnly);
	return {
		command,
		...(sessionId !== undefined ? { sessionId } : {}),
		...(lastSession ? { lastSession: true } : {}),
	};
}

const SANDBOX_MODES = new Set<string>(["off", "read-only", "workspace-write", "full-access"]);

function requireValue(args: readonly string[], index: number, option: string): string {
	const value = args[index + 1];
	if (value === undefined || value.startsWith("--") || value.length === 0)
		throw new Error(`Missing value for ${option}`);
	return value;
}
