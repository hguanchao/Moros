/**
 * 内联预算：超过即落盘。
 *
 * 取值对齐主流 agent 的 30–40 KB 档（Claude Code Bash 30,000 字符、Gemini CLI 40,000 字符、
 * OpenHands 30,000 字符）。8 KiB 会让普通网页结果必然落盘，模型每次都要多花几轮回来读。
 */
export declare const DEFAULT_SPILL_THRESHOLD: number;
/** 回读已落盘结果时的内联上限：回读不再落盘，靠这个上限防止一次读回撑爆上下文。 */
export declare const SPILL_READBACK_MAX_BYTES: number;
/** read 单次返回的字节上限：低于落盘阈值，读取自身不会触发落盘。 */
export declare const READ_RESULT_MAX_BYTES: number;
export interface OutputCollectorOptions {
	readonly threshold: number;
	readonly directory?: string;
	readonly name: string;
	readonly maxBytes?: number;
}
export interface CollectedOutput {
	readonly text: string;
	readonly spillPath?: string;
	readonly truncated: boolean;
}
/** 低于阈值时在内存中收集输出，超过阈值后串行追加到 spill 文件。 */
export declare class OutputCollector {
	#private;
	constructor(options: OutputCollectorOptions);
	/** 追加一个输出块，并按序写入已打开的 spill 文件。 */
	write(chunk: string): Promise<void>;
	/** 完成输出收集并返回模型可见文本。 */
	finish(): Promise<CollectedOutput>;
}
