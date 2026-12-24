/** 将不可信 JSON 值收窄为普通对象，拒绝数组与 null。 */
export declare function parseJsonObject(raw: string, message: string): Record<string, unknown>;
/** 将不可信值收窄为普通对象。 */
export declare function asObject(value: unknown, message?: string): Record<string, unknown>;
/** 安全读取可能缺失的对象属性。 */
export declare function objectAt(value: unknown, key: string): Record<string, unknown> | undefined;
/** 安全读取字符串属性。 */
export declare function stringAt(value: unknown, key: string): string | undefined;
