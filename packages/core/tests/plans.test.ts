import { mkdir, mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { Core } from "../src/core.ts";
import { latestPlanSubmission, planFileStem } from "../src/plans.ts";
import type { EventRecord } from "../src/events/schema.ts";

const roots: string[] = [];
const cores: Core[] = [];

afterEach(async () => {
	await Promise.all(cores.splice(0).map((core) => core.dispose()));
	await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

async function fixture(): Promise<{ core: Core; projectRoot: string }> {
	const root = await mkdtemp(join(tmpdir(), "moros-plans-"));
	roots.push(root);
	const homeDir = join(root, "home");
	const projectRoot = join(root, "project");
	await mkdir(homeDir);
	await mkdir(projectRoot);
	const core = new Core({ homeDir });
	cores.push(core);
	return { core, projectRoot };
}

async function submitPlan(
	session: Awaited<ReturnType<Core["createSession"]>>,
	plan: string,
	toolCallId: string,
): Promise<EventRecord> {
	return session.events.append({
		type: "tool.call",
		corr: toolCallId,
		payload: { tool: "plan", args: { plan }, toolCallId },
	});
}

describe("计划文档", () => {
	it("批准时把最新计划写成 Markdown，追加 plan.approved 并退出计划模式", async () => {
		const { core, projectRoot } = await fixture();
		const session = await core.createSession(projectRoot);
		core.setSessionPlan(session, true);
		await submitPlan(session, "# Test Plan\n\n1. Do it", "call-plan-1");

		const result = await core.approvePlan(session);
		expect(result.path).toBe(".moros/plans/test-plan-2.md");
		expect(result.prompt).toContain("Implement this plan");
		expect(result.prompt).toContain(result.path);
		expect(await readFile(join(projectRoot, result.path), "utf8")).toBe("# Test Plan\n\n1. Do it\n");

		expect(core.isSessionPlan(session)).toBe(false);
		expect(core.planSinceSeq(session)).toBeUndefined();
		const events = await session.events.read();
		expect(events.some((event) => event.type === "plan.approved" && event.payload.path === result.path)).toBe(true);
	});

	it("只认进入计划模式之后提交的计划，旧计划不参与批准", async () => {
		const { core, projectRoot } = await fixture();
		const session = await core.createSession(projectRoot);
		await submitPlan(session, "# Old Plan\n\nold", "call-old");
		core.setSessionPlan(session, true);
		await submitPlan(session, "# New Plan\n\nnew", "call-new");

		const result = await core.approvePlan(session);
		expect(result.path).toBe(".moros/plans/new-plan-3.md");
		expect(await readFile(join(projectRoot, result.path), "utf8")).toBe("# New Plan\n\nnew\n");
	});

	it("没有计划模式或计划模式激活后没有提交时拒绝批准", async () => {
		const { core, projectRoot } = await fixture();
		const session = await core.createSession(projectRoot);
		await expect(core.approvePlan(session)).rejects.toThrow(/No plan/);

		core.setSessionPlan(session, true);
		await expect(core.approvePlan(session)).rejects.toThrow(/submitted/);
	});

	it("latestPlanSubmission 跳过 sinceSeq 之前的历史计划", () => {
		const events: EventRecord[] = [
			{
				seq: 2,
				ts: "2026-12-12T00:00:00.000Z",
				type: "tool.call",
				payload: { tool: "plan", args: { plan: "# Old" }, toolCallId: "old" },
			},
			{
				seq: 4,
				ts: "2026-12-12T00:00:01.000Z",
				type: "tool.call",
				payload: { tool: "plan", args: { plan: "# New" }, toolCallId: "new" },
			},
		];
		expect(latestPlanSubmission(events, 3)).toMatchObject({ text: "# New", toolCallId: "new", seq: 4 });
		expect(latestPlanSubmission(events, 4)).toBeUndefined();
	});

	it("中文标题派生不出 ASCII 时退回 plan-<seq>", () => {
		expect(planFileStem("# 统一三卡样式\n\n步骤", 7)).toBe("plan-7");
		expect(planFileStem("# Unify Cards\n\n步骤", 7)).toBe("unify-cards-7");
	});
});
