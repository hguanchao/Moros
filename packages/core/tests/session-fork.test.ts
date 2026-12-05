import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "../src/core.ts";
import { AttachmentStore } from "../src/session/attachment-store.ts";

const roots: string[] = [];
const cores: Core[] = [];

afterEach(async () => {
	await Promise.all(cores.splice(0).map((core) => core.dispose()));
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

describe("Core 会话分叉", () => {
	it("只复制截止前的对话，并复制前序图片附件到新会话", async () => {
		const root = await mkdtemp(join(tmpdir(), "moros-session-fork-"));
		roots.push(root);
		const homeDir = join(root, "home");
		const projectRoot = join(root, "project");
		await mkdir(homeDir);
		await mkdir(projectRoot);
		const core = new Core({ homeDir });
		cores.push(core);
		const source = await core.createSession(projectRoot, { title: "source" });
		const attachmentId = "earlier-image";
		const imageBytes = Buffer.from([1, 2, 3]);
		await new AttachmentStore().put(source.directory, attachmentId, imageBytes);
		const earlier = await source.append({
			type: "user.input",
			payload: {
				text: "earlier image",
				images: [{ attachmentId, mediaType: "image/gif", width: 1, height: 1, bytes: imageBytes.byteLength }],
			},
		});
		const edited = await source.append({ type: "user.input", payload: { text: "original prompt" } });

		const forked = await core.forkSession(source, edited.seq - 1);
		const forkedEvents = await forked.session.events.read();

		expect(forked.copied).toBe(1);
		expect(forkedEvents.filter((event) => event.type === "user.input").map((event) => event.payload.text)).toEqual([
			"earlier image",
		]);
		expect((await source.events.read()).filter((event) => event.type === "user.input")).toHaveLength(2);
		expect(await core.readAttachment(forked.session.meta.id, attachmentId)).toMatchObject({
			attachmentId,
			data: imageBytes.toString("base64"),
		});
		expect(earlier.seq).toBe(2);
	});
});
