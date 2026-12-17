import { createReadStream } from "node:fs";
import { open, readFile, stat } from "node:fs/promises";
import { basename, extname } from "node:path";
import { createInterface } from "node:readline";

import { z } from "zod";

import type { ToolDefinition, ToolResult } from "../../harness/types.ts";
import { READ_RESULT_MAX_BYTES } from "../output-collector.ts";
import { asToolArguments, utf8BoundaryEnd } from "../tool-utils.ts";
import { isMissingPath } from "../../fs-error.ts";
import { prepareImageBuffer } from "../../session/image-file.ts";

const READ_SCHEMA = z.object({
	path: z.string().min(1).describe("Workspace-relative or absolute file path."),
	offset: z
		.number()
		.int()
		.nonnegative()
		.default(0)
		.describe("Zero-based line offset to start from; returned lines are prefixed with 1-based line numbers."),
	limit: z
		.number()
		.int()
		.positive()
		.max(20_000)
		.default(1000)
		.describe("Maximum number of lines to return; one call also stops at 16 KiB."),
});
const MAX_FILE_BYTES = 32 * 1024 * 1024;
/** 每行除正文外的固定开销：10 位行号 + 制表符 + 换行，按上限留足。 */
const LINE_PREFIX_BYTES = 12;
const IMAGE_TYPES: Readonly<Record<string, string>> = {
	".png": "image/png",
	".jpg": "image/jpeg",
	".jpeg": "image/jpeg",
	".webp": "image/webp",
	".gif": "image/gif",
};

/**
 * 建立读取文件工具定义。
 * @returns 只读取文件、不执行权限判断的工具定义。
 */
export function createReadTool(): ToolDefinition {
	return {
		name: "read",
		description:
			"Read a text file from the workspace, optionally restricted to a line range. " +
			"Use it to inspect source, configuration, and documents; read before editing a file. " +
			"Images are returned as multimodal attachments; other binary files return metadata.",
		schema: READ_SCHEMA,
		resource: "read",
		paths: (args) => [asToolArguments(args).path as string],
		applyResolvedPaths: (args, paths) => ({ ...asToolArguments(args), path: paths[0] }),
		isConcurrencySafe: () => true,
		execute: async (args) => readFileTool(asToolArguments(args)),
	};
}

async function readFileTool(args: Record<string, unknown>): Promise<ToolResult> {
	const path = args.path as string;
	const info = await stat(path).catch((error: unknown) => {
		if (isMissingPath(error)) throw new Error(`Path does not exist: ${path}`);
		throw error;
	});
	if (info.isDirectory()) throw new Error("Path is a directory; use glob or grep to list or search it");
	if (info.size === 0) return { content: "(empty file)" };
	if (info.size > MAX_FILE_BYTES) {
		throw new Error(
			`File is ${info.size} bytes, over the ${MAX_FILE_BYTES}-byte read limit; use grep to locate content`,
		);
	}

	const imageType = IMAGE_TYPES[extname(path).toLowerCase()];
	if (imageType !== undefined) {
		const image = prepareImageBuffer(await readFile(path));
		return {
			content: `Image file (${image.mediaType}, ${info.size} bytes): ${basename(path)}`,
			images: [image],
		};
	}
	if (await startsBinary(path)) {
		return { content: `Binary file (${info.size} bytes); inspect it with the shell` };
	}

	const offset = args.offset as number;
	const limit = args.limit as number;
	const selected: string[] = [];
	let total = 0;
	let bytes = 0;
	let stopped = false;
	// 逐行流式读取：大文件（含 spill 输出）不需要整份进内存，也仍能数出总行数
	const stream = createReadStream(path, { encoding: "utf8" });
	const lines = createInterface({ input: stream, crlfDelay: Infinity });
	try {
		for await (const raw of lines) {
			// UTF-8 BOM 不是正文，留在首行会让模型复制出带不可见字符的 oldText
			const line = total === 0 ? raw.replace(/^\uFEFF/, "") : raw;
			total += 1;
			if (total <= offset || stopped || selected.length >= limit) continue;
			// 行号列 + 制表符 + 换行也要计入预算，否则「每行两个字」的文件会把上限撑出好几倍
			const size = Buffer.byteLength(line, "utf8") + LINE_PREFIX_BYTES;
			// 按字节封顶：一次返回超过落盘阈值，读取结果自己就会再落一层，回读变成链条
			if (bytes + size > READ_RESULT_MAX_BYTES) {
				if (selected.length === 0) selected.push(truncateLine(line, READ_RESULT_MAX_BYTES));
				stopped = true;
				continue;
			}
			bytes += size;
			selected.push(line);
		}
	} finally {
		lines.close();
		stream.close();
	}

	// 空结果与「没有内容」在内容上无法区分：显式给一句提示，模型不必猜工具是不是失败了
	if (offset >= total) return { content: `(no content: offset ${offset} is past the end of a ${total}-line file)` };

	const end = Math.min(offset + selected.length, total);
	// 行号列按总行数补宽：制表符因此每行落在同一列，TUI 与终端里的正文对齐
	const numberWidth = String(total).length;
	const content = selected
		.map((line, index) => `${String(offset + index + 1).padStart(numberWidth)}\t${line}`)
		.join("\n");
	// 截断提示：不给脚注时模型会把 limit 当成文件结尾，后半段永远读不到
	return {
		content:
			end < total
				? `${content}\n\n[Showing lines ${offset + 1}-${end} of ${total}. Use offset=${end} to continue.]`
				: content,
	};
}

/** 单行就吃掉整份预算时（压缩过的 JSON、超长日志行）按字节截断，仍保留行号与开头。 */
function truncateLine(line: string, limit: number): string {
	const buffer = Buffer.from(line, "utf8");
	return `${buffer.subarray(0, utf8BoundaryEnd(buffer, Math.max(0, limit - 3))).toString("utf8")}...`;
}

/** 看文件头部有没有 NUL，判断是否二进制；只读 8KB，不加载全文。 */
async function startsBinary(path: string): Promise<boolean> {
	const handle = await open(path, "r");
	try {
		const sample = Buffer.alloc(8192);
		const { bytesRead } = await handle.read(sample, 0, sample.length, 0);
		return sample.subarray(0, bytesRead).includes(0);
	} finally {
		await handle.close();
	}
}
