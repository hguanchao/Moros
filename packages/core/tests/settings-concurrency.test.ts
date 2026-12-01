import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "@moros/core/core.ts";

const homes: string[] = [];

afterEach(async () => {
	await Promise.all(homes.splice(0).map((home) => rm(home, { recursive: true, force: true })));
});

describe("全局设置并发写入", () => {
	it("多个设置补丁并发提交时串行落盘，不互相覆盖", async () => {
		const home = await mkdtemp(join(tmpdir(), "moros-settings-"));
		homes.push(home);
		const core = new Core({ homeDir: home });
		try {
			await Promise.all([
				core.updateSettings({ approval: "auto" }),
				core.updateSettings({ ui: { theme: "dark" } }),
				core.updateSettings({ reasoningEffort: "high" }),
			]);

			const settings = await core.getSettings();
			expect(settings.config.approval).toBe("auto");
			expect(settings.config.ui.theme).toBe("dark");
			expect(settings.config.reasoningEffort).toBe("high");
		} finally {
			await core.dispose();
		}
	});
});
