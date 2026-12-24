import type { ToolDefinition } from "../../harness/types.ts";
/**
 * 结构化提问工具：模型在「这个决定该由用户做」时调用，宿主渲染成问卷卡并阻塞当前回合，
 * 用户的答案作为工具结果回灌模型，随后进入下一轮推理。
 *
 * 只在宿主提供 requestUserInput 回调时装配；无 UI 环境（CI / 无 TTY CLI）里工具不存在。
 * 执行本身不碰文件、不跑命令，因此按只读资源处理，免审批也免沙箱。
 */
export declare function createAskUserTool(): ToolDefinition;
