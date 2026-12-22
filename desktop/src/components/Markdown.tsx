import DOMPurify from "dompurify";
import { common, createLowlight } from "lowlight";
import { Marked } from "marked";
import { memo, useMemo, type JSX, type MouseEvent } from "react";

import { t as tr } from "../i18n/index.tsx";

const lowlight = createLowlight(common);

const marked = new Marked({
	gfm: true,
	breaks: true,
	renderer: {
		code({ text, lang }) {
			const rawLanguage = typeof lang === "string" && lang.trim().length > 0 ? lang.trim() : undefined;
			const language = rawLanguage !== undefined && lowlight.registered(rawLanguage) ? rawLanguage : undefined;
			// 逐行高亮：每行包成 .code-row，供 CSS counter 显示行号；
			// 逐行独立序列化避免高亮 span 跨越换行时被拆分破坏。
			const rows = text.replace(/\n$/, "").split("\n");
			const body = rows
				.map((row) => {
					let fragment: string;
					try {
						fragment = language === undefined ? escapeHtml(row) : hastToHtml(lowlight.highlight(language, row));
					} catch {
						fragment = escapeHtml(row);
					}
					return `<span class="code-row">${fragment}</span>`;
				})
				.join("");
			const className = language === undefined ? "hljs" : `hljs language-${escapeHtml(language)}`;
			const label = rawLanguage ?? tr("代码");
			return `<div class="code-block"><div class="code-block-head"><span class="code-block-lang">${escapeHtml(label)}</span><button type="button" class="code-copy" data-copy-code data-copy-label="${escapeHtml(tr("复制"))}" data-copied-label="${escapeHtml(tr("已复制"))}" aria-label="${escapeHtml(tr("复制代码"))}">${escapeHtml(tr("复制"))}</button></div><pre><code class="${className}">${body}</code></pre></div>`;
		},
		html({ text }) {
			// 模型输出里的原始 HTML 一律当文本；渲染层只接受 Markdown 生成的标签。
			return escapeHtml(text);
		},
		link({ href, title, text }) {
			const safeHref = isSafeLink(href) ? href : "#";
			const titleAttr = title === null || title === undefined ? "" : ` data-tooltip="${escapeHtml(title)}"`;
			return `<a href="${escapeHtml(safeHref)}"${titleAttr} target="_blank" rel="noreferrer noopener">${text}</a>`;
		},
		image({ href, title, text }) {
			// 模型输出不自动加载图片：远程图片会泄露访问行为，data: 图片也可能无限膨胀。
			const label = text.length > 0 ? text : "image";
			if (!isSafeLink(href)) return `<span>${escapeHtml(label)}</span>`;
			const titleAttr = title === null || title === undefined ? "" : ` data-tooltip="${escapeHtml(title)}"`;
			return `<a href="${escapeHtml(href)}"${titleAttr} target="_blank" rel="noreferrer noopener">${escapeHtml(label)}</a>`;
		},
	},
});

// CommonMark 的强调标记要求两侧满足 flanking 规则，`一套**工具**可以` 这类中文夹粗体不会解析。
// 这里补一个只在 inline 阶段生效的宽松粗体识别，不改变代码块和链接等其他语法。
marked.use({
	extensions: [
		{
			name: "intrawordStrong",
			level: "inline",
			start(src) {
				const stars = src.indexOf("**");
				const underscores = src.indexOf("__");
				if (stars === -1) return underscores;
				if (underscores === -1) return stars;
				return Math.min(stars, underscores);
			},
			tokenizer(src) {
				const match = /^(\*\*|__)([^\n]+?)\1/.exec(src);
				if (match === null) return undefined;
				return {
					type: "intrawordStrong",
					raw: match[0],
					text: match[2] ?? "",
					tokens: this.lexer.inlineTokens(match[2] ?? "") ?? [],
				};
			},
			renderer(token) {
				return `<strong>${this.parser.parseInline(token.tokens ?? [])}</strong>`;
			},
		},
	],
});

export interface MarkdownProps {
	readonly text: string;
	readonly className?: string;
}

/**
 * 渲染模型输出的 Markdown；链接统一交给主进程打开，禁止脚本与远程资源注入。
 *
 * memo：流式输出时父级每个 token 都会重渲染，正文未变的 Markdown（历史答案、计划卡）
 * 无需重复执行 marked/DOMPurify 与 React 协调；live 段自身文本变化时仍会重解析。
 */
export const Markdown = memo(function Markdown({ text, className }: MarkdownProps): JSX.Element {
	const html = useMemo(() => {
		const rendered = marked.parse(text, { async: false });
		return DOMPurify.sanitize(rendered, {
			USE_PROFILES: { html: true },
			// GFM 任务列表会生成禁用 checkbox；原始 HTML 已在 renderer 中转义，放行 input/button 不会引入用户标签。
			ADD_ATTR: [
				"target",
				"rel",
				"data-tooltip",
				"data-copy-code",
				"data-copy-label",
				"data-copied-label",
				"type",
				"checked",
				"disabled",
			],
			FORBID_TAGS: ["style", "iframe", "object", "embed", "form"],
			FORBID_ATTR: ["style", "srcset", "formaction"],
		});
	}, [text]);

	const handleClick = (event: MouseEvent<HTMLDivElement>): void => {
		const copyButton = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-copy-code]");
		if (copyButton !== null) {
			const block = copyButton.closest(".code-block");
			const code = [...(block?.querySelectorAll("code .code-row") ?? [])]
				.map((row) => row.textContent ?? "")
				.join("\n");
			if (code.length === 0) return;
			event.preventDefault();
			void navigator.clipboard.writeText(code).then(() => {
				copyButton.textContent = copyButton.dataset.copiedLabel ?? copyButton.textContent;
				copyButton.dataset.copied = "true";
				window.setTimeout(() => {
					copyButton.textContent = copyButton.dataset.copyLabel ?? copyButton.textContent;
					delete copyButton.dataset.copied;
				}, 2_000);
			});
			return;
		}
		const anchor = (event.target as HTMLElement).closest("a");
		if (anchor === null) return;
		const href = anchor.getAttribute("href");
		if (href === null || !isSafeLink(href)) return;
		event.preventDefault();
		void window.moros.openExternal(href);
	};

	return (
		<div
			className={className === undefined ? "prose" : `prose ${className}`}
			onClick={handleClick}
			dangerouslySetInnerHTML={{ __html: html }}
		/>
	);
});

interface HastNode {
	readonly type: string;
	readonly value?: string;
	readonly tagName?: string;
	readonly properties?: Readonly<Record<string, unknown>>;
	readonly children?: readonly HastNode[];
}

/** lowlight 返回 hast；这里只序列化 span + class，其他标签一律丢弃。 */
function hastToHtml(root: unknown): string {
	const node = root as HastNode;
	if (node.type === "text") return escapeHtml(node.value ?? "");
	const children = (node.children ?? []).map(hastToHtml).join("");
	if (node.type !== "element" || node.tagName !== "span") return children;
	const className = node.properties?.["className"];
	const classes = Array.isArray(className)
		? className.filter((value): value is string => typeof value === "string")
		: [];
	const classAttribute = classes.length === 0 ? "" : ` class="${escapeHtml(classes.join(" "))}"`;
	return `<span${classAttribute}>${children}</span>`;
}

function isSafeLink(href: string): boolean {
	try {
		const url = new URL(href);
		return url.protocol === "http:" || url.protocol === "https:";
	} catch {
		return href.startsWith("#");
	}
}

function escapeHtml(text: string): string {
	return text
		.replaceAll("&", "&amp;")
		.replaceAll("<", "&lt;")
		.replaceAll(">", "&gt;")
		.replaceAll('"', "&quot;")
		.replaceAll("'", "&#39;");
}
