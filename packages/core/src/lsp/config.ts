import { readFile } from "node:fs/promises";
import { join, resolve } from "node:path";

import { z } from "zod";

import { isMissingPath } from "../fs-error.ts";
import { isRecord } from "../guards.ts";

export const LspServerSchema = z
	.object({
		id: z.string().min(1),
		languageIds: z.array(z.string().min(1)).default([]),
		extensions: z.array(z.string().min(1)).default([]),
		command: z.string().min(1),
		args: z.array(z.string()).default(["--stdio"]),
		initializationOptions: z.record(z.string(), z.unknown()).optional(),
		settings: z.record(z.string(), z.unknown()).optional(),
	})
	.strict();

export type LspServerConfig = z.infer<typeof LspServerSchema>;

export const LspConfigFileSchema = z
	.object({
		enabled: z.boolean().default(true),
		defaults: z.boolean().default(true),
		servers: z.array(LspServerSchema).default([]),
	})
	.strict();

export type LspConfigFile = z.infer<typeof LspConfigFileSchema>;

export interface LspConfigOptions {
	readonly homeDir: string;
	readonly projectRoot: string;
	readonly readFile?: typeof readFile;
	readonly isTrusted?: (projectRoot: string) => Promise<boolean>;
	readonly onWarning?: (message: string) => void;
}

/** 未显式配置 server 时用的本地发现项；真正能否使用取决于对应命令是否安装。 */
export const DEFAULT_LSP_SERVERS: readonly LspServerConfig[] = [
	{
		id: "typescript",
		languageIds: ["typescript", "typescriptreact", "javascript", "javascriptreact"],
		extensions: [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"],
		command: "typescript-language-server",
		args: ["--stdio"],
	},
	{
		id: "python",
		languageIds: ["python"],
		extensions: [".py", ".pyi"],
		command: "pyright-langserver",
		args: ["--stdio"],
	},
	{
		id: "rust",
		languageIds: ["rust"],
		extensions: [".rs"],
		command: "rust-analyzer",
		args: [],
	},
	{
		id: "go",
		languageIds: ["go"],
		extensions: [".go"],
		command: "gopls",
		args: [],
	},
	{
		id: "clangd",
		languageIds: ["c", "cpp", "objc", "objcpp"],
		extensions: [".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".hh", ".hxx"],
		command: "clangd",
		args: [],
	},
];

/** 用户级配置先于项目级；项目级仅在信任工作区后读取，避免仓库内配置直接启动命令。 */
export async function loadLspConfig(options: LspConfigOptions): Promise<LspConfigFile> {
	const read = options.readFile ?? readFile;
	const paths = lspConfigPaths(options.homeDir, options.projectRoot);
	const configs: LspConfigFile[] = [];
	for (const [index, path] of paths.entries()) {
		if (index === 1 && !(await trusted(options))) continue;
		let raw: string;
		try {
			raw = await read(path, "utf8");
		} catch (error) {
			if (!isMissingPath(error)) options.onWarning?.(`Could not read LSP config ${path}: ${errorText(error)}`);
			continue;
		}
		let parsedValue: unknown;
		try {
			parsedValue = JSON.parse(raw);
		} catch (error) {
			options.onWarning?.(`Invalid LSP config ${path}: ${errorText(error)}`);
			continue;
		}
		const parsed = LspConfigFileSchema.safeParse(parsedValue);
		if (!parsed.success) {
			options.onWarning?.(`Invalid LSP config ${path}: ${parsed.error.issues[0]?.message ?? "invalid schema"}`);
			continue;
		}
		configs.push(parsed.data);
	}
	if (configs.length === 0) return { enabled: true, defaults: true, servers: [] };
	const effective = configs.reduce(mergeConfigs);
	if (effective.defaults) effective.servers = mergeServers(DEFAULT_LSP_SERVERS, effective.servers);
	return effective;
}

/** lsp.json 固定位置：用户级全局与项目级工作区。 */
export function lspConfigPaths(homeDir: string, projectRoot: string): readonly string[] {
	return [join(homeDir, ".moros", "lsp.json"), join(resolve(projectRoot), ".moros", "lsp.json")];
}

export function languageIdForFile(filePath: string): string | undefined {
	const dot = filePath.lastIndexOf(".");
	if (dot < 0) return undefined;
	const extension = filePath.slice(dot).toLowerCase();
	return LANGUAGE_IDS[extension];
}

export function mergeServers(
	base: readonly LspServerConfig[],
	overrides: readonly LspServerConfig[],
): LspServerConfig[] {
	const result = new Map(base.map((server) => [server.id, server]));
	for (const server of overrides) result.set(server.id, server);
	return [...result.values()];
}

function mergeConfigs(base: LspConfigFile, override: LspConfigFile): LspConfigFile {
	return {
		enabled: base.enabled && override.enabled,
		defaults: base.defaults && override.defaults,
		servers: mergeServers(base.servers, override.servers),
	};
}

async function trusted(options: LspConfigOptions): Promise<boolean> {
	if (!options.isTrusted) return true;
	try {
		return await options.isTrusted(options.projectRoot);
	} catch (error) {
		options.onWarning?.(`Could not verify workspace trust for LSP config: ${errorText(error)}`);
		return false;
	}
}

const LANGUAGE_IDS: Readonly<Record<string, string>> = {
	".ts": "typescript",
	".tsx": "typescriptreact",
	".mts": "typescript",
	".cts": "typescript",
	".js": "javascript",
	".jsx": "javascriptreact",
	".mjs": "javascript",
	".cjs": "javascript",
	".json": "json",
	".jsonc": "jsonc",
	".md": "markdown",
	".css": "css",
	".scss": "scss",
	".less": "less",
	".html": "html",
	".vue": "vue",
	".py": "python",
	".pyi": "python",
	".rs": "rust",
	".go": "go",
	".c": "c",
	".h": "c",
	".cc": "cpp",
	".cpp": "cpp",
	".cxx": "cpp",
	".hpp": "cpp",
	".hh": "cpp",
	".hxx": "cpp",
	".java": "java",
	".cs": "csharp",
	".rb": "ruby",
	".php": "php",
	".sh": "shellscript",
	".sql": "sql",
};

function errorText(error: unknown): string {
	if (isRecord(error) && typeof error.message === "string") return error.message;
	return String(error);
}
