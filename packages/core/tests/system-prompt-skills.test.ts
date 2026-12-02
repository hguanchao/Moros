import { describe, expect, it } from "vitest";

import {
	buildSystemMessage,
	formatConstraintSection,
	formatMcpSection,
	formatSkillsSection,
	formatToolsSection,
} from "../src/system-prompt.ts";
import type { SkillSummary } from "../src/skills.ts";

describe("技能清单提示词", () => {
	const skills: readonly SkillSummary[] = [
		{
			name: "greet",
			description: "问候用户",
			scope: "user",
			path: "C:/Users/someone/.moros/skills/greet/SKILL.md",
		},
	];

	it("清单只列名称、作用域与描述，不含 SKILL.md 绝对路径", () => {
		const section = formatSkillsSection(skills);
		expect(section).toContain("- greet (user): 问候用户");
		expect(section).not.toContain(skills[0]!.path);
		expect(section).not.toContain("SKILL.md");
		expect(section).toContain("skill tool");
	});

	it("空清单返回 undefined", () => {
		expect(formatSkillsSection([])).toBeUndefined();
	});

	it("buildSystemMessage 在有技能时仍能追加清单节", () => {
		const message = buildSystemMessage({
			tools: [],
			mcpTools: [],
			constraintSection: undefined,
			skillsSection: formatSkillsSection(skills),
			workingDirectory: undefined,
			plan: false,
		});
		expect(message).toContain("## Skills");
		expect(message).toContain("- greet (user): 问候用户");
	});

	it("静态主体包含角色、职责与 Working 六步", () => {
		const message = buildSystemMessage({
			tools: [],
			mcpTools: [],
			plan: false,
			skillsSection: undefined,
			workingDirectory: undefined,
			constraintSection: undefined,
		});
		expect(message).toContain("You are Moros.");
		expect(message).toContain("Help users inspect files, run commands, modify code");
		expect(message).toContain("## Working\n1. Clarify the outcome.");
	});

	it("工具清单只保留名称与 description 首句", () => {
		const section = formatToolsSection([
			{ name: "read", description: "Read a project file. Images return a description." },
			{ name: "bash", description: "Run a shell command. Commands require approval." },
		]);
		expect(section).toBe("## Tools\n- read: Read a project file.\n- bash: Run a shell command.");
	});

	it("空工具面省略 Tools 节", () => {
		expect(formatToolsSection([])).toBeUndefined();
	});

	it("空 MCP 面省略 MCP Server 节", () => {
		expect(formatMcpSection([])).toBeUndefined();
	});

	it("MCP 工具独立成节，不出现在 Tools 中", () => {
		const message = buildSystemMessage({
			tools: [{ name: "read", description: "Read a workspace file." }],
			mcpTools: [{ name: "github_search", description: "[MCP github] Search repositories." }],
			plan: false,
			skillsSection: undefined,
			workingDirectory: "E:/repo",
			constraintSection: undefined,
		});
		expect(message).toContain("## Tools\n- read: Read a workspace file.");
		expect(message).toContain("## MCP Server\n- github_search: [MCP github] Search repositories.");
		expect(message.indexOf("## Tools")).toBeLessThan(message.indexOf("## MCP Server"));
	});

	it("条件段顺序为 Plan mode → Tools → MCP Server → Skills → Workspace → Constraint", () => {
		const message = buildSystemMessage({
			tools: [{ name: "read", description: "Read a workspace file." }],
			mcpTools: [{ name: "github_search", description: "[MCP github] Search repositories." }],
			plan: true,
			skillsSection: formatSkillsSection(skills),
			workingDirectory: "E:/repo",
			constraintSection: formatConstraintSection({
				project: { path: "E:/repo/AGENTS.md", content: "Run tests.", truncated: false },
			}),
		});
		const headings = ["## Plan mode", "## Tools", "## MCP Server", "## Skills", "## Workspace", "## Constraint"];
		let previous = -1;
		for (const heading of headings) {
			const index = message.indexOf(heading);
			expect(index).toBeGreaterThan(previous);
			previous = index;
		}
	});

	it("Constraint 用缩进的 Markdown 代码块包裹 AGENTS.md 内容", () => {
		const section = formatConstraintSection({
			user: { path: "C:/Users/someone/.moros/AGENTS.md", content: "Use Chinese comments.", truncated: false },
			project: { path: "E:/repo/AGENTS.md", content: "Run tests.", truncated: false },
		});
		expect(section).toContain("- From C:/Users/someone/.moros/AGENTS.md:\n  ```\n  Use Chinese comments.\n  ```");
		expect(section).toContain("- From AGENTS.md in the project root:\n  ```\n  Run tests.\n  ```");
	});

	it("Constraint 内容含围栏时使用更长的围栏", () => {
		const section = formatConstraintSection({
			project: { path: "E:/repo/AGENTS.md", content: "```ts\nconst x = 1;\n```", truncated: false },
		});
		expect(section).toContain("````");
		expect(section).toContain("\n  ````");
	});
});
