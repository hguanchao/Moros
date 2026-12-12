import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "../src/core.ts";
import {
	allocateSpecSlug,
	assertSpecSlug,
	inferSpecProgress,
	latestSpecSubmission,
	nextSpecStage,
	specImplementationPrompt,
	specSlugFromGoal,
	specStagePrompt,
} from "../src/specs.ts";
import type { EventRecord } from "../src/events/schema.ts";

const roots: string[] = [];
const cores: Core[] = [];

afterEach(async () => {
	await Promise.all(cores.splice(0).map((core) => core.dispose()));
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function fixture(fetchImpl?: typeof fetch): Promise<{ core: Core; homeDir: string; projectRoot: string }> {
	const root = await mkdtemp(join(tmpdir(), "moros-specs-"));
	roots.push(root);
	const homeDir = join(root, "home");
	const projectRoot = join(root, "project");
	await mkdir(homeDir);
	await mkdir(projectRoot);
	const core = new Core({ homeDir, ...(fetchImpl === undefined ? {} : { fetch: fetchImpl }) });
	cores.push(core);
	return { core, homeDir, projectRoot };
}

function sse(delta: Record<string, unknown>, finishReason = "stop"): Response {
	const events = [{ choices: [{ delta }] }, { choices: [{ delta: {}, finish_reason: finishReason }] }];
	return new Response(`${events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join("")}data: [DONE]\n\n`, {
		headers: { "content-type": "text/event-stream" },
	});
}

function specToolCall(id: string, stage: string, content: string): Record<string, unknown> {
	return {
		tool_calls: [{ index: 0, id, function: { name: "spec", arguments: JSON.stringify({ stage, content }) } }],
	};
}

/** 写入测试用的供应商与模型配置；approval=yolo 表示只读闸门之外的写动作不经审批。 */
async function writeProviderFixture(homeDir: string): Promise<void> {
	const configDir = join(homeDir, ".moros");
	await mkdir(configDir, { recursive: true });
	await writeFile(
		join(configDir, "config.toml"),
		[
			'provider = "fake"',
			'model = "primary"',
			'approval = "yolo"',
			'proxy_mode = "direct"',
			"[retry]",
			"max_retries = 0",
			"[compaction]",
			"compact_at = 0",
			"keep_recent = 0",
		].join("\n"),
	);
	await writeFile(
		join(configDir, "providers.json"),
		JSON.stringify({
			providers: {
				fake: {
					api: "chat-completions",
					baseUrl: "https://fake.test/v1",
					apiKey: "test",
					models: [{ id: "primary", maxTokens: 1_000, contextWindow: 8_000, reasoning: false, input: ["text"] }],
				},
			},
		}),
	);
}

describe("规格目录名与阶段推断", () => {
	it("从目标派生目录名：剥非法字符、空白收连字符、超长截断", () => {
		expect(specSlugFromGoal("Fix the login flow: v2?")).toBe("Fix-the-login-flow-v2");
		expect(specSlugFromGoal("  登录 流程 重构  ")).toBe("登录-流程-重构");
		expect(specSlugFromGoal("***")).toBe("");
		expect(specSlugFromGoal("a".repeat(60))).toHaveLength(40);
	});

	it("同名规格自动追加序号", async () => {
		const { projectRoot } = await fixture();
		await mkdir(join(projectRoot, ".moros", "specs", "demo"), { recursive: true });
		await mkdir(join(projectRoot, ".moros", "specs", "demo-2"), { recursive: true });

		expect(await allocateSpecSlug(projectRoot, "demo")).toBe("demo-3");
		expect(await allocateSpecSlug(projectRoot, "新名字")).toBe("新名字");
	});

	it("外部传入的 slug 拒绝路径成分与控制字符", () => {
		expect(assertSpecSlug(" 正常-名字 ")).toBe("正常-名字");
		expect(() => assertSpecSlug("")).toThrow();
		expect(() => assertSpecSlug("..")).toThrow();
		expect(() => assertSpecSlug("a/b")).toThrow();
		expect(() => assertSpecSlug("a\\b")).toThrow();
	});

	it("按文档存在性推断阶段：三份齐备即待实现", async () => {
		const { projectRoot } = await fixture();
		const directory = join(projectRoot, ".moros", "specs", "demo");
		await mkdir(directory, { recursive: true });

		expect(await inferSpecProgress(projectRoot, "demo")).toBe("requirements");
		await writeFile(join(directory, "requirements.md"), "# R");
		expect(await inferSpecProgress(projectRoot, "demo")).toBe("design");
		await writeFile(join(directory, "design.md"), "# D");
		expect(await inferSpecProgress(projectRoot, "demo")).toBe("tasks");
		await writeFile(join(directory, "tasks.md"), "# T");
		expect(await inferSpecProgress(projectRoot, "demo")).toBe("implementation");
	});

	it("nextSpecStage 在 tasks 后收口", () => {
		expect(nextSpecStage("requirements")).toBe("design");
		expect(nextSpecStage("design")).toBe("tasks");
		expect(nextSpecStage("tasks")).toBeUndefined();
	});
});

describe("提交检索与提示文本", () => {
	const callEvent = (seq: number, tool: string, args: unknown): EventRecord =>
		({
			seq,
			ts: "2026-12-10T00:00:00+08:00",
			type: "tool.call",
			payload: { tool, args, toolCallId: `c${seq}` },
		}) as EventRecord;

	it("取指定阶段最后一次提交；忽略其它阶段与其它工具", () => {
		const events = [
			callEvent(1, "spec", { stage: "requirements", content: "first" }),
			callEvent(2, "plan", { plan: "x" }),
			callEvent(3, "spec", { stage: "design", content: "d" }),
			callEvent(4, "spec", { stage: "requirements", content: "second" }),
			callEvent(5, "spec", { stage: "requirements" }),
		];

		expect(latestSpecSubmission(events, "requirements")).toBe("second");
		expect(latestSpecSubmission(events, "design")).toBe("d");
		expect(latestSpecSubmission(events, "tasks")).toBeUndefined();
	});

	it("阶段与实现指令引用规格目录与阶段文档", () => {
		const design = specStagePrompt("demo", "design");
		expect(design).toContain(".moros/specs/demo/requirements.md");
		expect(design).toContain('stage "design"');
		const implementation = specImplementationPrompt("demo");
		expect(implementation).toContain(".moros/specs/demo/");
		expect(implementation).toContain("tasks.md");
	});
});

describe("spec 工作流（Core 集成）", () => {
	it("startSpec 后注入 spec 工具与提示词段；write 被只读闸门拒绝；提交进入事件流", async () => {
		const requests: Array<Record<string, unknown>> = [];
		let calls = 0;
		const { core, homeDir, projectRoot } = await fixture(async (_url, init) => {
			requests.push(JSON.parse(String(init?.body)) as Record<string, unknown>);
			calls += 1;
			if (calls === 1)
				return sse(
					{
						tool_calls: [
							{
								index: 0,
								id: "write-1",
								function: { name: "write", arguments: JSON.stringify({ path: "x.txt", content: "x" }) },
							},
						],
					},
					"tool_calls",
				);
			if (calls === 2) return sse(specToolCall("spec-1", "requirements", "# Requirements\n- r1"), "tool_calls");
			return sse({ content: "submitted" });
		});
		await writeProviderFixture(homeDir);
		const session = await core.createSession(projectRoot);
		await core.startSpec(session, "登录流程重构");
		expect(core.getActiveSpec(session)).toMatchObject({ stage: "requirements" });

		await core.runSession(session, "登录流程重构");

		const firstRequest = requests[0]!;
		const messages = firstRequest["messages"] as Array<{ role: string; content: unknown }>;
		const system = String(messages.find((message) => message.role === "system")?.content);
		expect(system).toContain("## Spec mode");
		expect(system).toContain("current stage: requirements");
		expect(system).toContain(".moros/specs/登录流程重构/");
		const toolNames = (firstRequest["tools"] as Array<{ function: { name: string } }>).map(
			(tool) => tool.function.name,
		);
		expect(toolNames).toContain("spec");
		expect(toolNames).not.toContain("plan");

		const events = await session.events.read();
		const writeResult = events.find((event) => event.type === "tool.result" && event.payload.tool === "write");
		expect(writeResult).toMatchObject({ type: "tool.result", payload: { isError: true } });
		await expect(readFile(join(projectRoot, "x.txt"))).rejects.toMatchObject({ code: "ENOENT" });
		expect(events.some((event) => event.type === "tool.call" && event.payload.tool === "spec")).toBe(true);
	});

	it("approveSpecStage 从事件流落盘并推进；该阶段无提交时拒绝", async () => {
		let calls = 0;
		const { core, homeDir, projectRoot } = await fixture(async () => {
			calls += 1;
			return calls === 1
				? sse(specToolCall("spec-1", "requirements", "# Requirements\n- r1"), "tool_calls")
				: sse({ content: "ok" });
		});
		await writeProviderFixture(homeDir);
		const session = await core.createSession(projectRoot);
		const { slug } = await core.startSpec(session, "登录流程重构");
		await core.runSession(session, "登录流程重构");

		const approval = await core.approveSpecStage(session);
		expect(approval).toMatchObject({ slug, nextStage: "design" });
		const saved = await readFile(join(projectRoot, ".moros", "specs", slug, "requirements.md"), "utf8");
		expect(saved).toBe("# Requirements\n- r1\n");
		expect(core.getActiveSpec(session)).toEqual({ slug, stage: "design" });

		await expect(core.approveSpecStage(session)).rejects.toThrow(/submitted/);
	});

	it("三段推进：逐段批准后进入实现并关闭叠加层，实现回合不再注入 spec 工具", async () => {
		const requests: Array<Record<string, unknown>> = [];
		let calls = 0;
		const script: Array<Record<string, unknown> | "text"> = [
			specToolCall("s1", "requirements", "# R"),
			"text",
			specToolCall("s2", "design", "# D"),
			"text",
			specToolCall("s3", "tasks", "# T"),
			"text",
			"text",
		];
		const { core, homeDir, projectRoot } = await fixture(async (_url, init) => {
			requests.push(JSON.parse(String(init?.body)) as Record<string, unknown>);
			const step = script[calls];
			calls += 1;
			return step === undefined || step === "text" ? sse({ content: "ok" }) : sse(step, "tool_calls");
		});
		await writeProviderFixture(homeDir);
		const session = await core.createSession(projectRoot);
		const { slug } = await core.startSpec(session, "三段推进");
		await core.runSession(session, "三段推进");

		const first = await core.approveSpecStage(session);
		expect(first.nextStage).toBe("design");
		await core.runSession(session, first.prompt);
		const second = await core.approveSpecStage(session);
		expect(second.nextStage).toBe("tasks");
		await core.runSession(session, second.prompt);
		const third = await core.approveSpecStage(session);
		expect(third.nextStage).toBe("implementation");
		expect(third.prompt).toContain("implement the spec");
		expect(core.getActiveSpec(session)).toBeUndefined();

		for (const file of ["requirements.md", "design.md", "tasks.md"]) {
			const content = await readFile(join(projectRoot, ".moros", "specs", slug, file), "utf8");
			expect(content.trim().length).toBeGreaterThan(0);
		}

		await core.runSession(session, third.prompt);
		const implementationTools = (requests[requests.length - 1]!["tools"] as Array<{ function: { name: string } }>).map(
			(tool) => tool.function.name,
		);
		expect(implementationTools).not.toContain("spec");
	});

	it("resumeSpec 从磁盘推断阶段；全部就绪时返回实现指令且不激活叠加层", async () => {
		const { core, projectRoot } = await fixture();
		const session = await core.createSession(projectRoot);
		const directory = join(projectRoot, ".moros", "specs", "demo");
		await mkdir(directory, { recursive: true });
		await writeFile(join(directory, "requirements.md"), "# R");

		const resumed = await core.resumeSpec(session, "demo");
		expect(resumed.stage).toBe("design");
		expect(resumed.prompt).toContain("requirements.md");
		expect(core.getActiveSpec(session)).toEqual({ slug: "demo", stage: "design" });

		expect(core.leaveSpec(session)).toBe(true);
		expect(core.getActiveSpec(session)).toBeUndefined();
		await expect(core.resumeSpec(session, "missing")).rejects.toThrow("Unknown spec: missing");

		await writeFile(join(directory, "design.md"), "# D");
		await writeFile(join(directory, "tasks.md"), "# T");
		const done = await core.resumeSpec(session, "demo");
		expect(done.stage).toBe("implementation");
		expect(done.prompt).toContain("implement the spec");
		expect(core.getActiveSpec(session)).toBeUndefined();
	});

	it("计划模式与 spec 互斥", async () => {
		const { core, projectRoot } = await fixture();
		const session = await core.createSession(projectRoot);
		await core.startSpec(session, "demo");
		expect(() => core.setSessionPlan(session, true)).toThrow(/spec/);

		core.leaveSpec(session);
		core.setSessionPlan(session, true);
		await expect(core.startSpec(session, "demo")).rejects.toThrow(/plan mode/);
	});

	it("goal 为空或重复开始被拒绝", async () => {
		const { core, projectRoot } = await fixture();
		const session = await core.createSession(projectRoot);
		await expect(core.startSpec(session, "   ")).rejects.toThrow(/goal/i);
		await core.startSpec(session, "demo");
		await expect(core.startSpec(session, "demo")).rejects.toThrow(/already in progress/);
	});
});
