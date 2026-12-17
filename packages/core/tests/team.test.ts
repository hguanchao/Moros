import { randomUUID } from "node:crypto";

import { describe, expect, it, vi } from "vitest";

import type { NewEvent } from "../src/events/schema.ts";
import { createTeamTools, TeamManager } from "../src/teams.ts";

describe("Agent Teams", () => {
	it("创建团队、并行角色、消息板和销毁形成闭环", async () => {
		const events: NewEvent[] = [];
		const stop = vi.fn(async () => undefined);
		const manager = new TeamManager({
			startSubagent: vi.fn(async () => randomUUID()),
			stopSubagent: stop,
			appendEvent: async (_sessionId, event) => {
				events.push(event);
			},
		});
		const tools = createTeamTools({ manager });
		expect(tools.map((tool) => tool.name)).toEqual([
			"team_create",
			"team_assign",
			"team_message",
			"team_status",
			"team_destroy",
		]);

		const created = tools[0]!;
		const teamId = (
			await created.execute({ name: "review", roles: ["reader", "critic"] }, {
				sessionId: "session-1",
				projectRoot: process.cwd(),
				policy: { id: "creator" },
			} as never)
		).content.match(/[0-9a-f-]{36}/)![0];

		const assign = tools[1]!;
		const taskId = (
			await assign.execute({ teamId, role: "reader", brief: "read docs" }, {
				sessionId: "session-1",
				projectRoot: process.cwd(),
				policy: { id: "creator" },
			} as never)
		).content.match(/[0-9a-f-]{36}/)![0];
		manager.updateTask(teamId, taskId, "done");

		await manager.message(teamId, "reader", "critic", "API is in src/api.ts", "session-1");
		const status = manager.status(teamId, "critic") as { messages: readonly { text: string }[] };
		expect(status.messages.map((message) => message.text)).toEqual(["API is in src/api.ts"]);

		await manager.destroy(teamId, "session-1");
		expect(stop).not.toHaveBeenCalled();
		expect(events.map((event) => event.type)).toEqual([
			"team.created",
			"team.assigned",
			"team.message",
			"team.finished",
		]);
		expect(() => manager.status(teamId)).toThrow("Unknown team");
	});
});
