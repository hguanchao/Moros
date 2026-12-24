import type { SkillSummary } from "./skills.ts";
import type { WorkspaceInstructions } from "./instructions.ts";
import { type SpecStage } from "./specs.ts";
/**
 * Spec 模式段（条件）：仅 spec 工作流激活时追加；按阶段给出当前文档的产出要求。
 * 与计划模式同为只读叠加层，但产出是持久化的规格文档，且必须逐段获批。
 */
export declare function formatSpecSection(spec: { readonly slug: string; readonly stage: SpecStage }): string;
/**
 * 工作区约束节（ADR-16）：用户级 + 项目级 AGENTS.md，项目级在后。
 *
 * 节头把优先级明说给模型：项目级更具体、冲突时优先，但都不覆盖 harness 策略与
 * 使用者在对话里的直接指示。空节省略。
 */
export declare function formatConstraintSection(instructions: WorkspaceInstructions): string | undefined;
/**
 * 渲染技能清单节。
 * @param skills 当前会话可用的技能清单（用户级 + 项目级）。
 * @returns 节文本；清单为空时返回 undefined，整节省略。
 */
export declare function formatSkillsSection(skills: readonly SkillSummary[]): string | undefined;
/** 工具摘要：系统提示词只需要名称与一行描述，完整 schema 仍在 `tools` 请求字段里。 */
export interface ToolSummary {
	readonly name: string;
	readonly description: string;
}
/**
 * 渲染工具清单节。
 * @param tools 当轮实际装配的本地工具（内置 + skill/plan）。
 * @returns 节文本；空工具面返回 undefined，整节省略。
 */
export declare function formatToolsSection(tools: readonly ToolSummary[]): string | undefined;
/**
 * 渲染 MCP Server 工具节；与本地工具分开，避免远端工具混进内置工具清单。
 * @param tools 当轮实际装配的 MCP 工具。
 * @returns 节文本；没有 MCP 工具时返回 undefined，整节省略。
 */
export declare function formatMcpSection(tools: readonly ToolSummary[]): string | undefined;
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
export declare function buildSystemMessage(input: {
	readonly tools: readonly ToolSummary[];
	readonly mcpTools: readonly ToolSummary[];
	readonly plan: boolean;
	readonly spec?:
		| {
				readonly slug: string;
				readonly stage: SpecStage;
		  }
		| undefined;
	readonly skillsSection: string | undefined;
	readonly memorySection?: string | undefined;
	readonly workingDirectory: string | undefined;
	/** 全部可访问工作区根；缺省时等价于只有 workingDirectory。 */
	readonly workingDirectories?: readonly string[];
	readonly constraintSection: string | undefined;
}): string;
/**
 * 只读审查子会话（`/review`）的用户指令前缀；审查范围由调用方拼接在其后。
 * 与系统提示词同文件管理，保证模型可见的 harness 级文本只有一个出处。
 */
export declare const REVIEW_INSTRUCTION: string;
