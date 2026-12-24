import type { EventRecord } from "./events/schema.ts";
/**
 * Spec 工作流（规格驱动）：需求 → 设计 → 任务三份文档逐段产出、逐段人工确认。
 *
 * 文档落在 `<projectRoot>/.moros/specs/<slug>/`，只在对应阶段被批准后由内核写入——
 * 磁盘上的文件即「已批准」的事实源，会话重开后据它推断进行到哪个阶段。规格不进工作区
 * 快照、不占 file.changed（它不是任务改动的一部分）。
 */
export declare const SPEC_STAGES: readonly ["requirements", "design", "tasks"];
export type SpecStage = (typeof SPEC_STAGES)[number];
/** 进行到哪一步：三个产出阶段之一，或全部文档已就绪（进入实现）。 */
export type SpecProgress = SpecStage | "implementation";
/** 阶段对应的文档文件名。 */
export declare const SPEC_STAGE_FILES: Readonly<Record<SpecStage, string>>;
/** specs 根目录（项目相对路径，用于提示词与展示）。 */
export declare const SPECS_RELATIVE_DIRECTORY = ".moros/specs";
/** 规格目录的绝对路径。 */
export declare function specsRoot(projectRoot: string): string;
/** 单个规格目录的绝对路径；slug 必须已通过 assertSpecSlug。 */
export declare function specDirectory(projectRoot: string, slug: string): string;
/** 规格目录的项目相对路径（正斜杠），用于提示词里的文件引用。 */
export declare function specRelativeDirectory(slug: string): string;
/** 校验外部传入的 slug（/spec resume 的用户输入）：非空、无路径成分、无控制字符。 */
export declare function assertSpecSlug(slug: string): string;
/** 从目标文本派生的 slug 基名：剥掉路径非法字符与控制字符，空白收成连字符。 */
export declare function specSlugFromGoal(goal: string): string;
/**
 * 为新规格分配目录名：从目标派生，同名时追加 -2、-3 序号去重。
 * @param projectRoot 项目根目录。
 * @param goal 用户给出的规格目标。
 * @param now 时间源，测试注入用。
 */
export declare function allocateSpecSlug(projectRoot: string, goal: string, now?: () => Date): Promise<string>;
/** 规格目录是否已存在（resume 校验用；只看存在性，不读内容）。 */
export declare function specExists(projectRoot: string, slug: string): Promise<boolean>;
/** 读取某个规格已进行到哪一步：第一个缺失的文档即当前阶段；三份齐了即待实现。 */
export declare function inferSpecProgress(projectRoot: string, slug: string): Promise<SpecProgress>;
/** 创建规格目录（幂等；首次落盘前先建目录，让文件系统立刻有迹可循）。 */
export declare function ensureSpecDirectory(projectRoot: string, slug: string): Promise<void>;
/**
 * 写入一份已批准的规格文档（原子替换，允许覆盖——修订后的再次批准会重写）。
 * @returns 写入的文件绝对路径。
 */
export declare function writeSpecDocument(
	projectRoot: string,
	slug: string,
	stage: SpecStage,
	content: string,
): Promise<string>;
/**
 * 取事件流里指定阶段最后一次规格提交的正文（spec 工具调用载荷）。
 *
 * 批准时以事件流为准而不是内存暂存：应用重启后点击旧的提交卡也走同一条路径。
 */
export declare function latestSpecSubmission(events: readonly EventRecord[], stage: SpecStage): string | undefined;
/** 阶段推进：requirements → design → tasks → 无（tasks 之后进入实现）。 */
export declare function nextSpecStage(stage: SpecStage): SpecStage | undefined;
/**
 * 阶段批准后交给模型的继续指令；批准阶段的文档已落盘，指令引用其相对路径。
 * 与 plan 的 `Implement this plan:` 同一定位：作为用户消息重新进入上下文。
 */
export declare function specStagePrompt(slug: string, stage: SpecStage): string;
/** 全部文档获批后交给模型的实现指令：整轮实现 + todo 跟踪任务进度。 */
export declare function specImplementationPrompt(slug: string): string;
