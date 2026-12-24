export interface EnvironmentTool {
	readonly found: boolean;
	readonly path?: string;
	readonly version?: string;
}
export interface EnvironmentOptions {
	readonly platform?: NodeJS.Platform;
	readonly env?: NodeJS.ProcessEnv;
	readonly timeoutMs?: number;
}
/**
 * 探测常见本机开发工具及其版本，不会下载或安装任何程序。
 * @param options 平台、环境变量和版本探测超时配置。
 * @returns 工具名到探测结果的映射。
 */
export declare function detectEnvironment(options?: EnvironmentOptions): Promise<Record<string, EnvironmentTool>>;
