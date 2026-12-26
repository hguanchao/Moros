// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect, type JSX, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AppSnapshot } from "../src/shared/contract.ts";
import { AppProvider, useApp, type Action } from "../src/store/state.tsx";
import { ConfirmProvider } from "../src/components/ConfirmDialog.tsx";
import { Sidebar } from "../src/components/Sidebar.tsx";

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

function Seed({ actions }: { readonly actions: readonly Action[] }): null {
	const { dispatch } = useApp();
	useEffect(() => {
		for (const action of actions) dispatch(action);
	}, [dispatch, actions]);
	return null;
}

function Providers({
	children,
	actions = [],
}: {
	readonly children: ReactNode;
	readonly actions?: readonly Action[];
}): JSX.Element {
	return (
		<AppProvider>
			<Seed actions={actions} />
			<ConfirmProvider>{children}</ConfirmProvider>
		</AppProvider>
	);
}

const app = {
	version: "test",
	platform: "win32",
	taskRoot: "C:/tasks",
	recentProjects: [],
	sidebarWidth: 280,
	panelWidth: 420,
	pinnedSessionIds: [],
} as unknown as AppSnapshot;

describe("侧栏抽屉（阶段 2）", () => {
	it("打开时焦点移入抽屉主体，Escape 关闭且只触发一次", () => {
		const onClose = vi.fn();
		render(
			<Providers actions={[{ type: "init", app }]}>
				<Sidebar open drawer onClose={onClose} />
			</Providers>,
		);

		const drawer = screen.getByRole("dialog", { name: "侧栏" });
		expect(document.activeElement).toBe(drawer);

		fireEvent.keyDown(drawer, { key: "Escape" });
		expect(onClose).toHaveBeenCalledTimes(1);
	});

	it("点击新建任务先关闭抽屉（onNavigate）且不再重复关闭", () => {
		const onClose = vi.fn();
		const onNavigate = vi.fn();
		render(
			<Providers actions={[{ type: "init", app }]}>
				<Sidebar open drawer onClose={onClose} onNavigate={onNavigate} />
			</Providers>,
		);

		fireEvent.click(screen.getByRole("button", { name: "新建任务" }));
		expect(onNavigate).toHaveBeenCalledTimes(1);
		expect(onClose).not.toHaveBeenCalled();
	});

	it("输入框内 Escape 不关闭抽屉，避免抢占编辑键", () => {
		const onClose = vi.fn();
		render(
			<Providers actions={[{ type: "init", app }]}>
				<Sidebar open drawer onClose={onClose} />
			</Providers>,
		);
		const input = document.createElement("input");
		document.body.appendChild(input);
		input.focus();

		fireEvent.keyDown(input, { key: "Escape" });
		expect(onClose).not.toHaveBeenCalled();
		input.remove();
	});
});
