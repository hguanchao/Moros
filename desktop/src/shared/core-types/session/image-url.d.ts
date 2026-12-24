import { type SessionImageInput } from "./image-file.ts";
/** 解析结果条目；只需地址与协议族。 */
interface ResolvedAddress {
	readonly address: string;
	readonly family: number;
}
/** 可注入的 DNS 解析入口，测试用来模拟私网与多地址场景。 */
export type LookupAll = (
	hostname: string,
	options: {
		readonly all: true;
		readonly verbatim: true;
	},
) => Promise<readonly ResolvedAddress[]>;
export interface ImageUrlOptions {
	readonly fetch?: typeof fetch;
	readonly lookup?: LookupAll;
	readonly maxBytes?: number;
	readonly maxRedirects?: number;
	readonly timeoutMs?: number;
	readonly signal?: AbortSignal;
}
/**
 * 下载并校验一张网络图片。
 * @param value 图片 URL；仅支持 http/https。
 * @param options 可注入的 fetch/lookup 与预算覆盖。
 * @returns 可直接交给 `runSession({ images })` 的附件输入，`sourceUrl` 记录来源。
 * @throws URL 非法、目标为私网地址、HTTP 失败、内容过大或不是受支持的图片格式时抛出英文错误。
 */
export declare function prepareImageUrl(value: string, options?: ImageUrlOptions): Promise<SessionImageInput>;
/**
 * 地址是否属于不可访问的网段。
 * @param address IPv4/IPv6 字面量；无法识别时按不可访问处理。
 */
export declare function isBlockedAddress(address: string): boolean;
export {};
