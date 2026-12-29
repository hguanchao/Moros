// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import type { JSX } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AppErrorBoundary } from "../src/components/AppErrorBoundary.tsx";

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

function Broken(): JSX.Element {
	throw new Error("render failed");
}

describe("AppErrorBoundary", () => {
	it("renders children when there is no error", () => {
		render(
			<AppErrorBoundary>
				<div>正常内容</div>
			</AppErrorBoundary>,
		);
		expect(screen.getByText("正常内容")).toBeTruthy();
	});

	it("shows fallback with reload action when a child throws", () => {
		vi.spyOn(console, "error").mockImplementation(() => undefined);
		render(
			<AppErrorBoundary>
				<Broken />
			</AppErrorBoundary>,
		);
		expect(screen.getByRole("alert").textContent).toContain("界面出现错误");
		expect(screen.getByText("render failed")).toBeTruthy();
		expect(screen.getByRole("button", { name: "重新加载" })).toBeTruthy();
	});
});
