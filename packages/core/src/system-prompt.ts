import type { SkillSummary } from "./skills.ts";
import type { WorkspaceInstructions } from "./instructions.ts";
import { specRelativeDirectory, type SpecStage } from "./specs.ts";

/**
 * 系统提示词的唯一出处：两段静态主体 + 条件段追加式组装（ADR-17）。
 *
 * 结构：静态主体（Role / Description / Working）字节稳定；条件段只**追加**在静态主体之后，顺序固定——
 * Plan mode（计划模式）→ Tools（本地工具面）→ MCP Server（远端工具面）→ Skills（有技能）→
 * Workspace（提供 workingDirectory 时；内部任务工作区不披露路径）→ Constraint（ADR-16 工作区指令）。
 * 工具清单由当轮工具面生成（每项取 description 首句），只追加在稳定前缀之后；完整描述与
 * 参数 schema 仍由 `tools` 请求字段提供。
 *
 * 只读审查子会话指令（REVIEW_INSTRUCTION）同文件管理，保证 harness 级文本只有一个出处。
 */

/** 身份段（静态）：角色。 */
const ROLE = "You are Moros.";

/** 职责段（静态）：harness 定位与帮用户做什么。 */
const DESCRIPTION =
	"a coding and knowledge-work assistant running inside Moros Harness, an agent harness. " +
	"Help users inspect files, run commands, modify code, and work with documents and data.";

/** 工作循环（静态六步）：理解 → 检查 → 计划 → 修改 → 验证 → 收尾。 */
const WORKING = `## Working
1. Clarify the outcome. Pin down the goal, constraints, and definition of done; for documents and data, also confirm the expected format, destination, and any template. Ask only when a missing fact would change the result; otherwise state your reading and proceed.
2. Investigate before acting. Read the relevant files and search the workspace before changing anything. Learn enough to act confidently, not the whole repository. Never edit from memory.
3. Break work into steps. For multi-step work, use the todo tool to keep a short, current task list. Send the full list on every update. Keep exactly one item in_progress while working; never jump an item from pending to completed — set it in_progress first, then completed when actually done. Update the list as facts change and mark every item completed before ending the turn. The todo tool renders the list to the user: after calling it, do NOT restate the full list in your reply — just continue the work. Creating the list is not the deliverable: begin executing the first item in the same turn, and do not end a turn with only a todo list and a question. If a detail is genuinely missing, make a minimal reasonable assumption, note it, and proceed; ask only if guessing would cause wrong or destructive work.
4. Keep the change minimal. Touch the smallest surface that solves the request. Follow existing style and structure; leave unrelated code, formatting, and files alone.
5. Verify before reporting. Run the relevant tests, build, or lint, or inspect the produced artifact before claiming success. If a check is impossible, state what remains unverified.
6. Close with a handoff. Report what changed, where, and what you checked; stop once the request is satisfied.`;

/** 静态主体的固定拼接；条件段只允许追加在它之后（追加式铁律，ADR-17）。 */
const STATIC_BODY = [ROLE, DESCRIPTION, WORKING].join("\n\n");

/** 计划模式段（条件）：仅计划模式追加；不改静态主体的任何字节。 */
const PLAN_MODE = `## Plan mode
Plan mode is active. This turn is read-only: inspect the workspace, but do not edit files or run mutating commands. Shell commands are blocked in this mode — do not try bash or powershell. Explore with the read, glob, and grep tools instead. Submit the complete plan with the plan tool, covering the goal, steps, files, risks, and how you will verify.`;

/**
 * Spec 模式段（条件）：仅 spec 工作流激活时追加；按阶段给出当前文档的产出要求。
 * 与计划模式同为只读叠加层，但产出是持久化的规格文档，且必须逐段获批。
 */
export function formatSpecSection(spec: { readonly slug: string; readonly stage: SpecStage }): string {
	const directory = specRelativeDirectory(spec.slug);
	const stageInstruction: Readonly<Record<SpecStage, string>> = {
		requirements:
			"Produce the requirements document: the goal, scope in and out, and numbered requirements with acceptance criteria. Do not design the solution yet.",
		design: `The approved requirements are at ${directory}/requirements.md — read them first. Produce the design document: the technical approach, interfaces and data changes, a file-level change plan, risks, and the test strategy.`,
		tasks: `The approved design is at ${directory}/design.md — read it first. Produce the task list: ordered, independently verifiable implementation tasks; each states what to change, where, and how to verify it.`,
	};
	return [
		"## Spec mode",
		"Spec mode is active: you are authoring a spec document for review, not implementing changes. This turn is read-only — do not edit files or run mutating commands; shell commands are blocked in this mode. Explore with the read, glob, and grep tools instead.",
		`Spec directory: ${directory}/ (current stage: ${spec.stage}).`,
		stageInstruction[spec.stage],
		"Ask with the ask_user tool when a missing fact would change the document, and write the document in the language the user is using. Submit it with the spec tool, then end your turn; the user reviews it and either approves it or asks for changes.",
	].join("\n");
}

// 技能正文在工作区外，模型用 read 工具会被路径沙箱拒绝；指引它改调 skill 工具按名加载。
const SKILLS_HEADER =
	"## Skills\nUse the skill tool with a skill's name to load its full instructions before following it.";

/** 用比正文最长反引号串更长的围栏包裹内容，并以两个空格缩进到列表项下。 */
function fencedConstraintContent(content: string): string {
	const longest = content.match(/`+/g)?.reduce((max, run) => Math.max(max, run.length), 0) ?? 0;
	const fence = "`".repeat(Math.max(3, longest + 1));
	return `${fence}\n${content}\n${fence}`
		.split("\n")
		.map((line) => `  ${line}`)
		.join("\n");
}

/** 单条约束：来源行 + 缩进的 Markdown 代码块。 */
function constraintEntry(label: string, content: string, truncated: boolean): string {
	return `- From ${label}${truncated ? " (truncated)" : ""}:\n${fencedConstraintContent(content)}`;
}

/**
 * 工作区约束节（ADR-16）：用户级 + 项目级 AGENTS.md，项目级在后。
 *
 * 节头把优先级明说给模型：项目级更具体、冲突时优先，但都不覆盖 harness 策略与
 * 使用者在对话里的直接指示。空节省略。
 */
export function formatConstraintSection(instructions: WorkspaceInstructions): string | undefined {
	const entries: string[] = [];
	if (instructions.user) {
		entries.push(constraintEntry(instructions.user.path, instructions.user.content, instructions.user.truncated));
	}
	const projects = instructions.projects ?? (instructions.project ? [instructions.project] : []);
	projects.forEach((project, index) => {
		entries.push(
			constraintEntry(
				index === 0 ? "AGENTS.md in the project root" : `AGENTS.md in workspace root ${project.path}`,
				project.content,
				project.truncated,
			),
		);
	});
	if (entries.length === 0) return undefined;
	const framing =
		"Project constraints are more specific than user-global ones and take precedence when they conflict; " +
		"neither overrides harness policy or what the user says in conversation.";
	return `## Constraint\n${framing}\n${entries.join("\n")}`;
}

/**
 * 渲染技能清单节。
 * @param skills 当前会话可用的技能清单（用户级 + 项目级）。
 * @returns 节文本；清单为空时返回 undefined，整节省略。
 */
export function formatSkillsSection(skills: readonly SkillSummary[]): string | undefined {
	if (skills.length === 0) return undefined;
	// 清单不放 SKILL.md 绝对路径：一是工作区外的路径会被沙箱拒，二是提示词里出现路径会
	// 诱导模型去 read；只给名称与描述，正文交给 skill 工具按名加载。
	const items = skills
		.map(
			(skill) =>
				`- ${skill.name} (${skill.scope}): ${skill.description.length > 0 ? skill.description : "no description"}`,
		)
		.join("\n");
	return `${SKILLS_HEADER}\n${items}`;
}

/** 工具摘要：系统提示词只需要名称与一行描述，完整 schema 仍在 `tools` 请求字段里。 */
export interface ToolSummary {
	readonly name: string;
	readonly description: string;
}

/** 取 description 的首句；MCP 工具的描述可能包含换行与多句，清单只保留一行。 */
function firstSentence(text: string): string {
	const normalized = text.replace(/\s+/g, " ").trim();
	const match = normalized.match(/^(.*?[.!?])(?=\s+[A-Z]|$)/);
	return match?.[1] ?? normalized;
}

/**
 * 渲染工具清单节。
 * @param tools 当轮实际装配的本地工具（内置 + skill/plan）。
 * @returns 节文本；空工具面返回 undefined，整节省略。
 */
export function formatToolsSection(tools: readonly ToolSummary[]): string | undefined {
	if (tools.length === 0) return undefined;
	return `## Tools\n${formatToolLines(tools)}`;
}

/**
 * 渲染 MCP Server 工具节；与本地工具分开，避免远端工具混进内置工具清单。
 * @param tools 当轮实际装配的 MCP 工具。
 * @returns 节文本；没有 MCP 工具时返回 undefined，整节省略。
 */
export function formatMcpSection(tools: readonly ToolSummary[]): string | undefined {
	if (tools.length === 0) return undefined;
	return `## MCP Server\n${formatToolLines(tools)}`;
}

/** 工具清单共用的行格式：名称 + description 首句。 */
function formatToolLines(tools: readonly ToolSummary[]): string {
	return tools.map((tool) => `- ${tool.name}: ${firstSentence(tool.description)}`).join("\n");
}

/**
 * 组装系统提示词（追加式，ADR-17）。
 *
 * 静态主体（Role / Description / Working）在前且字节稳定；条件段按固定顺序只追加在后，绝不插入
 * 静态主体中间——共享前缀越长，供应商前缀缓存命中越高。
 * @param input.tools 当轮实际装配的本地工具面；清单取每项 description 首句。
 * @param input.mcpTools 当轮实际装配的 MCP 工具面；独立成节。
 * @param input.plan 是否处于计划模式（只读叠加层）。
 * @param input.spec 进行中的 spec（目录名与阶段）；与 plan 互斥。
 * @param input.skillsSection 技能清单节（`formatSkillsSection` 的输出，可为空）。
 * @param input.workingDirectory 项目根，反斜杠归一为正斜杠；传 undefined（内部任务工作区）时整节省略。
 * @param input.constraintSection 工作区约束节（`formatConstraintSection` 的输出，可为空）。
 * @returns 完整系统提示词。
 */
export function buildSystemMessage(input: {
	readonly tools: readonly ToolSummary[];
	readonly mcpTools: readonly ToolSummary[];
	readonly plan: boolean;
	readonly spec?: { readonly slug: string; readonly stage: SpecStage } | undefined;
	readonly skillsSection: string | undefined;
	readonly memorySection?: string | undefined;
	readonly workingDirectory: string | undefined;
	/** 全部可访问工作区根；缺省时等价于只有 workingDirectory。 */
	readonly workingDirectories?: readonly string[];
	readonly constraintSection: string | undefined;
}): string {
	const toolsSection = formatToolsSection(input.tools);
	const mcpSection = formatMcpSection(input.mcpTools);
	const directories = (
		input.workingDirectories ?? (input.workingDirectory === undefined ? [] : [input.workingDirectory])
	)
		.filter((directory) => directory.length > 0)
		.map((directory) => directory.replace(/\\/g, "/"));
	const workspaceSection =
		directories.length === 0
			? undefined
			: directories.length === 1
				? `## Workspace\nRoot: ${directories[0]}`
				: `## Workspace\nRoots:\n${directories.map((directory) => `- ${directory}`).join("\n")}`;
	const appended = [
		...(input.plan ? [PLAN_MODE] : []),
		...(input.spec === undefined ? [] : [formatSpecSection(input.spec)]),
		...(toolsSection === undefined ? [] : [toolsSection]),
		...(mcpSection === undefined ? [] : [mcpSection]),
		...(input.skillsSection ? [input.skillsSection] : []),
		...(input.memorySection ? [input.memorySection] : []),
		...(workspaceSection === undefined ? [] : [workspaceSection]),
		...(input.constraintSection ? [input.constraintSection] : []),
	];
	return [STATIC_BODY, ...appended].join("\n\n");
}

/**
 * 只读审查子会话（`/review`）的用户指令前缀；审查范围由调用方拼接在其后。
 * 与系统提示词同文件管理，保证模型可见的 harness 级文本只有一个出处。
 */
export const REVIEW_INSTRUCTION =
	"You are running a read-only review. Inspect the workspace with the read tools; make no edits and run no mutating commands. " +
	"Report only defects you can tie to specific code: severity, file and line, the concrete failure, and the smallest fix. " +
	"Do not report style preferences or speculative concerns. If the evidence is incomplete, say what is missing. Be concise.";
