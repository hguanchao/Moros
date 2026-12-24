/** 租约持有者信息；写入锁文件，冲突时原样回给调用方。 */
export interface SessionLeaseOwner {
	/** 持有进程的 PID。 */
	readonly pid: number;
	/** 进程内唯一令牌，区分同一 PID 的多个 Core 实例。 */
	readonly token: string;
	/** 占用开始时间（ISO）。 */
	readonly startedAt: string;
	/** 最近一次心跳时间（ISO）。 */
	readonly heartbeatAt: string;
	/** 宿主类型，仅用于诊断文案（tui / test）。 */
	readonly host?: string;
}
/** 会话已被另一个进程或窗口占用。 */
export declare class SessionBusyError extends Error {
	readonly owner: SessionLeaseOwner;
	constructor(sessionId: string, owner: SessionLeaseOwner);
}
export interface SessionLeaseOptions {
	/** 覆盖 PID，测试注入用。 */
	readonly pid?: number;
	/** 覆盖令牌，测试注入用。 */
	readonly token?: string;
	/** 覆盖时钟，测试过期逻辑用。 */
	readonly now?: () => Date;
	/** 心跳间隔毫秒。 */
	readonly heartbeatMs?: number;
	/** 过期阈值毫秒。 */
	readonly staleMs?: number;
	/** 占用者类型，写入诊断信息。 */
	readonly host?: string;
	/** 强制接管：忽略现有锁并覆盖。 */
	readonly force?: boolean;
	/** 心跳写入失败；同一失败连续期间只回调一次。 */
	readonly onHeartbeatError?: (error: unknown) => void;
}
/**
 * 会话目录级独占租约。
 *
 * 事件流是「读最后一条 → 分配下一个 seq → 追加」，跨进程没有锁时两个窗口会写出重复
 * seq，回放直接损坏。租约用独占创建（`wx`）保证只有一个写入者，靠定时心跳标活；
 * 持有者崩溃后心跳停止，超过阈值即可被后来者接管。锁失败时抛 `SessionBusyError`，
 * 由宿主提示用户关闭另一个窗口或显式强制接管。
 *
 * 锁文件是会话目录里的旁路文件，不进入事件流，也不参与导出。
 */
export declare class SessionLease {
	#private;
	private constructor();
	/** 当前持有者快照。 */
	get owner(): SessionLeaseOwner;
	/**
	 * 获取会话租约；被占用且未过期时抛 `SessionBusyError`。
	 * @param directory 会话目录。
	 * @param sessionId 会话 ID，只用于报错。
	 * @param options 时钟、PID、强制接管等可注入项。
	 */
	static acquire(directory: string, sessionId: string, options?: SessionLeaseOptions): Promise<SessionLease>;
	/**
	 * 释放租约并停止心跳。锁文件已被其他接管者替换时不会误删。
	 * 可重复调用。
	 */
	release(): Promise<void>;
}
