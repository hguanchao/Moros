// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { Dropdown, type DropdownOption } from "../src/components/Dropdown.tsx";

afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

const OPTIONS: readonly DropdownOption[] = [
	{ value: "ask", label: "每次询问" },
	{ value: "auto", label: "自动批准" },
];

describe("Dropdown 浮层", () => {
	it("打开后焦点落在当前选中项", () => {
		render(<Dropdown value="auto" options={OPTIONS} onChange={() => undefined} />);

		fireEvent.click(screen.getByRole("button", { name: "自动批准" }));

		const options = screen.getAllByRole("option");
		expect(document.activeElement).toBe(options[1]);
	});

	it("退场未结束就重新打开时焦点仍移回菜单", () => {
		vi.useFakeTimers();
		const { container } = render(<Dropdown value="ask" options={OPTIONS} onChange={() => undefined} />);
		const trigger = container.querySelector<HTMLButtonElement>(".dropdown-trigger");
		expect(trigger).not.toBeNull();
		if (trigger === null) return;

		act(() => {
			fireEvent.click(trigger);
		});
		expect(screen.getByRole("listbox")).toBeTruthy();

		act(() => {
			fireEvent.click(trigger);
		});
		expect(container.querySelector(".dropdown-menu.is-closing")).not.toBeNull();

		// 120ms 退场计时器尚未触发：此时重开，menuMounted 一直为 true，焦点也必须回到菜单。
		act(() => {
			fireEvent.click(trigger);
		});
		const menu = container.querySelector(".dropdown-menu");
		expect(menu).not.toBeNull();
		expect(menu?.classList.contains("is-closing")).toBe(false);
		expect(menu?.contains(document.activeElement)).toBe(true);
	});
});
