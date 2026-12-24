/** 初始化结果：`created` 是本次真正新建的文件；`errors` 是 best-effort 失败的原因。 */
export interface BootstrapResult {
	readonly created: readonly string[];
	readonly errors: readonly string[];
}
/**
 * 幂等地创建 `~/.moros/providers.json` 与 `~/.moros/config.toml`。
 *
 * 用排他写（`wx`）保证并发启动或已有配置时都不覆盖；文件已存在是最常见的正常路径。
 *
 * @param homeDir 用户主目录；配置为 `<homeDir>/.moros/` 下两个文件。
 */
export declare function ensureConfigFiles(homeDir: string): Promise<BootstrapResult>;
