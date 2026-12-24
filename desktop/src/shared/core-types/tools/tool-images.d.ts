import type { UserInputImage } from "../events/schema.ts";
import type { ToolImageInput } from "../harness/types.ts";
import type { AttachmentStore } from "../session/attachment-store.ts";
/** 工具返回的图片先落到会话附件目录，事件流只保存可审计的元数据。 */
export declare function storeToolImages(
	images: readonly ToolImageInput[],
	options: {
		readonly attachments?: AttachmentStore;
		readonly sessionDirectory?: string;
	},
): Promise<readonly UserInputImage[]>;
