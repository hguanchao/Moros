import type { UserInputImage } from "@moros/core/events/schema.ts";
import type { DesktopBridge, PreparedImage } from "../shared/contract.ts";
import { call } from "../api/api.ts";

export interface HistoricalUserMessage {
	readonly inputSeq: number;
	readonly text: string;
	readonly images: readonly UserInputImage[];
}

/** 历史附件需重新准备成 Composer 可发送的图片。 */
export function prepareUserMessageImages(
	bridge: Pick<DesktopBridge, "attachmentRead" | "imagesFromBytes">,
	sessionId: string,
	attachments: readonly UserInputImage[],
): Promise<PreparedImage[]> {
	return Promise.all(
		attachments.map(async (attachment) => {
			const content = await call(bridge.attachmentRead(sessionId, attachment.attachmentId));
			// CSP 只允许 data: 用作图片资源，直接解码而不发起 fetch。
			const base64 = content.dataUrl.slice(content.dataUrl.indexOf(",") + 1);
			const bytes = Uint8Array.from(atob(base64), (byte) => byte.charCodeAt(0));
			return call(bridge.imagesFromBytes(bytes, content.mediaType));
		}),
	);
}
