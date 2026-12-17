import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";
import { join, resolve } from "node:path";

import { z } from "zod";

import { isMissingPath } from "../fs-error.ts";
import { isRecord } from "../guards.ts";

export const HOOK_EVENT_NAMES = [
	"SessionStart",
	"UserPromptSubmit",
	"PermissionRequest",
	"PreToolUse",
	"PostToolUse",
	"Stop",
	"SessionEnd",
] as const;

export type HookEventName = (typeof HOOK_EVENT_NAMES)[number];

const HookHandlerConfigSchema = z
	.object({
		command: z.string().min(1),
		matcher: z.string().optional(),
		timeoutMs: z.number().int().min(100).max(600_000).optional(),
	})
	.strict();

const HookEventsSchema = z
	.object({
		SessionStart: z.array(HookHandlerConfigSchema).optional(),
		UserPromptSubmit: z.array(HookHandlerConfigSchema).optional(),
		PermissionRequest: z.array(HookHandlerConfigSchema).optional(),
		PreToolUse: z.array(HookHandlerConfigSchema).optional(),
		PostToolUse: z.array(HookHandlerConfigSchema).optional(),
		Stop: z.array(HookHandlerConfigSchema).optional(),
		SessionEnd: z.array(HookHandlerConfigSchema).optional(),
	})
	.strict();

export const HooksFileSchema = z
	.object({
		enabled: z.boolean().default(true),
		hooks: HookEventsSchema.default({}),
	})
	.strict();

export type HookHandlerConfig = z.infer<typeof HookHandlerConfigSchema>;
type ConfiguredHookHandler = HookHandlerConfig & { readonly event: HookEventName };
export type HooksFile = z.infer<typeof HooksFileSchema>;

export interface HookInput {
	readonly event: HookEventName;
	readonly sessionId: string;
	readonly projectRoot: string;
	readonly cwd: string;
	readonly timestamp: string;
	readonly prompt?: string;
	readonly tool?: string;
	readonly toolInput?: unknown;
	readonly toolResult?: unknown;
	readonly isError?: boolean;
	readonly reason?: string;
	readonly finalText?: string;
}

export interface HookDecision {
	readonly decision?: "allow" | "deny";
	readonly reason?: string;
	readonly additionalContext?: string;
}

export interface HookOutcome {
	readonly decisions: readonly HookDecision[];
	readonly additionalContext: string;
	readonly denied: boolean;
	readonly reason?: string;
}

export interface HookTriggerInput extends Omit<HookInput, "event" | "timestamp" | "cwd"> {
	readonly cwd?: string;
	readonly timestamp?: string;
	readonly signal?: AbortSignal;
}

export interface HookRunner {
	run(event: HookEventName, input: HookInput, signal?: AbortSignal): Promise<HookOutcome>;
}

export interface HookManagerOptions {
	readonly homeDir: string;
	readonly onWarning?: (message: string) => void;
	readonly env?: NodeJS.ProcessEnv;
	readonly spawnProcess?: typeof spawn;
	readonly readFile?: typeof readFile;
	/** 项目级 hooks 属于可执行工作区内容；未信任时只加载用户级配置。 */
	readonly isTrusted?: (projectRoot: string) => Promise<boolean>;
}

const DEFAULT_HOOK_TIMEOUT_MS = 30_000;
const HOOK_OUTPUT_LIMIT = 16 * 1024;
const CONTEXT_EVENTS = new Set<HookEventName>(["SessionStart", "UserPromptSubmit", "Stop"]);

/** 用户级与项目级 hook 配置；命令以 stdin 收 JSON，stdout 返回决定，退出码 2 表示阻断。 */
export class HookManager implements HookRunner {
	readonly #homeDir: string;
	readonly #onWarning?: (message: string) => void;
	readonly #env: NodeJS.ProcessEnv | undefined;
	readonly #spawnProcess: typeof spawn;
	readonly #readFile: typeof readFile;
	readonly #isTrusted?: (projectRoot: string) => Promise<boolean>;
	readonly #loaded = new Map<string, Promise<readonly ConfiguredHookHandler[]>>();

	constructor(options: HookManagerOptions) {
		this.#homeDir = options.homeDir;
		this.#env = options.env;
		this.#spawnProcess = options.spawnProcess ?? spawn;
		this.#readFile = options.readFile ?? readFile;
		if (options.onWarning) this.#onWarning = options.onWarning;
		if (options.isTrusted) this.#isTrusted = options.isTrusted;
	}

	async run(event: HookEventName, input: HookInput, signal?: AbortSignal): Promise<HookOutcome> {
		const handlers = await this.#handlers(event, input.projectRoot);
		const results = await Promise.all(
			handlers.map(async (handler) => {
				if (!matchesHook(handler.matcher, input.tool)) return undefined;
				try {
					return await this.#execute(handler, event, input, signal);
				} catch (error) {
					this.#warn(`${event} hook failed: ${errorText(error)}`);
					return undefined;
				}
			}),
		);
		const decisions = results.filter((decision): decision is HookDecision => decision !== undefined);
		const denied = decisions.some((decision) => decision.decision === "deny");
		const reason = decisions.find((decision) => decision.decision === "deny")?.reason;
		const contexts = decisions
			.map((decision) => decision.additionalContext?.trim() ?? "")
			.filter((context) => context.length > 0);
		const outcome: HookOutcome = {
			decisions,
			additionalContext: contexts.join("\n\n"),
			denied,
			...(reason === undefined ? {} : { reason }),
		};
		return outcome;
	}

	async #handlers(event: HookEventName, projectRoot: string): Promise<readonly ConfiguredHookHandler[]> {
		const all = await this.#load(projectRoot);
		return all.filter((entry) => entry.event === event);
	}

	#load(projectRoot: string): Promise<readonly ConfiguredHookHandler[]> {
		const key = `${this.#homeDir}\u0000${projectRoot}`;
		let pending = this.#loaded.get(key);
		if (!pending) {
			pending = this.#loadFiles(projectRoot);
			this.#loaded.set(key, pending);
		}
		return pending;
	}

	async #loadFiles(projectRoot: string): Promise<readonly ConfiguredHookHandler[]> {
		const allPaths = hookFilePaths(this.#homeDir, projectRoot);
		const paths = await this.#trustedPaths(projectRoot, allPaths);
		const entries: ConfiguredHookHandler[] = [];
		for (const path of paths) {
			let raw: string;
			try {
				raw = await this.#readFile(path, "utf8");
			} catch (error) {
				if (!isMissingPath(error)) this.#warn(`Could not read hooks config ${path}: ${errorText(error)}`);
				continue;
			}
			let rawConfig: unknown;
			try {
				rawConfig = JSON.parse(raw);
			} catch (error) {
				this.#warn(`Invalid hooks config ${path}: ${errorText(error)}`);
				continue;
			}
			const parsed = HooksFileSchema.safeParse(rawConfig);
			if (!parsed.success) {
				this.#warn(`Invalid hooks config ${path}: ${parsed.error.issues[0]?.message ?? "invalid schema"}`);
				continue;
			}
			if (!parsed.data.enabled) continue;
			for (const event of HOOK_EVENT_NAMES) {
				for (const handler of parsed.data.hooks[event] ?? []) entries.push({ ...handler, event });
			}
		}
		return entries;
	}

	async #trustedPaths(projectRoot: string, paths: readonly string[]): Promise<readonly string[]> {
		if (!this.#isTrusted) return paths;
		try {
			if (await this.#isTrusted(projectRoot)) return paths;
		} catch (error) {
			this.#warn(`Could not verify workspace trust for hooks: ${errorText(error)}`);
		}
		return paths.slice(0, 1);
	}

	async #execute(
		handler: HookHandlerConfig,
		event: HookEventName,
		input: HookInput,
		signal?: AbortSignal,
	): Promise<HookDecision | undefined> {
		const child = this.#spawnProcess(handler.command, {
			cwd: input.projectRoot,
			...(this.#env ? { env: this.#env } : {}),
			shell: true,
			stdio: ["pipe", "pipe", "pipe"],
			...(signal ? { signal } : {}),
		});
		let stdout = "";
		let stderr = "";
		child.stdout?.on("data", (chunk: Buffer | string) => {
			if (stdout.length < HOOK_OUTPUT_LIMIT) stdout += chunk.toString();
		});
		child.stderr?.on("data", (chunk: Buffer | string) => {
			if (stderr.length < HOOK_OUTPUT_LIMIT) stderr += chunk.toString();
		});
		child.stdin?.on("error", () => undefined);
		child.stdin?.end(`${JSON.stringify(input)}\n`);

		const timer = setTimeout(() => child.kill(), handler.timeoutMs ?? DEFAULT_HOOK_TIMEOUT_MS);
		timer.unref();
		let exitCode: number | null;
		try {
			exitCode = await new Promise<number | null>((done, fail) => {
				child.once("error", fail);
				child.once("close", (code) => done(code));
			});
		} finally {
			clearTimeout(timer);
		}
		if (exitCode === 2) {
			return {
				decision: "deny",
				reason: stderr.trim() || "Blocked by hook",
			};
		}
		if (exitCode !== 0) {
			this.#warn(`${event} hook exited with ${exitCode ?? "signal"}: ${stderr.trim().slice(0, 200)}`);
			return undefined;
		}
		return parseHookOutput(stdout, event, this.#onWarning);
	}

	#warn(message: string): void {
		this.#onWarning?.(message);
	}
}

/** 配置文件位置：用户级先于项目级，同名事件按文件顺序追加。 */
export function hookFilePaths(homeDir: string, projectRoot: string): readonly string[] {
	return [join(homeDir, ".moros", "hooks.json"), join(resolve(projectRoot), ".moros", "hooks.json")];
}

/** 解析 hook 配置；返回值保留默认字段，供测试与设置页复用。 */
export function parseHooksFile(raw: string): HooksFile {
	return HooksFileSchema.parse(JSON.parse(raw));
}

function matchesHook(matcher: string | undefined, tool: string | undefined): boolean {
	if (matcher === undefined || matcher.trim() === "" || matcher.trim() === "*") return true;
	if (tool === undefined) return false;
	return matcher
		.split(",")
		.map((entry) => entry.trim())
		.some((entry) => entry === "*" || entry === tool);
}

function parseHookOutput(
	stdout: string,
	event: HookEventName,
	onWarning?: (message: string) => void,
): HookDecision | undefined {
	const text = stdout.trim();
	if (text.length === 0) return undefined;
	if (text.startsWith("{")) {
		let raw: unknown;
		try {
			raw = JSON.parse(text);
		} catch {
			onWarning?.(`${event} hook returned invalid JSON`);
			return undefined;
		}
		const parsed = z
			.object({
				decision: z.enum(["allow", "deny"]).optional(),
				reason: z.string().optional(),
				additionalContext: z.string().optional(),
			})
			.passthrough()
			.safeParse(raw);
		if (!parsed.success) {
			onWarning?.(`${event} hook returned invalid decision JSON`);
			return undefined;
		}
		const { decision, reason, additionalContext } = parsed.data;
		return {
			...(decision === undefined ? {} : { decision }),
			...(reason === undefined ? {} : { reason }),
			...(additionalContext === undefined ? {} : { additionalContext }),
		};
	}
	if (CONTEXT_EVENTS.has(event)) return { additionalContext: text };
	return undefined;
}

function errorText(error: unknown): string {
	if (isRecord(error) && typeof error.message === "string") return error.message;
	return String(error);
}
