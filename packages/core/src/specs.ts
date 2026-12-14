import { access, mkdir } from "node:fs/promises";
import { join, resolve, sep } from "node:path";

import { z } from "zod";

import { atomicWriteFile } from "./atomic-file.ts";
import type { EventRecord } from "./events/schema.ts";

/**
 * Spec 工作流（规格驱动）：需求 → 设计 → 任务三份文档逐段产出、逐段人工确认。
 *
 * 文档落在 `<projectRoot>/.moros/specs/<slug>/`，只在对应阶段被批准后由内核写入——
 * 磁盘上的文件即「已批准」的事实源，会话重开后据它推断进行到哪个阶段。规格不进工作区
 * 快照、不占 file.changed（它不是任务改动的一部分）。
 */

export const SPEC_STAGES = ["requirements", "design", "tasks"] as const;
export type SpecStage = (typeof SPEC_STAGES)[number];
/** 进行到哪一步：三个产出阶段之一，或全部文档已就绪（进入实现）。 */
export type SpecProgress = SpecStage | "implementation";

/** 阶段对应的文档文件名。 */
export const SPEC_STAGE_FILES: Readonly<Record<SpecStage, string>> = {
	requirements: "requirements.md",
	design: "design.md",
	tasks: "tasks.md",
};

/** specs 根目录（项目相对路径，用于提示词与展示）。 */
export const SPECS_RELATIVE_DIRECTORY = ".moros/specs";

/** 规格目录的绝对路径。 */
export function specsRoot(projectRoot: string): string {
	return join(resolve(projectRoot), ".moros", "specs");
}

/** 单个规格目录的绝对路径；slug 必须已通过 assertSpecSlug。 */
export function specDirectory(projectRoot: string, slug: string): string {
	const root = specsRoot(projectRoot);
	const directory = join(root, slug);
	// 防目录逃逸：slug 已挡掉分隔符，这里再做一次包含性断言兜底。
	if (directory !== root && !directory.startsWith(root + sep)) throw new Error(`Invalid spec slug: ${slug}`);
	return directory;
}

/** 规格目录的项目相对路径（正斜杠），用于提示词里的文件引用。 */
export function specRelativeDirectory(slug: string): string {
	return `${SPECS_RELATIVE_DIRECTORY}/${slug}`;
}

/** 校验外部传入的 slug（/spec resume 的用户输入）：非空、无路径成分、无控制字符。 */
export function assertSpecSlug(slug: string): string {
	const trimmed = slug.trim();
	if (trimmed.length === 0) throw new Error("Spec name is required");
	if (trimmed === "." || trimmed === "..") throw new Error(`Invalid spec name: ${slug}`);
	// eslint-disable-next-line no-control-regex
	if (/[\\/\u0000-\u001f]/.test(trimmed)) throw new Error(`Invalid spec name: ${slug}`);
	return trimmed;
}

/** 从目标文本派生的 slug 基名：剥掉路径非法字符与控制字符，空白收成连字符。 */
export function specSlugFromGoal(goal: string): string {
	const base = goal
		.trim()
		// eslint-disable-next-line no-control-regex
		.replaceAll(/[\\/:*?"<>|\u0000-\u001f]/g, " ")
		.replaceAll(/\s+/g, "-")
		.replace(/^[.-]+|[.-]+$/g, "");
	return [...base]
		.slice(0, 40)
		.join("")
		.replace(/[.-]+$/, "");
}

/** 本地时间戳 slug：目标无法派生名字时的兜底。 */
function timestampSlug(now: Date): string {
	const pad = (value: number): string => String(value).padStart(2, "0");
	return `spec-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
}

async function exists(path: string): Promise<boolean> {
	try {
		await access(path);
		return true;
	} catch {
		return false;
	}
}

/**
 * 为新规格分配目录名：从目标派生，同名时追加 -2、-3 序号去重。
 * @param projectRoot 项目根目录。
 * @param goal 用户给出的规格目标。
 * @param now 时间源，测试注入用。
 */
export async function allocateSpecSlug(
	projectRoot: string,
	goal: string,
	now: () => Date = () => new Date(),
): Promise<string> {
	const root = specsRoot(projectRoot);
	const derived = specSlugFromGoal(goal);
	const base = derived.length > 0 ? derived : timestampSlug(now());
	let slug = base;
	for (let index = 2; ; index += 1) {
		if (!(await exists(join(root, slug)))) return slug;
		if (index > 99) throw new Error(`Too many specs named "${base}"`);
		slug = `${base}-${index}`;
	}
}

/** 规格目录是否已存在（resume 校验用；只看存在性，不读内容）。 */
export async function specExists(projectRoot: string, slug: string): Promise<boolean> {
	return exists(specDirectory(projectRoot, slug));
}

/** 读取某个规格已进行到哪一步：第一个缺失的文档即当前阶段；三份齐了即待实现。 */
export async function inferSpecProgress(projectRoot: string, slug: string): Promise<SpecProgress> {
	const directory = specDirectory(projectRoot, slug);
	for (const stage of SPEC_STAGES) {
		if (!(await exists(join(directory, SPEC_STAGE_FILES[stage])))) return stage;
	}
	return "implementation";
}

/** 创建规格目录（幂等；首次落盘前先建目录，让文件系统立刻有迹可循）。 */
export async function ensureSpecDirectory(projectRoot: string, slug: string): Promise<void> {
	await mkdir(specDirectory(projectRoot, slug), { recursive: true });
}

/**
 * 写入一份已批准的规格文档（原子替换，允许覆盖——修订后的再次批准会重写）。
 * @returns 写入的文件绝对路径。
 */
export async function writeSpecDocument(
	projectRoot: string,
	slug: string,
	stage: SpecStage,
	content: string,
): Promise<string> {
	const path = join(specDirectory(projectRoot, slug), SPEC_STAGE_FILES[stage]);
	await atomicWriteFile(path, content.endsWith("\n") ? content : `${content}\n`);
	return path;
}

const SpecSubmissionSchema = z.object({ stage: z.enum(SPEC_STAGES), content: z.string().min(1) });

/**
 * 取事件流里指定阶段最后一次规格提交的正文（spec 工具调用载荷）。
 *
 * 批准时以事件流为准而不是内存暂存：应用重启后点击旧的提交卡也走同一条路径。
 */
export function latestSpecSubmission(events: readonly EventRecord[], stage: SpecStage): string | undefined {
	for (let index = events.length - 1; index >= 0; index -= 1) {
		const event = events[index];
		if (event === undefined || event.type !== "tool.call" || event.payload.tool !== "spec") continue;
		const parsed = SpecSubmissionSchema.safeParse(event.payload.args);
		if (parsed.success && parsed.data.stage === stage) return parsed.data.content;
	}
	return undefined;
}

/** 阶段推进：requirements → design → tasks → 无（tasks 之后进入实现）。 */
export function nextSpecStage(stage: SpecStage): SpecStage | undefined {
	const index = SPEC_STAGES.indexOf(stage);
	return SPEC_STAGES[index + 1];
}

/**
 * 阶段批准后交给模型的继续指令；批准阶段的文档已落盘，指令引用其相对路径。
 * 与 plan 的 `Implement this plan:` 同一定位：作为用户消息重新进入上下文。
 */
export function specStagePrompt(slug: string, stage: SpecStage): string {
	const directory = specRelativeDirectory(slug);
	switch (stage) {
		case "design":
			return (
				`Spec "${slug}": the requirements are approved and saved to ${directory}/requirements.md. ` +
				`Read them first, then produce the design document: the technical approach, interfaces and data changes, ` +
				`a file-level change plan, risks, and the test strategy. Submit it with the spec tool (stage "design").`
			);
		case "tasks":
			return (
				`Spec "${slug}": the design is approved and saved to ${directory}/design.md. ` +
				`Read it first, then produce the task list: ordered, independently verifiable implementation tasks; ` +
				`each states what to change, where, and how to verify it. Submit it with the spec tool (stage "tasks").`
			);
		case "requirements":
			return (
				`Spec "${slug}": resume at the requirements stage (directory ${directory}/). ` +
				`Explore the workspace as needed, then submit the requirements document with the spec tool ` +
				`(stage "requirements"): the goal, scope in and out, and numbered requirements with acceptance criteria.`
			);
	}
}

/** 全部文档获批后交给模型的实现指令：整轮实现 + todo 跟踪任务进度。 */
export function specImplementationPrompt(slug: string): string {
	return (
		`Spec "${slug}" is approved; the documents are at ${specRelativeDirectory(slug)}/. ` +
		`Read requirements.md, design.md, and tasks.md, then implement the spec: follow tasks.md in order, ` +
		`keep the task list updated with the todo tool (exactly one item in_progress at a time), ` +
		`re-read files before changing them, and verify each task before marking it done.`
	);
}
