import { createHash } from "node:crypto";
import { lstat, open, readFile } from "node:fs/promises";
import { join } from "node:path";
import { TextDecoder } from "node:util";

import { atomicWriteFile } from "./atomic-file.ts";
import { isMissingPath } from "./fs-error.ts";

/**
 * 工作区指令（ADR-16）：用户级与项目级 AGENTS.md 的发现与读取。
 *
 * 两层语义：用户级（~/.moros/AGENTS.md）是使用者自己的全局偏好，直接生效；项目级
 * （<项目根>/AGENTS.md）是仓库协作约定，属于第三方内容，**必须先过工作区信任**
 * ——信任门由调用方判定，本模块只按 includeProject 决定是否读取。
 * 单文件 32KB 上限：超限截断（按 UTF-8 码点安全截断）并标注，防止上下文膨胀。
 * 读取失败的条目跳过并经 onSkip 上报，不拖累其他层。
 */

/** 单文件的最大字节数；运行时读取超限截断，设置保存超限拒绝。 */
export const MAX_INSTRUCTION_BYTES = 32 * 1024;

export interface UserInstructionsSnapshot {
	readonly content: string;
	/** 当前文件内容的 SHA-256；文件不存在或超限未读取内容时为 null。 */
	readonly revision: string | null;
	readonly oversized: boolean;
	readonly maxBytes: number;
}

export class UserInstructionsConflictError extends Error {
	constructor() {
		super("个性化指令文件已在其他位置修改，请重新加载后再保存");
		this.name = "UserInstructionsConflictError";
	}
}

export interface WorkspaceInstructionFile {
	/** 指令文件的绝对路径（展示给模型，标注来源）。 */
	readonly path: string;
	/** 指令正文；超限时按 UTF-8 码点边界安全截断。 */
	readonly content: string;
	/** 是否发生了截断。 */
	readonly truncated: boolean;
}

export interface WorkspaceInstructions {
	/** 用户级全局指令；文件不存在或读取失败时省略。 */
	readonly user?: WorkspaceInstructionFile;
	/** 主项目级指令；仅在已信任且文件存在时提供。 */
	readonly project?: WorkspaceInstructionFile;
	/** 全部工作区根的指令；缺省时等价于只有 project。 */
	readonly projects?: readonly WorkspaceInstructionFile[];
}

export interface WorkspaceInstructionsOptions {
	readonly homeDir: string;
	readonly projectRoot: string;
	/** 全部工作区根；主项目根始终包含在内。 */
	readonly roots?: readonly string[];
	/** 是否读取项目级指令（调用方已做信任判定）；false 时即使文件存在也不读。 */
	readonly includeProject: boolean;
	/** 条目被跳过时的诊断回调（读取失败、非文件等）。 */
	readonly onSkip?: (message: string) => void;
}

/** 按码点边界安全截断 UTF-8 文本到 maxBytes。 */
function truncateUtf8(content: string, maxBytes: number): { content: string; truncated: boolean } {
	const buffer = Buffer.from(content, "utf8");
	if (buffer.byteLength <= maxBytes) return { content, truncated: false };
	for (let length = maxBytes; length >= maxBytes - 3; length -= 1) {
		try {
			const content = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(buffer.subarray(0, length));
			return { content: content.replace(/\s+$/, ""), truncated: true };
		} catch {
			// The boundary split a multi-byte code point; retry with fewer bytes.
		}
	}
	return { content: "", truncated: true };
}

function userInstructionPath(homeDir: string): string {
	return join(homeDir, ".moros", "AGENTS.md");
}

function revisionOf(content: Uint8Array): string {
	return createHash("sha256").update(content).digest("hex");
}

/** Read the editable user-level instruction file without runtime truncation. */
export async function readUserInstructions(homeDir: string): Promise<UserInstructionsSnapshot> {
	const current = await readCurrentUserInstructions(userInstructionPath(homeDir));
	if (current.oversized) {
		return { content: "", revision: null, oversized: true, maxBytes: MAX_INSTRUCTION_BYTES };
	}
	if (current.bytes === undefined) {
		return { content: "", revision: null, oversized: false, maxBytes: MAX_INSTRUCTION_BYTES };
	}
	let content: string;
	try {
		// 保留 BOM：编辑器原样保存时不应悄悄改写字节；运行时读取同样保留。
		content = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(current.bytes);
	} catch {
		throw new Error("个性化指令文件不是有效的 UTF-8 文本");
	}
	return { content, revision: revisionOf(current.bytes), oversized: false, maxBytes: MAX_INSTRUCTION_BYTES };
}

/** Save user-level instructions only if the file still matches the revision read by the editor. */
export async function writeUserInstructions(
	homeDir: string,
	content: string,
	expectedRevision: string | null,
): Promise<UserInstructionsSnapshot> {
	const bytes = Buffer.from(content, "utf8");
	if (bytes.byteLength > MAX_INSTRUCTION_BYTES) throw new Error("个性化指令不能超过 32 KiB");
	const path = userInstructionPath(homeDir);
	const current = await readCurrentUserInstructions(path);
	if (current.oversized) throw new Error("现有个性化指令超过 32 KiB，请在外部缩减后重新载入");
	if (current.revision !== expectedRevision) throw new UserInstructionsConflictError();
	try {
		await atomicWriteFile(path, bytes);
	} catch {
		throw new Error("无法保存个性化指令文件");
	}
	return { content, revision: revisionOf(bytes), oversized: false, maxBytes: MAX_INSTRUCTION_BYTES };
}

async function readCurrentUserInstructions(path: string): Promise<{
	readonly bytes: Buffer | undefined;
	readonly revision: string | null;
	readonly oversized: boolean;
}> {
	let info;
	try {
		info = await lstat(path);
	} catch (error) {
		if (isMissingPath(error)) return { bytes: undefined, revision: null, oversized: false };
		throw new Error("无法读取个性化指令文件");
	}
	if (!info.isFile()) throw new Error("个性化指令路径不是普通文件");
	let handle;
	try {
		handle = await open(path, "r");
	} catch {
		throw new Error("无法读取个性化指令文件");
	}
	try {
		const stats = await handle.stat();
		if (stats.size > MAX_INSTRUCTION_BYTES) {
			// 超限文件不整份读入内存：只标记状态，避免大文件拖慢设置页。
			return { bytes: undefined, revision: null, oversized: true };
		}
		const bytes = await handle.readFile();
		return { bytes, revision: revisionOf(bytes), oversized: false };
	} catch {
		throw new Error("无法读取个性化指令文件");
	} finally {
		await handle.close().catch(() => undefined);
	}
}

async function readInstructionFile(
	path: string,
	onSkip?: (message: string) => void,
): Promise<WorkspaceInstructionFile | undefined> {
	try {
		const raw = await readFile(path, "utf8");
		if (raw.trim().length === 0) {
			onSkip?.(`Skipped empty instruction file ${path}`);
			return undefined;
		}
		const { content, truncated } = truncateUtf8(raw, MAX_INSTRUCTION_BYTES);
		return { path, content, truncated };
	} catch (error) {
		// 文件不存在是常态（多数使用者没有全局/项目指令），静默省略；
		// 其余读取失败（权限、损坏）跳过并上报
		if (!isMissingPath(error)) {
			onSkip?.(`Skipped instruction file ${path}: ${error instanceof Error ? error.message : String(error)}`);
		}
		return undefined;
	}
}

/**
 * 读取工作区指令（ADR-16）。
 *
 * @param options.homeDir 数据目录根（用户级读 `<homeDir>/.moros/AGENTS.md`）。
 * @param options.projectRoot 项目根（项目级读 `<projectRoot>/AGENTS.md`）。
 * @param options.includeProject 是否读取项目级——调用方先做信任判定：
 *        未信任或未决定的项目一律 false。
 * @param options.onSkip 条目跳过时的诊断回调。
 * @returns 两层指令；缺失的层省略，两层皆缺时返回空对象。
 */
export async function loadWorkspaceInstructions(options: WorkspaceInstructionsOptions): Promise<WorkspaceInstructions> {
	const user = await readInstructionFile(join(options.homeDir, ".moros", "AGENTS.md"), options.onSkip);
	if (!options.includeProject) return user ? { user } : {};
	const instructionPaths = [
		...new Set([options.projectRoot, ...(options.roots ?? [])].map((root) => join(root, "AGENTS.md"))),
	];
	const files = await Promise.all(instructionPaths.map((path) => readInstructionFile(path, options.onSkip)));
	const projects = files.filter((file): file is WorkspaceInstructionFile => file !== undefined);
	return {
		...(user ? { user } : {}),
		...(projects[0] ? { project: projects[0] } : {}),
		...(projects.length > 0 ? { projects } : {}),
	};
}
