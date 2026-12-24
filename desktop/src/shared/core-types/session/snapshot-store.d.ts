export interface SnapshotFile {
	path: string;
	op: "create" | "modify" | "delete";
	before: string | null;
	after: string | null;
}
export interface SnapshotRecord {
	id: string;
	phase: "before" | "after" | "rollback";
	seq: number;
	files: SnapshotFile[];
	/** 记录写入时间（索引行里的 ts）；旧索引缺失时为空。 */
	ts?: string;
}
/** 内容寻址对象库；对象先写临时文件，再原子重命名到哈希路径。 */
export declare class SnapshotStore {
	#private;
	constructor(
		root: string,
		now?: () => Date,
		options?: {
			onRecoveryWarning?: (message: string) => void;
		},
	);
	put(content: Uint8Array): Promise<string>;
	get(hash: string): Promise<Buffer>;
	appendRecord(sessionId: string, record: SnapshotRecord): Promise<void>;
	/**
	 * 读取会话的快照索引记录（逐行容错，ADR-15）。
	 *
	 * 与 EventStore 的恢复语义对齐但更保守：索引是只读消费的 append-only 文件，
	 * 坏行（崩溃半行、磁盘坏块）跳过并告警，**不改写文件**——坏行之前的检查点仍然
	 * 合法可用，一个坏行不再让该会话全部检查点瘫痪。
	 * @param sessionId 会话 ID。
	 * @returns 解析成功的快照记录（保序）。
	 */
	readRecords(sessionId: string): Promise<SnapshotRecord[]>;
}
