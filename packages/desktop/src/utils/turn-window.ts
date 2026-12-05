/** 初始渲染的回合窗口：只渲染最近 N 轮，向上滚动时分批放量。 */
export const TURN_WINDOW_INITIAL = 30;
/** 每次向上滚动 / 点击「加载更早」增加的回合数。 */
export const TURN_WINDOW_STEP = 30;

/**
 * 取时间线的最近 `size` 轮。
 *
 * 窗口足够大时原样返回，保持数组引用稳定（Transcript 的回合 memo 依赖它）；
 * 窗口化只影响渲染，不裁剪 `turns` 本身，向上加载时无需重新投影事件。
 */
export function windowTurns<T>(turns: readonly T[], size: number): readonly T[] {
	if (size <= 0) return [];
	return turns.length <= size ? turns : turns.slice(turns.length - size);
}

/** 让下标 `index` 的回合进入窗口所需的最小窗口大小。 */
export function windowSizeForTurn(total: number, index: number, current: number): number {
	if (index < 0 || index >= total) return current;
	return Math.max(current, total - index);
}
