// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { JSX } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { BrowserBounds, DesktopBridge } from "../src/shared/contract.ts";
import { I18nProvider } from "../src/i18n/index.tsx";
import { BrowserPage, normalizeBrowserAddress } from "../src/views/BrowserPage.tsx";

beforeEach(() => {
	vi.stubGlobal(
		"ResizeObserver",
		class {
			observe(): void {}
			unobserve(): void {}
			disconnect(): void {}
		},
	);
	vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
		left: 100,
		top: 80,
		width: 420,
		height: 600,
		right: 520,
		bottom: 680,
		x: 100,
		y: 80,
		toJSON: () => ({}),
	} as DOMRect);
});

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

function wrap(node: JSX.Element): JSX.Element {
	return <I18nProvider choice="zh-CN">{node}</I18nProvider>;
}

function stubBridge() {
	const urlHandlers: Array<(info: { url: string }) => void> = [];
	const bridge = {
		openExternal: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		browserOpen: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		browserNavigate: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		browserBack: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		browserForward: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		browserReload: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		browserSetBounds: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		browserSetVisible: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		browserClose: vi.fn().mockResolvedValue({ ok: true, value: undefined }),
		onBrowserUrl: (handler: (info: { url: string }) => void) => {
			urlHandlers.push(handler);
			return () => undefined;
		},
	};
	vi.stubGlobal("moros", bridge as unknown as DesktopBridge);
	return { bridge, urlHandlers };
}

const BOUNDS: BrowserBounds = { x: 100, y: 80, width: 420, height: 600 };

describe("浏览器 BrowserPage（原生子 WebView）", () => {
	it("normalizeBrowserAddress 仅接受 http(s) 与本地地址", () => {
		expect(normalizeBrowserAddress("localhost:3000")).toBe("http://localhost:3000");
		expect(normalizeBrowserAddress("127.0.0.1:8080/x")).toBe("http://127.0.0.1:8080/x");
		expect(normalizeBrowserAddress("example.com/docs")).toBe("https://example.com/docs");
		expect(normalizeBrowserAddress("https://example.com")).toBe("https://example.com");
		expect(normalizeBrowserAddress("file:///C:/secret")).toBeUndefined();
		expect(normalizeBrowserAddress("javascript:alert(1)")).toBeUndefined();
		expect(normalizeBrowserAddress("   ")).toBeUndefined();
	});

	it("地址栏导航创建原生 WebView（带面板 bounds），不使用 iframe；后退/前进/刷新/外部打开", async () => {
		const { bridge } = stubBridge();
		const { container } = render(wrap(<BrowserPage active />));
		expect(container.querySelector(".bp-hero")).not.toBeNull();
		const input = screen.getByLabelText("地址") as HTMLInputElement;
		const form = input.closest("form") as HTMLFormElement;

		fireEvent.change(input, { target: { value: "localhost:3000" } });
		fireEvent.submit(form);
		await waitFor(() => expect(bridge.browserOpen).toHaveBeenCalledWith("http://localhost:3000", BOUNDS));
		expect(container.querySelector("iframe")).toBeNull();
		expect(container.querySelector(".browser-frame-host")).not.toBeNull();

		fireEvent.change(input, { target: { value: "example.com" } });
		fireEvent.submit(form);
		expect(bridge.browserNavigate).toHaveBeenCalledWith("https://example.com");
		expect((screen.getByRole("button", { name: "后退" }) as HTMLButtonElement).disabled).toBe(false);

		fireEvent.click(screen.getByRole("button", { name: "后退" }));
		expect(bridge.browserNavigate).toHaveBeenLastCalledWith("http://localhost:3000");
		expect(input.value).toBe("http://localhost:3000");

		fireEvent.click(screen.getByRole("button", { name: "刷新" }));
		expect(bridge.browserReload).toHaveBeenCalledTimes(1);

		fireEvent.click(screen.getByRole("button", { name: "在外部浏览器中打开" }));
		expect(bridge.openExternal).toHaveBeenCalledWith("http://localhost:3000");
	});

	it("WebView 导航事件同步地址栏；切走标签隐藏原生层，卸载关闭 WebView", async () => {
		const { bridge, urlHandlers } = stubBridge();
		const { container, rerender, unmount } = render(wrap(<BrowserPage active />));
		const input = screen.getByLabelText("地址") as HTMLInputElement;
		fireEvent.change(input, { target: { value: "localhost:3000" } });
		fireEvent.submit(input.closest("form") as HTMLFormElement);
		await waitFor(() => expect(bridge.browserOpen).toHaveBeenCalledTimes(1));

		act(() => {
			for (const handler of urlHandlers) handler({ url: "http://localhost:3000/inbox" });
		});
		expect(input.value).toBe("http://localhost:3000/inbox");

		rerender(wrap(<BrowserPage active={false} />));
		await waitFor(() => expect(bridge.browserSetVisible).toHaveBeenCalledWith(false));
		rerender(wrap(<BrowserPage active />));
		await waitFor(() => expect(bridge.browserSetVisible).toHaveBeenCalledWith(true));

		expect(container.querySelector(".browser-frame-host")).not.toBeNull();
		unmount();
		expect(bridge.browserClose).toHaveBeenCalledTimes(1);
	});

	it("非法地址显示错误且不创建 WebView", () => {
		const { bridge } = stubBridge();
		render(wrap(<BrowserPage active />));
		const input = screen.getByLabelText("地址") as HTMLInputElement;
		fireEvent.change(input, { target: { value: "file:///C:/secret" } });
		fireEvent.submit(input.closest("form") as HTMLFormElement);
		expect(screen.getByRole("alert").textContent).toBe("地址仅支持 http(s) 与 localhost");
		expect(bridge.browserOpen).not.toHaveBeenCalled();
	});
});
