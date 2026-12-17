import { describe, expect, it, vi } from "vitest";

import type { ToolContext } from "../src/harness/types.ts";
import {
	assertPublicDestination,
	bodyToText,
	createWebFetchTool,
	createWebSearchTool,
	isPrivateAddress,
	parseWebSearchResults,
} from "../src/tools/builtins/web-fetch.ts";

const context = (): ToolContext => ({
	sessionId: "s1",
	projectRoot: "/tmp",
	policy: {} as ToolContext["policy"],
});

describe("isPrivateAddress", () => {
	it.each([
		"127.0.0.1",
		"10.1.2.3",
		"172.16.0.1",
		"172.31.255.255",
		"192.168.1.1",
		"169.254.169.254",
		"100.64.0.1",
		"0.0.0.0",
		"::1",
		"::",
		"fe80::1",
		"fc00::1",
		"fd12::1",
		"::ffff:127.0.0.1",
		"not-an-ip",
	])("私网/环回/链路本地/非法地址按禁止处理：%s", (ip) => {
		expect(isPrivateAddress(ip)).toBe(true);
	});

	it.each(["8.8.8.8", "1.1.1.1", "2606:4700::1111"])("公网地址放行：%s", (ip) => {
		expect(isPrivateAddress(ip)).toBe(false);
	});
});

describe("assertPublicDestination", () => {
	const lookup = (addresses: readonly string[]) => async () => addresses.map((address) => ({ address }));

	it("域名解析出私网地址时抛错", async () => {
		await expect(assertPublicDestination("internal.example", lookup(["10.0.0.5"]))).rejects.toThrow(
			"Blocked fetch to private address",
		);
	});

	it("域名解析出多个地址时任一私网都抛错", async () => {
		await expect(assertPublicDestination("mixed.example", lookup(["1.1.1.1", "192.168.0.9"]))).rejects.toThrow(
			"Blocked fetch to private address",
		);
	});

	it("公网解析放行", async () => {
		await expect(assertPublicDestination("example.com", lookup(["93.184.216.34"]))).resolves.toBeUndefined();
	});

	it("IP 字面量私网直接抛错且不做 DNS 解析", async () => {
		let called = false;
		const probing = async () => {
			called = true;
			return [{ address: "8.8.8.8" }];
		};
		await expect(assertPublicDestination("127.0.0.1", probing)).rejects.toThrow("Blocked fetch to private address");
		expect(called).toBe(false);
	});

	it("解析结果为空时按失败处理", async () => {
		await expect(assertPublicDestination("empty.example", lookup([]))).rejects.toThrow("no addresses");
	});
});

describe("bodyToText", () => {
	it("HTML 转成 Markdown 并剥离脚本与隐藏内容", () => {
		const html = `<html><head><style>p{color:red}</style></head><body>
			<h1>标题</h1>
			<script>alert(1)</script>
			<p>正文</p>
			<div style="display:none">hidden</div>
		</body></html>`;
		const markdown = bodyToText("text/html; charset=utf-8", html);
		expect(markdown).toContain("# 标题");
		expect(markdown).toContain("正文");
		expect(markdown).not.toContain("alert");
		expect(markdown).not.toContain("hidden");
	});

	it("纯文本与 JSON 原样返回", () => {
		expect(bodyToText("text/plain", "hello")).toBe("hello");
		expect(bodyToText("application/json", '{"ok":true}')).toBe('{"ok":true}');
	});

	it("二进制类型给出不支持的说明", () => {
		expect(bodyToText("application/octet-stream", "\u0000data")).toContain("Unsupported content type");
	});
});

describe("createWebFetchTool", () => {
	// 用公网 IP 字面量绕过 DNS，注入 fetch 观察请求；direct 模式避免读取环境代理。
	const PUBLIC_URL = "https://8.8.8.8/news";
	const direct = { proxyMode: "direct" as const };

	it("用浏览器 UA 与浏览器请求头抓取，内容转成 Markdown", async () => {
		const headers = vi.fn();
		const fetchImpl = vi.fn(async (_url: unknown, init?: RequestInit) => {
			headers(init?.headers);
			return new Response("<html><body><h1>今日新闻</h1></body></html>", {
				status: 200,
				headers: { "content-type": "text/html; charset=utf-8" },
			});
		});
		const tool = createWebFetchTool({ ...direct, fetch: fetchImpl as unknown as typeof fetch });
		const result = await tool.execute({ url: PUBLIC_URL }, context());
		const sent = headers.mock.calls[0]?.[0] as Record<string, string>;
		expect(sent["user-agent"]).toContain("Mozilla/5.0");
		expect(["zh-CN,zh;q=0.9,en;q=0.8", "en-US,en;q=0.9"]).toContain(sent["accept-language"]);
		expect(sent["sec-fetch-mode"]).toBe("navigate");
		expect(result.content).toContain("# 今日新闻");
		expect(result.content).toContain("untrusted data");
	});

	it("正文按 UTF-8 字节封顶，且不把多字节字符截成替换符", async () => {
		// 前缀 1 字节，使 30 KiB 截断点落在汉字中间，验证回退到字符边界。
		const body = `a${"中".repeat(30_000)}`;
		const fetchImpl = vi.fn(
			async () => new Response(body, { status: 200, headers: { "content-type": "text/plain; charset=utf-8" } }),
		);
		const tool = createWebFetchTool({ ...direct, fetch: fetchImpl as unknown as typeof fetch });

		const result = await tool.execute({ url: PUBLIC_URL }, context());
		const payload = result.content.split("\n\n")[1] ?? "";
		const [text] = payload.split("\n[Content truncated");
		expect(payload).toContain("[Content truncated at 30720 bytes]");
		expect(payload).not.toContain("\uFFFD");
		expect(text?.trimEnd().endsWith("中")).toBe(true);
		expect(Buffer.byteLength(text ?? "", "utf8")).toBeLessThanOrEqual(30 * 1024);
	});

	it("403 给出站点可能拦截自动化访问的提示", async () => {
		const fetchImpl = vi.fn(async () => new Response("", { status: 403, statusText: "Forbidden" }));
		const tool = createWebFetchTool({ ...direct, fetch: fetchImpl as unknown as typeof fetch });
		await expect(tool.execute({ url: PUBLIC_URL }, context())).rejects.toThrow("site may block automated access");
	});

	it("网络错误带上底层 cause，不再只剩 fetch failed", async () => {
		const fetchImpl = vi.fn(async () => {
			throw new Error("fetch failed", { cause: new Error("connect ECONNREFUSED 8.8.8.8:443") });
		});
		const tool = createWebFetchTool({ ...direct, fetch: fetchImpl as unknown as typeof fetch });
		await expect(tool.execute({ url: PUBLIC_URL }, context())).rejects.toThrow(
			"Fetch failed for https://8.8.8.8/news: fetch failed: connect ECONNREFUSED 8.8.8.8:443",
		);
	});
});

it.each([
	{ proxyMode: "manual" as const, httpProxy: "http://127.0.0.1:7890" },
	{ proxyMode: "system" as const, env: { HTTPS_PROXY: "http://127.0.0.1:7890" } },
])("WebFetch 和 WebSearch 的 $proxyMode 代理不能被自定义 fetch 覆盖", async (options) => {
	const fetch = vi.fn(async () => new Response("ok"));
	const error = "Custom fetch implementations cannot be combined with a proxy";
	const browse = createWebFetchTool({ ...options, fetch });
	const search = createWebSearchTool({ ...options, fetch });
	await expect(browse.execute({ url: "https://8.8.8.8/news" }, context())).rejects.toThrow(error);
	await expect(search.execute({ query: "Moros" }, context())).rejects.toThrow(error);
	expect(fetch).not.toHaveBeenCalled();
});

function searchResult(url: string, title: string, snippet: string): string {
	return `<div class="result">
		<a class="result__a" href="${url}">${title}</a>
		<a class="result__snippet">${snippet}</a>
	</div>`;
}

describe("parseWebSearchResults", () => {
	it("unwraps URLs, parses result text, and only matches exact domains or subdomains", () => {
		const guide = "https://docs.example.com/guide";
		const html = [
			searchResult(`/l/?uddg=${encodeURIComponent(guide)}`, "Guide <b>title</b>", "Useful &amp; safe summary"),
			searchResult("https://example.com/home", "Home", "Root domain"),
			searchResult("https://notexample.com/page", "No label boundary", "Excluded"),
			searchResult("https://example.com.other.example/page", "Wrong suffix", "Excluded"),
		].join("");
		expect(parseWebSearchResults(html, ["EXAMPLE.COM"])).toEqual([
			{ title: "Guide title", snippet: "Useful & safe summary", url: guide },
			{ title: "Home", snippet: "Root domain", url: "https://example.com/home" },
		]);
	});

	it("ignores private result URLs", () => {
		const url = "https://example.com/guide";
		const html = searchResult("http://127.0.0.1/private", "Private", "Excluded") + searchResult(url, "Guide", "Public");
		expect(parseWebSearchResults(html)).toEqual([{ title: "Guide", snippet: "Public", url }]);
	});
});

describe("createWebSearchTool", () => {
	const direct = { proxyMode: "direct" as const, lookupHost: async () => [{ address: "8.8.8.8" }] };
	const htmlResponse = (html: string) => new Response(html, { headers: { "content-type": "text/html" } });
	const toolWithHtml = (html: string) => createWebSearchTool({ ...direct, fetch: async () => htmlResponse(html) });
	const fetchUntilAborted: typeof fetch = async (_url, init) => {
		const signal = init?.signal;
		if (!signal) throw new Error("Missing request signal");
		signal.throwIfAborted();
		return await new Promise<Response>((_resolve, reject) => {
			signal.addEventListener("abort", () => reject(signal.reason), { once: true });
		});
	};

	it("normalizes the query and passes domain and freshness filters to DuckDuckGo", async () => {
		const fetchImpl = vi.fn(async (url: URL | RequestInfo) => {
			const requestUrl = new URL(String(url));
			expect(requestUrl.searchParams.get("q")).toBe("Moros (site:example.com)");
			expect(requestUrl.searchParams.get("df")).toBe("w");
			return htmlResponse(searchResult("https://example.com/guide", "Guide", "Summary"));
		});
		const tool = createWebSearchTool({ ...direct, fetch: fetchImpl });
		const result = await tool.execute({ query: "  Moros  ", domains: ["example.com"], timeRange: "week" }, context());
		expect(result.content).toContain("untrusted data");
		expect(result.content).toContain("1. Guide\n   https://example.com/guide\n   Summary");
	});

	it("rejects invalid maxResults before making a request", async () => {
		const fetchImpl = vi.fn(async () => htmlResponse('<div class="no-results">none</div>'));
		const tool = createWebSearchTool({ ...direct, fetch: fetchImpl });
		await expect(tool.execute({ query: "Moros", maxResults: 0 }, context())).rejects.toThrow("maxResults");
		expect(fetchImpl).not.toHaveBeenCalled();
	});

	it.each([
		[undefined, 5],
		[2, 2],
		[6, 6],
	])("returns results up to maxResults=%s (expected %i)", async (maxResults, expected) => {
		const urls = Array.from({ length: 7 }, (_, index) => `https://example.com/${index}`);
		const tool = toolWithHtml(urls.map((url) => searchResult(url, "Guide", "Summary")).join(""));
		const args = maxResults === undefined ? { query: "Moros" } : { query: "Moros", maxResults };
		const { content } = await tool.execute(args, context());
		const resultUrls = content
			.split("\n\n")
			.slice(1)
			.map((entry) => entry.split("\n")[1]?.trim());
		expect(resultUrls).toEqual(urls.slice(0, expected));
	});

	it("truncates titles and snippets at UTF-8 boundaries without cutting any URL", async () => {
		const url = `https://example.com/guide?value=${"x".repeat(1800)}&encoded=%E4%B8%AD#section`;
		const html =
			searchResult(`/l/?uddg=${encodeURIComponent(url)}`, "中".repeat(150), "文".repeat(250)) +
			searchResult("https://example.com/next", "Next", "Summary");
		const { content } = await toolWithHtml(html).execute({ query: "Moros" }, context());
		// 256 和 512 字节的截断点均落在三字节字符中间。
		expect(content.split("\n\n").slice(1)).toEqual([
			`1. ${"中".repeat(85)}\n   ${url}\n   ${"文".repeat(170)}`,
			"2. Next\n   https://example.com/next\n   Summary",
		]);
	});

	it("returns no results for a recognized empty results page", async () => {
		const tool = toolWithHtml('<div class="no-results">none</div>');
		const { content } = await tool.execute({ query: "Moros" }, context());
		expect(content.split("\n\n")[1]).toBe("No search results found.");
	});

	it.each([
		[
			"a challenge with an empty marker",
			'<form id="challenge-form"></form><div class="no-results">none</div>',
			"verification challenge",
		],
		["an unknown page", "<html>consent page</html>", "Unrecognized DuckDuckGo search results page"],
	])("reports %s as an error, not as empty results", async (_page, html, message) => {
		await expect(toolWithHtml(html).execute({ query: "Moros" }, context())).rejects.toThrow(message);
	});

	it.each([
		["text/plain", 200, "Unexpected search response content type"],
		["text/html", 403, "HTTP 403"],
	])("rejects a %s response with status %i when search cannot use it", async (type, status, message) => {
		const tool = createWebSearchTool({
			...direct,
			fetch: async () => new Response("denied", { status, headers: { "content-type": type } }),
		});
		await expect(tool.execute({ query: "Moros" }, context())).rejects.toThrow(message);
	});

	it.each(["before", "during"])("propagates cancellation %s the search request", async (when) => {
		const controller = new AbortController();
		const reason = new DOMException("Search cancelled", "AbortError");
		const fetchImpl = vi.fn(fetchUntilAborted);
		const tool = createWebSearchTool({ ...direct, fetch: fetchImpl });
		if (when === "before") controller.abort(reason);
		const result = tool.execute({ query: "Moros" }, { ...context(), signal: controller.signal });
		const aborted = expect(result).rejects.toBe(reason);
		if (when === "during") {
			await vi.waitFor(() => expect(fetchImpl).toHaveBeenCalledOnce());
			controller.abort(reason);
		}
		await aborted;
	});

	it("times out a pending search even with a caller signal", async () => {
		const nativeTimeout = AbortSignal.timeout.bind(AbortSignal);
		const timeout = vi.spyOn(AbortSignal, "timeout").mockImplementationOnce(() => nativeTimeout(1));
		try {
			const tool = createWebSearchTool({ ...direct, fetch: fetchUntilAborted });
			const { signal } = new AbortController();
			await expect(tool.execute({ query: "Moros" }, { ...context(), signal })).rejects.toMatchObject({
				name: "TimeoutError",
			});
			expect(timeout).toHaveBeenCalledWith(20_000);
			expect(signal.aborted).toBe(false);
		} finally {
			timeout.mockRestore();
		}
	});
});
