import type { LlmClientOptions, ModelRequest, ModelResponse, RetryOptions } from "./types.ts";
/** 单次模型请求的取消、重试和流式文本回调。 */
export interface CompleteOptions {
	signal?: AbortSignal;
	retry?: Partial<RetryOptions>;
	onText?: (text: string) => void;
	/** 推理模型的推理增量；与正文分开推送，不进入最终文本。 */
	onReasoning?: (text: string) => void;
	onRetry?: () => void;
}
/**
 * 通过协议注册表协调消息校验、HTTP 传输与重试。
 *
 * 协议路径、载荷形状和流解析都交给 `ProtocolAdapter`，这里只管编排：选适配器、套重试、
 * 把流式片段转成调用方要的增量。协议之间的差异不应泄漏到这一层。
 */
export declare class LlmClient {
	#private;
	constructor(
		options?: LlmClientOptions & {
			retry?: Partial<RetryOptions>;
		},
	);
	/** 完成模型响应；文本增量可选地经回调返回，最终结果包含完整规范消息数据。 */
	complete(request: ModelRequest, options?: CompleteOptions): Promise<ModelResponse>;
}
