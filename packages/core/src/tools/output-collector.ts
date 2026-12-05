import { randomUUID } from "node:crypto";
import { mkdir, open, type FileHandle } from "node:fs/promises";
import { dirname, join } from "node:path";

/**
 * 内联预算：超过即落盘。
 *
 * 取值对齐主流 agent 的 30–40 KB 档（Claude Code Bash 30,000 字符、Gemini CLI 40,000 字符、
 * OpenHands 30,000 字符）。8 KiB 会让普通网页结果必然落盘，模型每次都要多花几轮回来读。
 */
export const DEFAULT_SPILL_THRESHOLD = 32 * 1024;
/** spill 预览的头部字节数：够看清结果开头的结构与标题。 */
const PREVIEW_HEAD_BYTES = 2 * 1024;
/** spill 预览的尾部字节数：错误信息与结论通常落在末尾。 */
const PREVIEW_TAIL_BYTES = 1024;
/** 回读已落盘结果时的内联上限：回读不再落盘，靠这个上限防止一次读回撑爆上下文。 */
export const SPILL_READBACK_MAX_BYTES = 64 * 1024;
/** read 单次返回的字节上限：低于落盘阈值，读取自身不会触发落盘。 */
export const READ_RESULT_MAX_BYTES = 16 * 1024;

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
export class OutputCollector {
	readonly #options: OutputCollectorOptions;
	readonly #maxBytes: number;
	#text = "";
	#head = "";
	#tail = "";
	#byteLength = 0;
	#lineBreaks = 0;
	#endsWithNewline = false;
	#spillPath: string | undefined;
	#file: FileHandle | undefined;
	#truncated = false;
	#pending: Promise<void> = Promise.resolve();

	constructor(options: OutputCollectorOptions) {
		this.#options = options;
		this.#maxBytes = options.maxBytes ?? 16 * 1024 * 1024;
	}

	/** 追加一个输出块，并按序写入已打开的 spill 文件。 */
	async write(chunk: string): Promise<void> {
		const operation = this.#pending.then(() => this.#writeChunk(chunk));
		this.#pending = operation.catch(() => undefined);
		await operation;
	}

	/** 完成输出收集并返回模型可见文本。 */
	async finish(): Promise<CollectedOutput> {
		await this.#pending;
		if (this.#file) {
			await this.#file.sync();
			await this.#file.close();
			this.#file = undefined;
			return {
				text: this.#spillNotice(),
				...(this.#spillPath ? { spillPath: this.#spillPath } : {}),
				truncated: this.#truncated,
			};
		}
		return {
			text: this.#truncated ? `${this.#text}\n[Output truncated at the configured safety limit.]` : this.#text,
			truncated: this.#truncated,
		};
	}

	async #writeChunk(chunk: string): Promise<void> {
		if (!chunk || this.#truncated) return;
		const remaining = this.#maxBytes - this.#byteLength;
		const buffer = Buffer.from(chunk, "utf8");
		// 命中上限时回退到字符边界，避免把半个汉字/代理对写进结果与预览
		const accepted =
			buffer.length > remaining ? buffer.subarray(0, backOffToCharBoundary(buffer, Math.max(0, remaining))) : buffer;
		const value = accepted.toString("utf8");
		this.#byteLength += accepted.length;
		this.#lineBreaks += countNewlines(accepted);
		this.#endsWithNewline = accepted.length > 0 ? accepted[accepted.length - 1] === 0x0a : this.#endsWithNewline;
		// 预览按字节封顶：文案承诺的是 KB，按 UTF-16 码元截断在中文下会到 2–4 倍
		this.#head = headBytes(this.#head + value, PREVIEW_HEAD_BYTES);
		this.#tail = tailBytes(this.#tail + value, PREVIEW_TAIL_BYTES);
		if (buffer.length > remaining) this.#truncated = true;

		if (
			!this.#file &&
			this.#options.threshold > 0 &&
			this.#byteLength > this.#options.threshold &&
			this.#options.directory
		) {
			const safeName = this.#options.name.replace(/[^A-Za-z0-9_-]/g, "_");
			this.#spillPath = join(this.#options.directory, `${safeName}-${randomUUID()}.log`);
			await mkdir(dirname(this.#spillPath), { recursive: true });
			this.#file = await open(this.#spillPath, "wx");
			await this.#file.writeFile(this.#text, "utf8");
			this.#text = "";
		}
		if (this.#file) await this.#file.writeFile(accepted);
		else this.#text += value;
	}

	/**
	 * 落盘后的模型可见文本：路径、规模、头尾预览与续读方式。
	 *
	 * 只给路径与 1 KB 头预览时，模型既不知道文件多大，也不知道一次能读多少行，
	 * 只能靠 Select-String / Skip 反复猜，猜错就多一轮往返。
	 */
	#spillNotice(): string {
		const lines = this.#byteLength === 0 ? 0 : this.#lineBreaks + (this.#endsWithNewline ? 0 : 1);
		const preview = this.#tail.length > 0 ? `${this.#head}\n...\n${this.#tail}` : this.#head;
		const limit = this.#truncated ? "\n[Output truncated at the configured safety limit.]" : "";
		const readKiB = Math.round(READ_RESULT_MAX_BYTES / 1024);
		return (
			`Full output saved to ${this.#spillPath} (${lines} lines, ${this.#byteLength} bytes)\n` +
			`Preview (first 2 KB, then last 1 KB):\n${preview}${limit}\n` +
			`[Read the file with the read tool when the preview is not enough; offset is a line number and one read returns at most ${readKiB} KiB.]`
		);
	}
}

/** 统计字节里的换行数；不解码，避免在多字节字符边界上出错。 */
function countNewlines(buffer: Buffer): number {
	let count = 0;
	for (const byte of buffer) if (byte === 0x0a) count += 1;
	return count;
}

/** 保留开头的字节预算。 */
function headBytes(text: string, limit: number): string {
	const buffer = Buffer.from(text, "utf8");
	if (buffer.length <= limit) return text;
	return buffer.subarray(0, backOffToCharBoundary(buffer, limit)).toString("utf8");
}

/** 保留末尾的字节预算；起点同样要落在字符边界上。 */
function tailBytes(text: string, limit: number): string {
	const buffer = Buffer.from(text, "utf8");
	if (buffer.length <= limit) return text;
	let start = buffer.length - limit;
	while (start < buffer.length && (buffer[start]! & 0xc0) === 0x80) start += 1;
	return buffer.subarray(start).toString("utf8");
}

/** 从 end 向前回退到 UTF-8 字符起始字节：续字节形如 10xxxxxx。 */
function backOffToCharBoundary(buffer: Buffer, end: number): number {
	let index = end;
	while (index > 0 && (buffer[index]! & 0xc0) === 0x80) index -= 1;
	return index;
}
