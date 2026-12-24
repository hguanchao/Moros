import { readFile } from "node:fs/promises";
import { z } from "zod";
export declare const LspServerSchema: z.ZodObject<
	{
		id: z.ZodString;
		languageIds: z.ZodDefault<z.ZodArray<z.ZodString>>;
		extensions: z.ZodDefault<z.ZodArray<z.ZodString>>;
		command: z.ZodString;
		args: z.ZodDefault<z.ZodArray<z.ZodString>>;
		initializationOptions: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodUnknown>>;
		settings: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodUnknown>>;
	},
	z.core.$strict
>;
export type LspServerConfig = z.infer<typeof LspServerSchema>;
export declare const LspConfigFileSchema: z.ZodObject<
	{
		enabled: z.ZodDefault<z.ZodBoolean>;
		defaults: z.ZodDefault<z.ZodBoolean>;
		servers: z.ZodDefault<
			z.ZodArray<
				z.ZodObject<
					{
						id: z.ZodString;
						languageIds: z.ZodDefault<z.ZodArray<z.ZodString>>;
						extensions: z.ZodDefault<z.ZodArray<z.ZodString>>;
						command: z.ZodString;
						args: z.ZodDefault<z.ZodArray<z.ZodString>>;
						initializationOptions: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodUnknown>>;
						settings: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodUnknown>>;
					},
					z.core.$strict
				>
			>
		>;
	},
	z.core.$strict
>;
export type LspConfigFile = z.infer<typeof LspConfigFileSchema>;
export interface LspConfigOptions {
	readonly homeDir: string;
	readonly projectRoot: string;
	readonly readFile?: typeof readFile;
	readonly isTrusted?: (projectRoot: string) => Promise<boolean>;
	readonly onWarning?: (message: string) => void;
}
/** 未显式配置 server 时用的本地发现项；真正能否使用取决于对应命令是否安装。 */
export declare const DEFAULT_LSP_SERVERS: readonly LspServerConfig[];
/** 用户级配置先于项目级；项目级仅在信任工作区后读取，避免仓库内配置直接启动命令。 */
export declare function loadLspConfig(options: LspConfigOptions): Promise<LspConfigFile>;
/** lsp.json 固定位置：用户级全局与项目级工作区。 */
export declare function lspConfigPaths(homeDir: string, projectRoot: string): readonly string[];
export declare function languageIdForFile(filePath: string): string | undefined;
export declare function mergeServers(
	base: readonly LspServerConfig[],
	overrides: readonly LspServerConfig[],
): LspServerConfig[];
