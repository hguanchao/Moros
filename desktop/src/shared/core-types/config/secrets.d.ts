export interface SecretResolverOptions {
	env?: NodeJS.ProcessEnv;
	runCommand?: (command: string, signal?: AbortSignal) => Promise<string>;
	signal?: AbortSignal;
}
/** 解析环境变量或 !command 密钥，并在失败信息中隐藏原始值。 */
export declare function resolveSecret(value: string, options?: SecretResolverOptions): Promise<string>;
/**
 * 递归把疑似密钥的字段值替换成 `***`。
 *
 * 判据是「键名匹配 api_key / authorization / cookie / secret / token / password」且值为
 * 字符串；命中后只替换值、保留键，便于对照配置结构排查问题。用于把配置或请求写进日志、
 * 会话导出与错误信息时脱敏。
 */
export declare function redactSecrets(value: unknown): unknown;
/** 用系统默认 shell 执行 `!command`；不继承 stdin，输出超过 64 KB 时提前终止。 */
export declare function runSecretCommand(command: string, signal?: AbortSignal): Promise<string>;
