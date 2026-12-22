import { describe, expect, it } from "vitest";

import { TURN_WINDOW_INITIAL, TURN_WINDOW_STEP, windowSizeForTurn, windowTurns } from "../src/utils/turn-window.ts";

describe("回合窗口", () => {
	const turns = Array.from({ length: 100 }, (_, index) => index);

	it("窗口足够大时原样返回，保持数组引用稳定", () => {
		const small = turns.slice(0, 10);
		expect(windowTurns(small, TURN_WINDOW_INITIAL)).toBe(small);
	});

	it("超过窗口时只取最近 N 轮", () => {
		const visible = windowTurns(turns, TURN_WINDOW_INITIAL);
		expect(visible).toHaveLength(TURN_WINDOW_INITIAL);
		expect(visible[0]).toBe(100 - TURN_WINDOW_INITIAL);
		expect(visible.at(-1)).toBe(99);
	});

	it("窗口为 0 时不渲染任何回合", () => {
		expect(windowTurns(turns, 0)).toEqual([]);
	});

	it("搜索结果对应的回合会被窗口覆盖", () => {
		expect(windowSizeForTurn(100, 99, TURN_WINDOW_INITIAL)).toBe(TURN_WINDOW_INITIAL);
		expect(windowSizeForTurn(100, 0, TURN_WINDOW_INITIAL)).toBe(100);
		expect(windowSizeForTurn(100, -1, TURN_WINDOW_INITIAL)).toBe(TURN_WINDOW_INITIAL);
		expect(TURN_WINDOW_STEP).toBeGreaterThan(0);
	});
});
