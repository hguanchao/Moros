import { type AppConfig, type ConfigSkip, type ProvidersFile } from "./schema.ts";
export interface ConfigLoaderOptions {
	homeDir: string;
	projectRoot?: string;
}
export interface LoadedConfig {
	config: AppConfig;
	providers: ProvidersFile;
	/** 逐条容错跳过的坏条目/未知键清单；空数组表示全量通过（ADR-15）。 */
	skipped: readonly ConfigSkip[];
}
/** 加载 providers 注册表，并按 project > global > defaults 合并 TOML 配置。 */
export declare function loadConfig(options: ConfigLoaderOptions): Promise<LoadedConfig>;
