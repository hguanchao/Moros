/** 将会话附件以原子写入方式保存到会话目录的 attachments/ 下。 */
export declare class AttachmentStore {
	#private;
	/** 保存附件字节；附件 ID 必须由调用方生成且仅含安全文件名字符。 */
	put(sessionDirectory: string, attachmentId: string, content: Uint8Array): Promise<void>;
	/** 读取会话附件；缺失或 ID 非法时抛出错误。 */
	get(sessionDirectory: string, attachmentId: string): Promise<Buffer>;
}
