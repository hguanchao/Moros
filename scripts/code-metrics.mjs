import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const codeExts = new Set([".rs", ".ts", ".tsx", ".css"]);
const areas = [
	["core", ["core"]],
	["cli", ["cli"]],
	["tui", ["tui"]],
	["desktop/src-tauri", ["desktop/src-tauri"]],
	["desktop/src", ["desktop/src"]],
	["desktop/tests", ["desktop/tests"]],
];

function walk(dir, out = []) {
	if (!existsSync(dir)) return out;
	for (const entry of readdirSync(dir, { withFileTypes: true })) {
		const full = path.join(dir, entry.name);
		if (entry.isDirectory()) {
			if (["node_modules", "target", "out", ".git", "fixtures"].includes(entry.name)) continue;
			walk(full, out);
		} else out.push(full);
	}
	return out;
}

const breakdown = {};
const byExt = {};
let totalFiles = 0;
let totalLines = 0;
for (const [name, dirs] of areas) {
	const files = dirs.flatMap((dir) => walk(path.join(root, dir))).filter((file) => codeExts.has(path.extname(file)));
	let lines = 0;
	for (const file of files) {
		const count = readFileSync(file, "utf8").split("\n").length;
		lines += count;
		const ext = path.extname(file);
		byExt[ext] = (byExt[ext] ?? 0) + count;
	}
	breakdown[name] = { files: files.length, lines };
	totalFiles += files.length;
	totalLines += lines;
}

console.log(
	JSON.stringify(
		{
			totalFiles,
			totalLines,
			byArea: breakdown,
			byExtension: byExt,
		},
		null,
		2,
	),
);