import { expect, it, vi } from "vitest";

import type { DesktopBridge, PreparedImage } from "../src/shared/contract.ts";
import { prepareUserMessageImages } from "../src/utils/user-message-edit.ts";

it("turns historical attachment bytes into a sendable Composer image", async () => {
	const metadata = { attachmentId: "old-id", mediaType: "image/png" as const, width: 1, height: 1, bytes: 2 };
	const dataUrl = "data:image/png;base64,AP8=";
	const prepared: PreparedImage = { id: "prepared-id", mediaType: "image/png", width: 1, height: 1, dataUrl, bytes: 2 };
	const attachmentRead = vi
		.fn<DesktopBridge["attachmentRead"]>()
		.mockResolvedValue({ ok: true, value: { ...metadata, dataUrl } });
	const imagesFromBytes = vi.fn<DesktopBridge["imagesFromBytes"]>().mockResolvedValue({ ok: true, value: prepared });

	await expect(prepareUserMessageImages({ attachmentRead, imagesFromBytes }, "source", [metadata])).resolves.toEqual([
		prepared,
	]);
	expect(attachmentRead).toHaveBeenCalledWith("source", "old-id");
	expect(imagesFromBytes).toHaveBeenCalledWith(new Uint8Array([0, 255]), "image/png");
});
