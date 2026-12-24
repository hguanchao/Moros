import type { CanonicalMessage, CanonicalPart } from "./types.ts";
/** 校验图片部件中的 MIME 类型与 Base64 编码。 */
export declare function validateImagePart(part: CanonicalPart): void;
/** 在发请求前验证规范消息中的所有图片部件。 */
export declare function validateMessages(messages: readonly CanonicalMessage[]): void;
