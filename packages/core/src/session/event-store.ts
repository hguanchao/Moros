import { mkdir, open, readFile, truncate, type FileHandle } from "node:fs/promises";
import { dirname } from "node:path";

import { EventSchema, type EventRecord, type NewEvent } from "../events/schema.ts";
import { isMissingPath } from "../fs-error.ts";
import { isRecord } from "../guards.ts";

function storedArguments(name: string, args: unknown): unknown {
	if (name === "background_start") return {};
	if (name === "background_send") return isRecord(args) ? { taskId: args.taskId } : {};
	return args;
}

function omitBackgroundContent(event: EventRecord): void {
	if (event.type === "llm.response") {
		event.payload.toolCalls = event.payload.toolCalls.map((call) => {
			if (!isRecord(call) || typeof call.name !== "string") return call;
			const args = storedArguments(call.name, call.arguments);
			return args === call.arguments ? call : { ...call, arguments: args };
		});
	} else if (event.type === "tool.call" || event.type === "approval.requested") {
		event.payload.args = storedArguments(event.payload.tool, event.payload.args);
		if (
			event.type === "approval.requested" &&
			(event.payload.tool === "background_start" || event.payload.tool === "background_send")
		) {
			event.payload.reason = `Tool requires approval: ${event.payload.tool}`;
		}
	} else if (
		event.type === "approval.reviewed" &&
		(event.payload.tool === "background_start" || event.payload.tool === "background_send")
	) {
		event.payload.reason = "Background command review";
	} else if (event.type === "tool.result" && event.payload.tool === "background_logs" && !event.payload.isError) {
		event.payload.result = "[Background output omitted]";
	}
}

/**
 * 追加后多久把数据刷到磁盘。
 *
 * 每条事件都 fsync 的代价是 1.5ms/条（本机实测），一回合几十条就吃掉几十毫秒；而
 * Codex（JSONL + 单写线程）、pi（appendFileSync）、Crush/OpenCode（SQLite WAL）都不在
 * 每条记录上 fsync。这里用 250ms 的合并刷盘：崩溃最多丢这个窗口内的事件，残行由
 * load 时的截断逻辑接住，不会写出坏 seq。
 */
const DURABLE_FLUSH_MS = 250;

/** 写句柄空闲多久后关闭：常驻句柄省掉 open/close，但长跑进程不该为每个会话留一个 fd。 */
const HANDLE_IDLE_MS = 5_000;

export interface EventStoreOptions {
	now?: () => Date;
	onRecoveryWarning?: (message: string) => void;
	/** 写句柄空闲关闭时间；测试可调小。 */
	handleIdleMs?: number;
}

export interface ConversationEventsPage {
	readonly events: readonly EventRecord[];
	/** 最近一次输入替换事件的 seq；从未替换时为 0。 */
	readonly revisionSeq: number;
	/** 本次读取的原始事件流末尾 seq，不受分页影响。 */
	readonly lastSeq: number;
}

/** 仅追加 JSONL 事件，并在恢复时裁去崩溃留下的不完整尾行。 */
export class EventStore {
	readonly #path: string;
	readonly #now: () => Date;
	readonly #onRecoveryWarning: (message: string) => void;
	#events: EventRecord[] = [];
	#loaded: Promise<void> | undefined;
	#pending: Promise<void> = Promise.resolve();
	/** 有已写入但未 fsync 的事件。 */
	#dirty = false;
	#flushTimer: NodeJS.Timeout | undefined;
	/** 常驻的追加句柄：每条事件都 open/close 在 Windows 上要 0.54ms，常驻后降到 0.03ms。 */
	#handle: FileHandle | undefined;
	#handleTimer: NodeJS.Timeout | undefined;
	readonly #handleIdleMs: number;
	readonly #listeners = new Set<(event: EventRecord) => void>();

	constructor(path: string, options: EventStoreOptions = {}) {
		this.#path = path;
		this.#now = options.now ?? (() => new Date());
		this.#onRecoveryWarning = options.onRecoveryWarning ?? (() => undefined);
		this.#handleIdleMs = options.handleIdleMs ?? HANDLE_IDLE_MS;
	}

	get lastSeq(): number {
		return this.#events.at(-1)?.seq ?? 0;
	}

	async load(): Promise<readonly EventRecord[]> {
		if (!this.#loaded) {
			this.#loaded = this.#loadFromDisk();
		}
		await this.#loaded;
		return this.#events;
	}

	/** Reload the stream while preserving listeners; callers must hold its session lease. */
	async reload(): Promise<readonly EventRecord[]> {
		const operation = this.#pending.then(async () => {
			this.#events = [];
			this.#loaded = undefined;
			return this.load();
		});
		this.#pending = operation.then(
			() => undefined,
			() => undefined,
		);
		return operation;
	}

	async #loadFromDisk(): Promise<void> {
		await mkdir(dirname(this.#path), { recursive: true });
		let bytes: Buffer;
		try {
			bytes = await readFile(this.#path);
		} catch (error) {
			if (isMissingPath(error)) return;
			throw error;
		}

		const lastNewline = bytes.lastIndexOf(0x0a);
		const completeLength = lastNewline + 1;
		if (completeLength !== bytes.length) {
			const discardedBytes = bytes.length - completeLength;
			// 句柄还开着时截断在 Windows 上可能被共享模式挡住，先关掉再截
			await this.#discardHandle();
			await truncate(this.#path, completeLength);
			bytes = bytes.subarray(0, completeLength);
			this.#onRecoveryWarning(`Truncated ${discardedBytes} incomplete trailing event bytes in ${this.#path}`);
		}

		const lines = bytes
			.toString("utf8")
			.split("\n")
			.filter((line) => line.length > 0);
		for (const [index, line] of lines.entries()) {
			let raw: unknown;
			try {
				raw = JSON.parse(line);
			} catch (error) {
				throw new Error(`Invalid event JSON at line ${index + 1}`, { cause: error });
			}
			const event = EventSchema.parse(raw);
			const expected = index + 1;
			if (event.seq !== expected) {
				throw new Error(`Invalid event sequence at line ${index + 1}: expected ${expected}, received ${event.seq}`);
			}
			this.#events.push(event);
		}
	}

	async append(input: NewEvent): Promise<EventRecord> {
		let result!: EventRecord;
		const operation = this.#pending.then(async () => {
			await this.load();
			result = EventSchema.parse({ ...input, seq: this.lastSeq + 1, ts: input.ts ?? this.#now().toISOString() });
			omitBackgroundContent(result);
			try {
				const file = await this.#appendHandle();
				await file.writeFile(`${JSON.stringify(result)}\n`, "utf8");
			} catch (error) {
				// 句柄可能指向已被删除/替换的文件：丢掉它，下次重开，错误照常抛给调用方
				await this.#discardHandle();
				throw error;
			}
			this.#events.push(result);
			this.#markDirty();
			for (const listener of [...this.#listeners]) {
				// 订阅方（IPC 推送等）抛错不能让已落盘的 append 失败：调用方会误以为事件没写成。
				try {
					listener(result);
				} catch (error) {
					this.#onRecoveryWarning(
						`Event listener failed after appending seq ${result.seq}: ${error instanceof Error ? error.message : String(error)}`,
					);
				}
			}
		});
		this.#pending = operation.catch(() => undefined);
		await operation;
		return result;
	}

	/** 取追加句柄；首次使用时打开，并重置空闲计时。 */
	async #appendHandle(): Promise<FileHandle> {
		if (this.#handle === undefined) this.#handle = await open(this.#path, "a");
		this.#touchHandle();
		return this.#handle;
	}

	#touchHandle(): void {
		if (this.#handleTimer !== undefined) clearTimeout(this.#handleTimer);
		this.#handleTimer = setTimeout(() => {
			this.#handleTimer = undefined;
			void this.close().catch(() => undefined);
		}, this.#handleIdleMs);
		this.#handleTimer.unref();
	}

	/** 丢弃当前句柄（写失败或需要截断时）。 */
	async #discardHandle(): Promise<void> {
		if (this.#handleTimer !== undefined) {
			clearTimeout(this.#handleTimer);
			this.#handleTimer = undefined;
		}
		const handle = this.#handle;
		this.#handle = undefined;
		if (handle !== undefined) await handle.close().catch(() => undefined);
	}

	/** 关闭写句柄并把未刷盘数据落盘；可重复调用，之后仍可继续追加（会重新打开）。 */
	async close(): Promise<void> {
		if (this.#flushTimer !== undefined) {
			clearTimeout(this.#flushTimer);
			this.#flushTimer = undefined;
		}
		if (this.#dirty) await this.flushDurable().catch(() => undefined);
		await this.#discardHandle();
	}

	/** 标记有待刷盘事件，并安排一次合并刷盘。 */
	#markDirty(): void {
		this.#dirty = true;
		if (this.#flushTimer !== undefined) return;
		this.#flushTimer = setTimeout(() => {
			this.#flushTimer = undefined;
			void this.flushDurable().catch((error: unknown) => {
				this.#onRecoveryWarning(
					`Failed to flush ${this.#path}: ${error instanceof Error ? error.message : String(error)}`,
				);
			});
		}, DURABLE_FLUSH_MS);
		this.#flushTimer.unref();
	}

	/**
	 * 立即把已写入的事件刷到磁盘。
	 *
	 * 定时刷盘之外，回合结束与进程退出前调用它，把「最近 250ms 可能丢失」的窗口收掉；
	 * 可重复调用，没有待刷数据时是空操作。
	 */
	async flushDurable(): Promise<void> {
		await this.#pending;
		if (!this.#dirty) return;
		this.#dirty = false;
		if (this.#flushTimer !== undefined) {
			clearTimeout(this.#flushTimer);
			this.#flushTimer = undefined;
		}
		const handle = this.#handle;
		try {
			if (handle !== undefined) {
				await handle.sync();
			} else {
				const file = await open(this.#path, "r+");
				try {
					await file.sync();
				} finally {
					await file.close();
				}
			}
		} catch (error) {
			this.#dirty = true;
			throw error;
		}
	}

	/**
	 * 订阅实时事件流；回调在事件成功落盘并进入内存序列后被调用，按追加次序送达。
	 * @param listener 接收每条新事件的回调。
	 * @returns 取消订阅函数，可重复调用。
	 */
	subscribe(listener: (event: EventRecord) => void): () => void {
		this.#listeners.add(listener);
		return () => this.#listeners.delete(listener);
	}

	/**
	 * 只读快照：不拷贝，直接给出内部序列，供一次性聚合（用量、审计、导出）使用。
	 *
	 * 与 `read()` 的区别只在拷贝：`read()` 每次都 `filter` 出一份新数组，聚合类调用因此
	 * 多付一次全量拷贝。这里返回的数组会随追加增长，不要长期持有后当作稳定快照遍历。
	 */
	async snapshot(): Promise<readonly EventRecord[]> {
		await this.load();
		return this.#events;
	}

	async read(options: { fromSeq?: number; toSeq?: number } = {}): Promise<readonly EventRecord[]> {
		await this.load();
		return this.#events.filter(
			(event) =>
				(options.fromSeq === undefined || event.seq >= options.fromSeq) &&
				(options.toSeq === undefined || event.seq <= options.toSeq),
		);
	}

	/** 按顺序折叠输入替换，保留生效对话事件的原始 seq。 */
	async readConversation(): Promise<ConversationEventsPage> {
		await this.load();
		const events: EventRecord[] = [];
		let revisionSeq = 0;
		for (const event of this.#events) {
			if (event.type === "user.input" && event.payload.replacesInputSeq !== undefined) {
				const targetSeq = event.payload.replacesInputSeq;
				// 从尾部回退：每条移除的事件只会被回退一次。
				let index = events.length - 1;
				while (index >= 0 && events[index]!.seq > targetSeq) index -= 1;
				const target = events[index];
				if (target?.seq === targetSeq && target.type === "user.input") events.length = index;
				revisionSeq = event.seq;
			}
			events.push(event);
		}
		return { events, revisionSeq, lastSeq: this.lastSeq };
	}

	/**
	 * 分页读取：取 `beforeSeq` 之前最近的 `limit` 条（不含该 seq），按 seq 升序返回。
	 * 用于界面先加载尾部、再向上翻历史，避免一次全量读入。
	 * @param options beforeSeq 上界（缺省为流末尾之后）；limit 1~500，缺省 200。
	 */
	async readPage(options: { beforeSeq?: number; limit?: number } = {}): Promise<readonly EventRecord[]> {
		await this.load();
		const limit = Math.min(Math.max(options.limit ?? 200, 1), 500);
		// seq 从 1 起连续（load 时已校验），因此 seq 与下标一一对应：直接按下标截取，
		// 不必先 filter 出一份全量拷贝。
		const endIndex = Math.min(this.#events.length, Math.max(0, (options.beforeSeq ?? this.lastSeq + 1) - 1));
		return this.#events.slice(Math.max(0, endIndex - limit), endIndex);
	}
}
