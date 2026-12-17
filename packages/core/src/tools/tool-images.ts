import { randomUUID } from "node:crypto";

import type { UserInputImage } from "../events/schema.ts";
import type { ToolImageInput } from "../harness/types.ts";
import type { AttachmentStore } from "../session/attachment-store.ts";
import { prepareImageBuffer } from "../session/image-file.ts";

/** 工具返回的图片先落到会话附件目录，事件流只保存可审计的元数据。 */
export async function storeToolImages(
	images: readonly ToolImageInput[],
	options: { readonly attachments?: AttachmentStore; readonly sessionDirectory?: string },
): Promise<readonly UserInputImage[]> {
	if (images.length === 0) return [];
	if (!options.attachments || !options.sessionDirectory) throw new Error("Tool image storage is not configured");
	const stored: UserInputImage[] = [];
	for (const image of images) {
		const bytes = Buffer.from(image.data, "base64");
		const prepared = prepareImageBuffer(bytes);
		const attachmentId = randomUUID().replaceAll("-", "");
		await options.attachments.put(options.sessionDirectory, attachmentId, bytes);
		stored.push({
			attachmentId,
			mediaType: prepared.mediaType,
			width: prepared.width,
			height: prepared.height,
			bytes: bytes.byteLength,
		});
	}
	return stored;
}
