import type { ImageMediaType } from "../llm/types.ts";
/** 一张已完成缩放与格式转换、准备附加到会话输入的图片。 */
export interface SessionImageInput {
	/** MIME 类型仅允许 PNG、JPEG、WebP 与 GIF。 */
	readonly mediaType: ImageMediaType;
	/** 已预处理图片的标准 Base64 内容。 */
	readonly data: string;
	/** 图片像素宽度，最大 2000。 */
	readonly width: number;
	/** 图片像素高度，最大 2000。 */
	readonly height: number;
	/** 来源 URL；仅网络图片带此字段，用于事件审计。 */
	readonly sourceUrl?: string;
}
/**
 * 读取并校验本地图片，返回可直接交给 `runSession({ images })` 的附件输入。
 * 本模块不缩放、不转码：尺寸超过限制或格式不支持时抛错，由用户端先处理。
 * @param projectRoot 用于解析相对路径的项目根目录。
 * @param path 图片文件路径；相对路径基于 projectRoot 解析。
 * @returns 标准 Base64 的图片数据与像素尺寸。
 * @throws 文件缺失、格式不支持或无法解析、边长超过 2000 像素时抛出英文错误。
 */
export declare function prepareImageFile(projectRoot: string, path: string): Promise<SessionImageInput>;
/**
 * 校验内存中的图片字节（粘贴、拖拽），返回可直接交给 `runSession({ images })` 的附件输入。
 * 与文件入口共用尺寸与格式规则，不缩放、不转码。
 * @param bytes 图片原始字节。
 * @throws 格式不支持、头部损坏或边长超过 2000 像素时抛出英文错误。
 */
export declare function prepareImageBuffer(bytes: Buffer): SessionImageInput;
