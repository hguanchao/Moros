import { type EventRecord, type NewEvent } from "../events/schema.ts";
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
export declare class EventStore {
	#private;
	constructor(path: string, options?: EventStoreOptions);
	get lastSeq(): number;
	load(): Promise<readonly EventRecord[]>;
	/** Reload the stream while preserving listeners; callers must hold its session lease. */
	reload(): Promise<readonly EventRecord[]>;
	append(input: NewEvent): Promise<EventRecord>;
	/** 关闭写句柄并把未刷盘数据落盘；可重复调用，之后仍可继续追加（会重新打开）。 */
	close(): Promise<void>;
	/**
	 * 立即把已写入的事件刷到磁盘。
	 *
	 * 定时刷盘之外，回合结束与进程退出前调用它，把「最近 250ms 可能丢失」的窗口收掉；
	 * 可重复调用，没有待刷数据时是空操作。
	 */
	flushDurable(): Promise<void>;
	/**
	 * 订阅实时事件流；回调在事件成功落盘并进入内存序列后被调用，按追加次序送达。
	 * @param listener 接收每条新事件的回调。
	 * @returns 取消订阅函数，可重复调用。
	 */
	subscribe(listener: (event: EventRecord) => void): () => void;
	/**
	 * 只读快照：不拷贝，直接给出内部序列，供一次性聚合（用量、审计、导出）使用。
	 *
	 * 与 `read()` 的区别只在拷贝：`read()` 每次都 `filter` 出一份新数组，聚合类调用因此
	 * 多付一次全量拷贝。这里返回的数组会随追加增长，不要长期持有后当作稳定快照遍历。
	 */
	snapshot(): Promise<readonly EventRecord[]>;
	read(options?: { fromSeq?: number; toSeq?: number }): Promise<readonly EventRecord[]>;
	/** 按顺序折叠输入替换，保留生效对话事件的原始 seq。 */
	readConversation(): Promise<ConversationEventsPage>;
	/**
	 * 分页读取：取 `beforeSeq` 之前最近的 `limit` 条（不含该 seq），按 seq 升序返回。
	 * 用于界面先加载尾部、再向上翻历史，避免一次全量读入。
	 * @param options beforeSeq 上界（缺省为流末尾之后）；limit 1~500，缺省 200。
	 */
	readPage(options?: { beforeSeq?: number; limit?: number }): Promise<readonly EventRecord[]>;
}
