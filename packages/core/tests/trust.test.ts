import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import type { AppConfig } from "../src/config/schema.ts";
import {
	requiresWorkspaceTrust,
	resolveWorkspaceTrust,
	trustPromptSkillFiles,
	workspaceTrustResources,
} from "../src/trust.ts";
import { normalizeProjectRoot } from "../src/session/project-dir.ts";

const roots: string[] = [];

afterEach(async () => {
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function makeProject(): Promise<string> {
	const root = await mkdtemp(join(tmpdir(), "moros-trust-"));
	roots.push(root);
	return root;
}

/** 只带 trusts 表的配置；其余字段对信任判定无影响。 */
function configWith(trusts: Record<string, boolean> | undefined): AppConfig {
	return { trusts } as unknown as AppConfig;
}

describe("工作区信任：资源探测", () => {
	it("空目录不需要信任", async () => {
		const root = await makeProject();
		expect(await workspaceTrustResources(root)).toEqual({});
		expect(await requiresWorkspaceTrust(root)).toBe(false);
	});

	it("project.toml、skills 目录、AGENTS.md 各自触发信任要求", async () => {
		const withConfig = await makeProject();
		await mkdir(join(withConfig, ".moros"), { recursive: true });
		await writeFile(join(withConfig, ".moros", "project.toml"), "");
		expect(await requiresWorkspaceTrust(withConfig)).toBe(true);
		expect((await workspaceTrustResources(withConfig)).projectConfig).toContain("project.toml");

		const withAgents = await makeProject();
		await writeFile(join(withAgents, "AGENTS.md"), "# 指令\n");
		expect(await requiresWorkspaceTrust(withAgents)).toBe(true);
		expect((await workspaceTrustResources(withAgents)).agentsFile).toContain("AGENTS.md");

		const withSkills = await makeProject();
		await mkdir(join(withSkills, ".moros", "skills"), { recursive: true });
		expect(await requiresWorkspaceTrust(withSkills)).toBe(true);
		expect((await workspaceTrustResources(withSkills)).skillsDirectory).toContain("skills");
	});
});

describe("工作区信任：结论解析", () => {
	it("没有需要信任的资源时直接视为可信", async () => {
		const root = await makeProject();
		expect(await resolveWorkspaceTrust(configWith(undefined), root)).toBe(true);
	});

	it("仅本次运行的信任优先于 [trusts] 表", async () => {
		const root = await makeProject();
		await writeFile(join(root, "AGENTS.md"), "# 指令\n");
		const sessionTrusted = new Set([normalizeProjectRoot(root)]);
		expect(await resolveWorkspaceTrust(configWith({ [root]: false }), root, sessionTrusted)).toBe(true);
	});

	it("[trusts] 表的决定生效，且子目录继承祖先结论", async () => {
		const root = await makeProject();
		const child = join(root, "packages", "app");
		await mkdir(child, { recursive: true });
		await writeFile(join(child, "AGENTS.md"), "# 指令\n");

		expect(await resolveWorkspaceTrust(configWith({ [root]: true }), child)).toBe(true);
		expect(await resolveWorkspaceTrust(configWith({ [root]: false }), child)).toBe(false);
	});

	it("有资源但未决定时返回 null，交给端侧询问", async () => {
		const root = await makeProject();
		await writeFile(join(root, "AGENTS.md"), "# 指令\n");
		expect(await resolveWorkspaceTrust(configWith(undefined), root)).toBeNull();
	});
});

describe("工作区信任：技能清单", () => {
	it("只列出含 SKILL.md 的技能目录，并按路径排序", async () => {
		const root = await makeProject();
		const skills = join(root, "skills");
		await mkdir(join(skills, "b-skill"), { recursive: true });
		await mkdir(join(skills, "a-skill"), { recursive: true });
		await mkdir(join(skills, "empty"), { recursive: true });
		await writeFile(join(skills, "a-skill", "SKILL.md"), "# a\n");
		await writeFile(join(skills, "b-skill", "SKILL.md"), "# b\n");

		expect(await trustPromptSkillFiles(skills)).toEqual([
			join(skills, "a-skill", "SKILL.md"),
			join(skills, "b-skill", "SKILL.md"),
		]);
	});

	it("目录不存在时返回空清单", async () => {
		const root = await makeProject();
		expect(await trustPromptSkillFiles(join(root, "missing"))).toEqual([]);
	});
});
