export type RandomBytes = (size: number) => Uint8Array;
/**
 * 生成会话 ID：26 字符小写 ULID = 10 字符 UTC 毫秒时间戳 + 16 字符 CSPRNG 随机段。
 *
 * 前 10 字符按时间递增，字典序即创建时间序，因此 `sessions/<ph>/<sid>/` 布局无需改动；
 * UTC 毫秒不受时区、夏令时影响，80 位随机让同一毫秒内的撞名概率可忽略（撞名另由
 * `SessionManager.#reserveSessionDirectory` 兜底）。
 *
 * 纯函数，不保留进程级时间戳/计数器状态：时钟与随机源都由调用方注入，便于测试
 * 并做到「随机、时钟可替换，禁止隐藏全局单例」。系统时钟回拨时
 * 字典序可能倒退，但会话列表排序键是 `createdAt`，功能不依赖 ID 的顺序。
 *
 * @param now 生成时刻，默认当前时间。
 * @param random 密码学随机字节源，默认 `node:crypto.randomBytes`。
 */
export declare function createSessionId(now?: Date, random?: RandomBytes | undefined): string;
