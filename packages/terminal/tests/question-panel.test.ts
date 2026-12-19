import { describe, expect, it } from "vitest";
import { stripVTControlCharacters } from "node:util";

import type { QuestionPromptState, QuestionRequest } from "../src/tui/app/contract/question.ts";
import { OTHER_ANSWER_LABEL } from "../src/tui/app/contract/question.ts";
import { questionKey } from "../src/tui/app/input/keys.ts";
import { renderQuestionPanel } from "../src/tui/app/panel/question-panel.ts";
import { buildQuestionAnswers } from "../src/tui/app/runtime/question.ts";
import { displayWidth } from "../src/tui/term/index.ts";

function request(): QuestionRequest {
	return {
		id: "q-1",
		toolCallId: "call-1",
		questions: [
			{
				header: "Database",
				question: "Which database should we use?",
				options: [
					{ label: "PostgreSQL", description: "Relational" },
					{ label: "SQLite", description: "Embedded" },
				],
				multiSelect: false,
			},
			{
				header: "Features",
				question: "Which features do you need?",
				options: [{ label: "Cache" }, { label: "Queue" }],
				multiSelect: true,
			},
		],
	};
}

function state(overrides: Partial<QuestionPromptState> = {}): QuestionPromptState {
	const req = request();
	return {
		id: req.id,
		request: req,
		index: 0,
		selection: 0,
		editing: false,
		drafts: req.questions.map(() => ({ selected: [], custom: "" })),
		...overrides,
	};
}

function plain(lines: readonly string[]): string {
	return lines.map((line) => stripVTControlCharacters(line)).join("\n");
}

describe("renderQuestionPanel", () => {
	it("标出题号、header、题干与所有选项及 Other 行", () => {
		const text = plain(renderQuestionPanel(80, state()));
		expect(text).toContain("Question 1/2 · Database");
		expect(text).toContain("Which database should we use?");
		expect(text).toContain("1. PostgreSQL");
		expect(text).toContain("Relational");
		expect(text).toContain("2. SQLite");
		expect(text).toContain("3. Other");
	});

	it("已勾选的选项显示 [x]，未勾选显示 [ ]，Other 有自定义文本时也算已答", () => {
		const prompt = state();
		prompt.drafts[0].selected.push("SQLite");
		prompt.drafts[0].custom = "DuckDB";
		const text = plain(renderQuestionPanel(80, prompt));
		expect(text).toContain("[ ] 1. PostgreSQL");
		expect(text).toContain("[x] 2. SQLite");
		expect(text).toContain("[x] 3. Other: DuckDB");
	});

	it("编辑 Other 时显示编辑光标与编辑提示", () => {
		const prompt = state({ selection: 2, editing: true });
		prompt.drafts[0].custom = "DuckDB";
		const text = plain(renderQuestionPanel(80, prompt));
		expect(text).toContain("Other: DuckDB▏");
		expect(text).toContain("Enter done");
	});

	it("最后一题没有作答时提示先选选项，有作答时才提示提交", () => {
		const empty = plain(renderQuestionPanel(80, state({ index: 1 })));
		expect(empty).toContain("Select an option first");
		expect(empty).not.toContain("Tab submit");

		const answered = state({ index: 1 });
		answered.drafts[1].selected.push("Cache");
		expect(plain(renderQuestionPanel(80, answered))).toContain("Tab submit");
	});

	it("长文本按终端宽度截断，不溢出面板", () => {
		const prompt = state();
		prompt.request = {
			...prompt.request,
			questions: [
				{
					header: "很长很长很长的标题",
					question: "这是一段特别长的中文问题".repeat(10),
					options: [{ label: "选项".repeat(40), description: "说明".repeat(40) }],
					multiSelect: false,
				},
			],
		};
		for (const line of renderQuestionPanel(24, prompt)) {
			expect(displayWidth(stripVTControlCharacters(line))).toBeLessThanOrEqual(24);
		}
	});
});

describe("buildQuestionAnswers", () => {
	it("只提交作答过的题，Other 文本同时写入 selected 占位与 custom", () => {
		const req = request();
		const drafts = [
			{ selected: ["PostgreSQL"], custom: "" },
			{ selected: ["Cache"], custom: "  Pub/Sub  " },
		];
		expect(buildQuestionAnswers(req, drafts)).toEqual([
			{ question: "Which database should we use?", selected: ["PostgreSQL"] },
			{
				question: "Which features do you need?",
				selected: ["Cache", OTHER_ANSWER_LABEL],
				custom: "Pub/Sub",
			},
		]);
	});

	it("未作答的题被跳过；全部未作答时返回空列表", () => {
		const req = request();
		expect(
			buildQuestionAnswers(req, [
				{ selected: [], custom: "   " },
				{ selected: [], custom: "" },
			]),
		).toEqual([]);
		expect(
			buildQuestionAnswers(req, [
				{ selected: ["SQLite"], custom: "" },
				{ selected: [], custom: "" },
			]),
		).toEqual([{ question: "Which database should we use?", selected: ["SQLite"] }]);
	});
});

describe("questionKey", () => {
	it("只识别精确的单键与方向键序列", () => {
		expect(questionKey("\x1b[A")).toBe("up");
		expect(questionKey("\x1b[B")).toBe("down");
		expect(questionKey("\x1b[C")).toBe("right");
		expect(questionKey("\x1b[D")).toBe("left");
		expect(questionKey("\t")).toBe("tab");
		expect(questionKey(" ")).toBe("space");
		expect(questionKey("\x7f")).toBe("backspace");
		expect(questionKey("abc")).toBeUndefined();
	});
});
