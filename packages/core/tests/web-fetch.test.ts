import { describe, expect, it, vi } from "vitest";

import type { ToolContext } from "../src/harness/types.ts";
import {
	assertPublicDestination,
	bodyToText,
	createWebFetchTool,
	isPrivateAddress,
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

	it("manual/system 模式的代理不能被自定义 fetch 覆盖", async () => {
		// 自定义 fetch 与代理互斥（与 HttpTransport 同一约束），避免测试里代理静默失效。
		const fetchImpl = vi.fn(async () => new Response("ok", { status: 200 })) as unknown as typeof fetch;
		for (const options of [
			{ proxyMode: "manual" as const, httpProxy: "http://127.0.0.1:7890" },
			{ proxyMode: "system" as const, env: { HTTPS_PROXY: "http://127.0.0.1:7890" } },
		]) {
			const tool = createWebFetchTool({ ...options, fetch: fetchImpl });
			await expect(tool.execute({ url: PUBLIC_URL }, context())).rejects.toThrow(
				"Custom fetch implementations cannot be combined with a proxy",
			);
		}
		expect(fetchImpl).not.toHaveBeenCalled();
	});
});
