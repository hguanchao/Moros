/**
 * 提问队列已下沉到 Core 统一持有；这里只保留 TUI 的导入路径。
 */
export {
	createQuestionBroker,
	type QuestionBroker,
	type QuestionBrokerOptions,
} from "@moros/core/harness/question-broker.ts";
