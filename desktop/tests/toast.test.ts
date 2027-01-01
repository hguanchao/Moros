import { afterEach, describe, expect, it, vi } from "vitest";

import { dismissToast, showToast, subscribeToast, toastSnapshot } from "../src/utils/toast.ts";

afterEach(() => {
	dismissToast();
	vi.useRealTimers();
});

describe("全局轻提示（Undo Toast）", () => {
	it("重复触发时替换当前提示并重置计时器", () => {
		vi.useFakeTimers();
		const seen: string[] = [];
		const unsubscribe = subscribeToast(() => {
			seen.push(toastSnapshot()?.message ?? "none");
		});
		showToast({ message: "已归档", durationMs: 1000 });
		expect(toastSnapshot()?.message).toBe("已归档");
		vi.advanceTimersByTime(600);
		showToast({
			message: "已归档 2 个会话",
			tone: "success",
			action: { label: "撤销", run: () => undefined },
			durationMs: 1000,
		});
		expect(toastSnapshot()).toMatchObject({ message: "已归档 2 个会话", tone: "success" });
		expect(toastSnapshot()?.action?.label).toBe("撤销");
		// 第一条的计时器已清掉：再过 600ms 不应消失，满 1000ms 才消失。
		vi.advanceTimersByTime(600);
		expect(toastSnapshot()?.message).toBe("已归档 2 个会话");
		vi.advanceTimersByTime(400);
		expect(toastSnapshot()).toBeUndefined();
		expect(seen.at(-1)).toBe("none");
		unsubscribe();
	});

	it("dismissToast 只关闭 id 匹配的提示", () => {
		const first = showToast({ message: "第一条" });
		const second = showToast({ message: "第二条" });
		dismissToast(first);
		expect(toastSnapshot()?.id).toBe(second);
		dismissToast(second);
		expect(toastSnapshot()).toBeUndefined();
	});
});
