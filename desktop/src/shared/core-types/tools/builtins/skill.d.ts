import type { ToolDefinition } from "../../harness/types.ts";
import { type SkillSummary } from "../../skills.ts";
/**
 * 建立「按名称加载技能正文」工具。
 *
 * 技能目录通常在项目根之外（~/.moros、~/.agents 等），走 read 工具会被路径沙箱拒绝；
 * 该工具不声明 paths()，由管线跳过沙箱解析，直接从已发现的技能清单里按名取正文。
 * 清单由 Core 在每轮构造工具时注入，保证工具与系统提示词里的技能一致。
 * @param skills 当前会话可用技能（用户级 + 项目级，已按信任过滤）。
 */
export declare function createSkillTool(skills: readonly SkillSummary[]): ToolDefinition;
