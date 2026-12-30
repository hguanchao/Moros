import { common, createLowlight } from "lowlight";

const lowlight = createLowlight(common);

const EXTENSION_LANGUAGE: Readonly<Record<string, string>> = {
	json: "json",
	jsonc: "json",
	ts: "typescript",
	tsx: "typescript",
	mts: "typescript",
	cts: "typescript",
	js: "javascript",
	jsx: "javascript",
	mjs: "javascript",
	cjs: "javascript",
	css: "css",
	scss: "scss",
	less: "less",
	html: "xml",
	htm: "xml",
	vue: "xml",
	svg: "xml",
	xml: "xml",
	md: "markdown",
	mdx: "markdown",
	markdown: "markdown",
	yml: "yaml",
	yaml: "yaml",
	toml: "ini",
	ini: "ini",
	rs: "rust",
	py: "python",
	sh: "bash",
	bash: "bash",
	zsh: "bash",
	sql: "sql",
	go: "go",
	java: "java",
	kt: "kotlin",
	kts: "kotlin",
	swift: "swift",
	c: "c",
	h: "c",
	cpp: "cpp",
	cc: "cpp",
	cxx: "cpp",
	hpp: "cpp",
	cs: "csharp",
	php: "php",
	rb: "ruby",
	dockerfile: "dockerfile",
	makefile: "makefile",
};

interface HastNode {
	readonly type: string;
	readonly value?: string;
	readonly tagName?: string;
	readonly properties?: Readonly<Record<string, unknown>>;
	readonly children?: readonly HastNode[];
}

interface HighlightToken {
	readonly text: string;
	/** 从外到内的 span class 栈，保留跨行 token 的上下文。 */
	readonly stacks: readonly (readonly string[])[];
}

function escapeHtml(text: string): string {
	return text
		.replaceAll("&", "&amp;")
		.replaceAll("<", "&lt;")
		.replaceAll(">", "&gt;")
		.replaceAll('"', "&quot;")
		.replaceAll("'", "&#39;");
}

function collectTokens(node: HastNode, stacks: readonly (readonly string[])[], tokens: HighlightToken[]): void {
	if (node.type === "text") {
		if (node.value && node.value.length > 0) tokens.push({ text: node.value, stacks });
		return;
	}
	if (node.type === "element" && node.tagName === "span") {
		const rawClasses = node.properties?.["className"];
		const classes = Array.isArray(rawClasses)
			? rawClasses.filter((value): value is string => typeof value === "string")
			: [];
		// 语言作用域（如 javascript）不参与主题色，仅保留 hljs-* 语法 token 的嵌套关系。
		const nextStacks = classes.some((name) => name.startsWith("hljs-")) ? [...stacks, classes] : stacks;
		for (const child of node.children ?? []) collectTokens(child, nextStacks, tokens);
		return;
	}
	for (const child of node.children ?? []) collectTokens(child, stacks, tokens);
}

/**
 * 整段高亮后再按行拆分：HTML 内嵌 script/style、多行注释、多行字符串等
 * 需要完整上下文，逐行高亮会丢失跨行词法状态。
 */
export function highlightLinesToHtml(text: string, language: string | undefined): readonly string[] {
	const rawLines = text.split("\n");
	if (language === undefined) return rawLines.map((line) => escapeHtml(line));
	let root: unknown;
	try {
		root = lowlight.highlight(language, text);
	} catch {
		return rawLines.map((line) => escapeHtml(line));
	}
	const tokens: HighlightToken[] = [];
	collectTokens(root as HastNode, [], tokens);

	const lines: string[] = [""];
	for (const token of tokens) {
		const parts = token.text.split("\n");
		for (let index = 0; index < parts.length; index += 1) {
			if (index > 0) lines.push("");
			const part = parts[index];
			if (part === undefined || part.length === 0) continue;
			let html = escapeHtml(part);
			for (let stackIndex = token.stacks.length - 1; stackIndex >= 0; stackIndex -= 1) {
				const classes = token.stacks[stackIndex];
				if (classes === undefined || classes.length === 0) continue;
				html = `<span class="${escapeHtml(classes.join(" "))}">${html}</span>`;
			}
			lines[lines.length - 1] += html;
		}
	}
	while (lines.length < rawLines.length) lines.push("");
	return lines.length > rawLines.length ? lines.slice(0, rawLines.length) : lines;
}

export function languageForPath(path: string): string | undefined {
	const lower = path.toLowerCase();
	const name = lower.split("/").at(-1) ?? lower;
	if (name === "dockerfile") return lowlight.registered("dockerfile") ? "dockerfile" : undefined;
	if (name === "makefile") return lowlight.registered("makefile") ? "makefile" : undefined;
	const extension = lower.includes(".") ? (lower.split(".").at(-1) ?? "") : "";
	const language = EXTENSION_LANGUAGE[extension];
	return language !== undefined && lowlight.registered(language) ? language : undefined;
}
