// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

import type { DesktopBridge, ProjectSnapshot } from "../src/shared/contract.ts";
import { AppProvider, useApp } from "../src/store/state.tsx";
import { useDesktopActions } from "../src/hooks/actions.ts";

afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
});

const project = {
	root: "C:/project",
	name: "project",
	target: { kind: "project", root: "C:/project" },
	recentProjects: [],
	trust: { required: false, decision: true, files: [], skillDirectories: [] },
	models: { providers: [] },
	skills: [],
	mcp: [],
	warnings: [],
} as unknown as ProjectSnapshot;

function useProbe() {
	const actions = useDesktopActions();
	const { state } = useApp();
	return { actions, state };
}

describe("打开项目对话框", () => {
	it("系统选择框返回前不进入加载态，选定项目后才加载", async () => {
		let resolveDialog: (value: unknown) => void = () => undefined;
		const pending = new Promise((resolve) => {
			resolveDialog = resolve;
		});
		vi.stubGlobal("moros", {
			openProjectDialog: vi.fn(() => pending),
		} as unknown as DesktopBridge);

		const { result } = renderHook(() => useProbe(), {
			wrapper: ({ children }: { children: ReactNode }) => <AppProvider>{children}</AppProvider>,
		});

		act(() => {
			void result.current.actions.openProjectDialog();
		});

		// 选择框仍开着：对话区不应显示「正在打开会话」。
		expect(result.current.state.isNavigating).toBe(false);

		await act(async () => {
			resolveDialog({ ok: true, value: project });
			await Promise.resolve();
		});

		await waitFor(() => expect(result.current.state.project?.root).toBe("C:/project"));
		expect(result.current.state.isNavigating).toBe(false);
	});
});
