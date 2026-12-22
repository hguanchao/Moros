import { execFile } from "node:child_process";
import { readFile, stat } from "node:fs/promises";
import { promisify } from "node:util";

import { decodeDiffText, diffLines } from "@moros/core/diff/line-diff.ts";
import { resolveSandboxPath } from "@moros/core/harness/path-sandbox.ts";

import type {
	GitBranches,
	GitChange,
	GitChangeDiff,
	GitCheckoutResult,
	GitWorkspaceStatus,
} from "../shared/contract.ts";

const execFileAsync = promisify(execFile);
const GIT_TIMEOUT_MS = 10_000;
const GIT_MAX_BUFFER = 1024 * 1024;
const GIT_DIFF_MAX_BUFFER = 4 * 1024 * 1024;
const GIT_DIFF_MAX_BYTES = 1024 * 1024;

type GitErrorCode = "branch-not-found" | "worktree-dirty" | "git-checkout-failed";

/**
 * Git 分支操作的业务错误；只暴露稳定错误码与用户可读提示。
 * @param code 稳定的分支错误码。
 * @param message 不包含内部路径或 Git 原始输出的提示。
 * @param options 可选的原始异常原因。
 * @example throw new DesktopGitError("worktree-dirty", "项目有未提交的改动");
 */
export class DesktopGitError extends Error {
	readonly code: GitErrorCode;

	constructor(code: GitErrorCode, message: string, options?: ErrorOptions) {
		super(message, options);
		this.name = "DesktopGitError";
		this.code = code;
	}
}

/** 只读查询工作区状态；非 Git 仓库返回空列表。 */
export async function gitWorkspaceStatus(root: string): Promise<GitWorkspaceStatus> {
	try {
		const inside = await git(root, ["rev-parse", "--is-inside-work-tree"]);
		if (inside.trim() !== "true") return { staged: [], unstaged: [], untracked: [] };
		const output = await git(root, ["status", "--porcelain=v1", "--untracked-files=all", "--no-renames", "-z"]);
		const staged: GitChange[] = [];
		const unstaged: GitChange[] = [];
		const untracked: GitChange[] = [];
		for (const entry of output.split("\0")) {
			if (entry.length < 4) continue;
			const indexStatus = entry[0] ?? " ";
			const worktreeStatus = entry[1] ?? " ";
			const path = entry.slice(3);
			if (indexStatus === "?" && worktreeStatus === "?") {
				untracked.push({ path, op: "create" });
				continue;
			}
			if (indexStatus !== " ") staged.push({ path, op: gitOp(indexStatus) });
			if (worktreeStatus !== " ") unstaged.push({ path, op: gitOp(worktreeStatus) });
		}
		return { staged, unstaged, untracked };
	} catch (error) {
		if (isGitMissingOrNotRepo(error)) return { staged: [], unstaged: [], untracked: [] };
		throw error;
	}
}

/** Read a single working-tree diff without changing index or files. */
export async function gitWorkspaceDiff(
	root: string,
	group: GitChangeDiff["group"],
	path: string,
): Promise<GitChangeDiff> {
	if (path.length === 0 || path.includes("\0")) throw new Error("Invalid Git path");
	// 即使路径来自渲染层，也先确认它仍落在项目根内；已删除的跟踪文件允许叶子缺失。
	const absolute = await resolveSandboxPath(root, path, { allowMissingLeaf: group !== "untracked" });
	if (group !== "untracked") {
		const args = [
			"--literal-pathspecs",
			"diff",
			...(group === "staged" ? ["--cached"] : []),
			"--no-ext-diff",
			"--no-textconv",
			"--no-color",
			"--no-renames",
			"--unified=3",
			"--",
			path,
		];
		const patch = await git(root, args, GIT_DIFF_MAX_BUFFER);
		return { path, group, ...parseGitPatch(patch), binary: patch.includes("Binary files "), truncated: false };
	}
	const info = await stat(absolute);
	if (!info.isFile()) throw new Error("Git path is not a regular file");
	if (info.size > GIT_DIFF_MAX_BYTES) {
		return { path, group, hunks: [], added: 0, removed: 0, binary: false, truncated: true };
	}
	const decoded = decodeDiffText(await readFile(absolute), { maxBytes: GIT_DIFF_MAX_BYTES });
	if (decoded.binary) return { path, group, hunks: [], added: 0, removed: 0, binary: true, truncated: false };
	const diff = diffLines(null, decoded.text);
	return { path, group, ...diff, truncated: false };
}

function gitOp(status: string): GitChange["op"] {
	if (status === "A" || status === "?") return "create";
	if (status === "D") return "delete";
	return "modify";
}

function parseGitPatch(patch: string): Pick<GitChangeDiff, "hunks" | "added" | "removed"> {
	const lines = patch.split(/\r?\n/u);
	const hunks: GitChangeDiff["hunks"][number][] = [];
	let added = 0;
	let removed = 0;
	for (let index = 0; index < lines.length; index += 1) {
		const header = lines[index]?.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/u);
		if (header === null || header === undefined) continue;
		let oldLine = Number(header[1]);
		let newLine = Number(header[3]);
		const hunkLines: GitChangeDiff["hunks"][number]["lines"][number][] = [];
		for (index += 1; index < lines.length; index += 1) {
			const line = lines[index] ?? "";
			if (line.startsWith("@@ ") || line.startsWith("diff --git ")) {
				index -= 1;
				break;
			}
			if (line.startsWith("\\ No newline")) continue;
			const marker = line[0];
			const text = line.slice(1);
			if (marker === " ") {
				hunkLines.push({ kind: "equal", oldLine, newLine, text });
				oldLine += 1;
				newLine += 1;
			} else if (marker === "+") {
				hunkLines.push({ kind: "add", newLine, text });
				newLine += 1;
				added += 1;
			} else if (marker === "-") {
				hunkLines.push({ kind: "remove", oldLine, text });
				oldLine += 1;
				removed += 1;
			} else if (line.length > 0) {
				break;
			}
		}
		const oldCount = Number(header[2] ?? "1");
		const newCount = Number(header[4] ?? "1");
		hunks.push({
			oldStart: Number(header[1]),
			oldCount,
			newStart: Number(header[3]),
			newCount,
			lines: hunkLines,
		});
	}
	return { hunks, added, removed };
}

function isGitMissingOrNotRepo(error: unknown): boolean {
	return (
		error instanceof Error &&
		/not a git repository|not recognized as an internal or external command|enoent/iu.test(error.message)
	);
}

export async function listGitBranches(root: string): Promise<GitBranches> {
	try {
		const inside = await git(root, ["rev-parse", "--is-inside-work-tree"]);
		if (inside.trim() !== "true") return { branches: [] };
		const output = await git(root, ["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
		const branches = output
			.split(/\r?\n/u)
			.map((line) => line.trim())
			.filter((line) => line.length > 0);
		let current: string | undefined;
		try {
			current = (await git(root, ["symbolic-ref", "--short", "-q", "HEAD"])).trim() || undefined;
		} catch {
			current = undefined;
		}
		return { branches, ...(current === undefined ? {} : { current }) };
	} catch {
		return { branches: [] };
	}
}

/**
 * 切换到项目已有分支；当前分支相同则直接成功，工作区有改动时拒绝。
 * @param root 已校验的项目根目录。
 * @param branch 下拉菜单提供的分支名，必须仍存在于 refs/heads。
 * @returns 切换到位的分支。
 * @throws DesktopGitError 分支不存在、工作区有未提交改动或 Git 切换失败时。
 * @example await checkoutGitBranch("/work/project", "feature/login");
 */
export async function checkoutGitBranch(root: string, branch: string): Promise<GitCheckoutResult> {
	const info = await listGitBranches(root);
	if (!info.branches.includes(branch)) {
		throw new DesktopGitError("branch-not-found", "The selected branch does not exist or was deleted.");
	}
	if (info.current === branch) return { branch };
	let status: string;
	try {
		status = await git(root, ["status", "--porcelain"]);
	} catch (error) {
		throw new DesktopGitError("git-checkout-failed", "Could not read the Git working tree status. Try again later.", {
			cause: error,
		});
	}
	if (status.trim().length > 0) {
		throw new DesktopGitError(
			"worktree-dirty",
			"The project has uncommitted changes and cannot switch branches. Commit or stash them first.",
		);
	}
	try {
		await git(root, ["checkout", "--quiet", branch]);
	} catch (error) {
		throw new DesktopGitError("git-checkout-failed", "Failed to switch branches. Check Git status and try again.", {
			cause: error,
		});
	}
	return { branch };
}

/** 以参数数组调用 git，不经过 shell；cwd 固定为已校验的项目根。 */
async function git(root: string, args: readonly string[], maxBuffer = GIT_MAX_BUFFER): Promise<string> {
	const { stdout } = await execFileAsync("git", [...args], {
		cwd: root,
		encoding: "utf8",
		timeout: GIT_TIMEOUT_MS,
		maxBuffer,
		windowsHide: true,
	});
	return stdout;
}
