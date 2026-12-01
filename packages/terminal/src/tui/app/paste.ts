import { stripVTControlCharacters } from "node:util";

import { pasteChipBytes, pasteChipLines, pasteMarker } from "./copy/index.ts";
import type { PasteInsertion } from "./input/keys.ts";
import { displayWidth } from "../term/index.ts";

/**
 * 大段粘贴的折叠。
 *
 * 输入框里只放一个短标记，原文留在会话内的表里，发送时再换回去——这样光标移动、折行、
 * 删除都只面对一个几十字符的 token，粘进几千行也不会把输入框和每帧重排拖垮。
 *
 * 阈值与标签抄自 grok：四行或 10 KB 以上折叠，多行按行数、超大按体积。
 */

/**
 * 粘贴正文的清理。
 *
 * 手动粘贴与剪贴板粘贴共用这一份：换行统一成 \n、制表符铺成空格、剥掉混在正文里的
 * 终端控制序列——它们不是要输入的文字，留着会污染输入框的渲染。
 */
export function sanitizePasteText(text: string): string {
	return stripVTControlCharacters(text.replace(/\r\n?/g, "\n").replace(/\t/g, "    ")).replace(
		/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F]/g,
		"",
	);
}

/** 达到这个行数就折叠；一两行的短粘贴保持原样更自然。 */
export const PASTE_CHIP_MIN_LINES = 4;
/** 单行也算：超过这个字节数（比如压缩过的单行 JSON）同样折叠。 */
export const PASTE_CHIP_MIN_BYTES = 10_000;

/** 会话内的粘贴原文；标记里只带 id。 */
export interface PasteStore {
	nextId: number;
	readonly entries: Map<number, string>;
}

export function createPasteStore(): PasteStore {
	return { nextId: 1, entries: new Map() };
}

/** 内容行数：末尾换行不算多出一行，`"a\n"` 是 1 行。 */
function pasteLineCount(text: string): number {
	const body = text.endsWith("\n") ? text.slice(0, -1) : text;
	return body.length === 0 ? 0 : body.split("\n").length;
}

/** 是否折叠：先看行数，再看体积。 */
function shouldCollapsePaste(text: string): boolean {
	return pasteLineCount(text) >= PASTE_CHIP_MIN_LINES || Buffer.byteLength(text, "utf8") > PASTE_CHIP_MIN_BYTES;
}

/** 标记文字：体积大到一定规模时用大小代替行数，比「12000 lines」更好懂。 */
function pasteMarkerOf(id: number, text: string): string {
	const bytes = Buffer.byteLength(text, "utf8");
	const label = bytes > PASTE_CHIP_MIN_BYTES ? pasteChipBytes(bytes) : pasteChipLines(pasteLineCount(text));
	return pasteMarker(id, label);
}

/**
 * 决定这次粘贴插入什么。
 *
 * 同一段内容紧贴着一个已有标记再贴一次，表示「我要看原文」：把那一行标记换回正文。
 * 这是折叠唯一的展开手势——回车与双击在我们这里分别是提交和选中，不能被占用。
 */
export function pasteInsertion(store: PasteStore, text: string, before: string): PasteInsertion {
	for (const [id, entry] of store.entries) {
		const marker = pasteMarkerOf(id, entry);
		if (entry === text && before.endsWith(marker)) return { insert: text, removeBefore: marker.length };
	}
	if (!shouldCollapsePaste(text)) return { insert: text, removeBefore: 0 };

	const id = store.nextId;
	store.nextId += 1;
	store.entries.set(id, text);
	return { insert: pasteMarkerOf(id, text), removeBefore: 0 };
}

/**
 * 发送前把标记换回原文。
 *
 * 只认自己登记过的标记：手打出同样字样、或标记被改掉半截，都按普通文字原样发出去。
 */
export function expandPastes(store: PasteStore, text: string): string {
	let output = text;
	for (const [id, entry] of store.entries) {
		const marker = pasteMarkerOf(id, entry);
		if (output.includes(marker)) output = output.split(marker).join(entry);
	}
	return output;
}

/** 标记的通用形状：上色与鼠标命中都用它；展开仍按登记过的精确文字匹配。 */
const MARKER_PATTERN = /\[Pasted #(\d+): \d+(?:\.\d+)? (?:lines?|bytes|KB|MB)\]/g;

/** 给输入框里的标记上色；不改变宽度，光标列与折行不受影响。 */
export function highlightPasteMarkers(text: string, markerColor: string, restoreColor: string): string {
	return text.replace(MARKER_PATTERN, (marker) => `${markerColor}${marker}${restoreColor}`);
}

/**
 * 这一列落在哪一枚标记上。
 *
 * 只接受渲染后的显示列（0 起算），用来支持双击展开：标记是纯文本，鼠标点在哪一列
 * 比「先定位光标再判断」更直接。
 */
export function markerAtColumn(line: string, column: number): number | undefined {
	if (column < 0) return undefined;
	MARKER_PATTERN.lastIndex = 0;
	for (const match of line.matchAll(MARKER_PATTERN)) {
		const start = displayWidth(line.slice(0, match.index ?? 0));
		if (column >= start && column < start + displayWidth(match[0])) return Number(match[1]);
	}
	return undefined;
}

/**
 * 把一枚标记换回原文，光标落在展开内容的末尾。
 *
 * 展开后不删除登记：Ctrl+Z 可能把带标记的旧文本恢复回来，删掉原文会让这枚标记
 * 失去对应内容，提交时以普通文本发给模型。条目随会话结束统一释放。
 */
export function expandPaste(
	store: PasteStore,
	input: string,
	id: number,
): { text: string; cursor: number } | undefined {
	const entry = store.entries.get(id);
	if (entry === undefined) return undefined;
	const marker = pasteMarkerOf(id, entry);
	const at = input.indexOf(marker);
	if (at < 0) return undefined;
	return {
		text: input.slice(0, at) + entry + input.slice(at + marker.length),
		cursor: at + entry.length,
	};
}
