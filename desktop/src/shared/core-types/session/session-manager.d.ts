import { z } from "zod";
import { EventStore } from "./event-store.ts";
import { type RandomBytes } from "./session-id.ts";
import type { EventRecord, NewEvent } from "../events/schema.ts";
declare const SessionMetaSchema: z.ZodObject<
	{
		id: z.ZodString;
		title: z.ZodString;
		projectRoot: z.ZodString;
		workspaceRoot: z.ZodOptional<z.ZodString>;
		roots: z.ZodOptional<z.ZodArray<z.ZodString>>;
		createdAt: z.ZodString;
		updatedAt: z.ZodString;
		mode: z.ZodEnum<{
			standard: "standard";
			creator: "creator";
		}>;
		archived: z.ZodDefault<z.ZodBoolean>;
		forkedFrom: z.ZodOptional<z.ZodString>;
	},
	z.core.$strip
>;
export type SessionMeta = z.infer<typeof SessionMetaSchema>;
export declare class SessionNotArchivedError extends Error {
	constructor();
}
/** 管理单个会话的元数据视图与事件追加入口。 */
export declare class Session {
	#private;
	readonly events: EventStore;
	/** 会话目录：附件、报告等边车文件都放在该目录下。 */
	readonly directory: string;
	constructor(meta: SessionMeta, events: EventStore, directory: string);
	get meta(): SessionMeta;
	/** @internal Refresh the snapshot after rereading the event stream under its lease. */
	refreshMeta(meta: SessionMeta): void;
	/** 追加一个通过 schema 校验的领域事件。 */
	append(event: NewEvent): Promise<EventRecord>;
}
export interface SessionManagerOptions {
	readonly now?: () => Date;
	/** 会话 ID 的随机字节源；缺省走 `node:crypto.randomBytes`，测试可注入固定值。 */
	readonly randomBytes?: RandomBytes;
	readonly onRecoveryWarning?: (message: string) => void;
}
/**
 * 管理本地会话存储：按项目目录组织、一个会话一个目录、元数据由事件流派生。
 *
 * 布局：`<root>/sessions/<项目哈希>/<会话ID>/stream.jsonl`。项目目录名由项目路径确定性
 * 派生（projectDirName），启动时无需扫描即可定位；`<id>` 目录内是会话的全部文件。
 * 会话 ID 是 26 字符小写 ULID（session-id.ts）；旧版 17 位本地时间戳目录名仍
 * 能被 `open` / `list` 读回，两者可混存。旧布局（`<root>/sessions/<id>/events.jsonl`）
 * 不再读取，扫描时自然跳过。
 */
export declare class SessionManager {
	#private;
	constructor(root: string, options?: SessionManagerOptions);
	/** 创建项目目录下的新会话目录并追加 session.created 事件。 */
	create(
		projectRoot: string,
		options?: {
			mode?: "standard" | "creator";
			title?: string;
			id?: string;
			forkedFrom?: string;
			/** 文件/沙箱根目录；缺省等于 projectRoot。 */
			workspaceRoot?: string;
			/** 全部可访问的沙箱根；首个必须是 workspaceRoot（缺省时等于 projectRoot）。 */
			roots?: readonly string[];
		},
	): Promise<Session>;
	/**
	 * 打开会话：按 ID 在所有项目目录中定位会话目录，加载事件流并从中派生元数据。
	 * @throws ID 非法或会话不存在时抛出错误；事件流损坏（seq 不连续）由 EventStore 校验抛出。
	 */
	open(id: string): Promise<Session>;
	/** Open a session handle without loading or repairing its event stream. */
	openForMutation(id: string): Promise<Session>;
	resolveIdForMutation(spec: string): Promise<string>;
	/**
	 * 修改会话标题：追加 `session.renamed` 事件并更新列表投影。
	 * @param session 目标会话。
	 * @param title 新标题（控制字符已清洗，最长 60 码位）。
	 * @throws 标题为空时抛出错误。
	 */
	rename(session: Session, title: string): Promise<void>;
	/**
	 * 会话是否可被 LLM 自动命名：无显式命名投影（state.title）且 created 标题是
	 * 「未命名」哨兵。用户改名与后台生成都会写入 state.title；fork（Fork of …）、
	 * Code review、Subagent task 等创建即命名的会话由 created 标题排除。
	 * 后台标题任务在调度与写回前各检查一次；写回前的复查即改名竞态的 CAS。
	 */
	isAutoTitleable(session: Session): Promise<boolean>;
	/**
	 * 归档或取消归档会话：追加事件并更新列表投影。
	 * @param session 目标会话。
	 * @param archived 是否归档。
	 */
	archive(session: Session, archived: boolean): Promise<void>;
	/** Refresh one session snapshot from its event stream while the caller holds its lease. */
	refresh(session: Session): Promise<void>;
	/**
	 * 把用户输入的会话标识解析成完整 ID：精确命中优先，否则尝试唯一前缀匹配。
	 *
	 * 26 位 ULID 手输成本高，CLI 与 TUI 都可以只给前几位；歧义时列出全部候选，
	 * 让调用方提示用户补长前缀，不擅自选一个。精确命中只做目录定位，不读事件流。
	 */
	resolveId(spec: string): Promise<string>;
	/**
	 * 列出本地会话元数据，按最后活动时间升序。
	 *
	 * 每个会话只读事件流头部与尾部各一小块：首行派生标题与项目，尾行给出最后活动时间，
	 * 不读全量事件流。
	 * @param projectRoot 提供时按项目哈希直查目录，只返回该项目的会话。
	 */
	list(projectRoot?: string): Promise<SessionMeta[]>;
	/**
	 * 删除会话：整个会话目录直接销毁，不保留回收站；项目目录变空后顺带回收，
	 * 避免反复新建/清理空会话留下大量空壳。
	 * @throws 会话不存在时抛出错误。
	 */
	delete(id: string): Promise<void>;
	/**
	 * 返回会话目录路径；附件、报告等边车文件都放在该目录下。
	 * @throws 会话不存在时抛出错误。
	 */
	directory(id: string): Promise<string>;
	/**
	 * 从源会话分叉出新会话：新会话以独立的 session.created 开头（带 forkedFrom），
	 * 随后复制源会话 seq ≤ uptoSeq 的其余事件；seq 由新事件流重新编号，ts 保留原始时间。
	 * 源会话不受影响。
	 * @param source 源会话句柄。
	 * @param uptoSeq 复制到的事件序号；缺省复制全部。
	 * @returns 新会话与复制的事件条数。
	 */
	fork(
		source: Session,
		uptoSeq?: number,
	): Promise<{
		session: Session;
		copied: number;
	}>;
}
export {};
