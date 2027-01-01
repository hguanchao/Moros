/** 全局轻提示（AI Patterns · Undo Toast）：同一时间只保留一条，重复触发直接替换。 */
export type ToastTone = "default" | "success" | "danger";

export interface ToastAction {
	readonly label: string;
	readonly run: () => void | Promise<void>;
}

export interface ToastState {
	readonly id: number;
	readonly message: string;
	readonly tone: ToastTone;
	readonly action: ToastAction | undefined;
}

export interface ShowToastOptions {
	readonly message: string;
	readonly tone?: ToastTone;
	readonly action?: ToastAction;
	/** 自动消失时长，默认 6s。 */
	readonly durationMs?: number;
}

const DEFAULT_DURATION_MS = 6000;

let current: ToastState | undefined;
let nextId = 1;
let timer: ReturnType<typeof setTimeout> | undefined;
const listeners = new Set<() => void>();

function emit(): void {
	for (const listener of listeners) listener();
}

/** 展示一条轻提示；返回本次提示的 id，可用于提前关闭。 */
export function showToast(options: ShowToastOptions): number {
	if (timer !== undefined) clearTimeout(timer);
	const id = nextId++;
	current = {
		id,
		message: options.message,
		tone: options.tone ?? "default",
		action: options.action,
	};
	emit();
	timer = setTimeout(() => dismissToast(id), options.durationMs ?? DEFAULT_DURATION_MS);
	return id;
}

export function dismissToast(id?: number): void {
	if (current === undefined || (id !== undefined && current.id !== id)) return;
	if (timer !== undefined) {
		clearTimeout(timer);
		timer = undefined;
	}
	current = undefined;
	emit();
}

export function subscribeToast(listener: () => void): () => void {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}

export function toastSnapshot(): ToastState | undefined {
	return current;
}
