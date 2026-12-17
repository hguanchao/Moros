import { randomUUID } from "node:crypto";

import { z } from "zod";

import type { NewEvent } from "./events/schema.ts";
import type { ToolDefinition } from "./harness/types.ts";

const CREATE_SCHEMA = z.object({
	name: z.string().min(1).max(80),
	roles: z.array(z.string().min(1).max(80)).min(1).max(8),
});
const ASSIGN_SCHEMA = z.object({
	teamId: z.string().uuid(),
	role: z.string().min(1).max(80),
	brief: z.string().min(1).max(20_000),
});
const MESSAGE_SCHEMA = z.object({
	teamId: z.string().uuid(),
	from: z.string().min(1).max(80),
	to: z.string().min(1).max(80),
	text: z.string().min(1).max(8_000),
});
const TEAM_ID_SCHEMA = z.object({ teamId: z.string().uuid() });
const STATUS_SCHEMA = TEAM_ID_SCHEMA.extend({ as: z.string().min(1).max(80).optional() });

interface TeamMember {
	readonly role: string;
	taskId?: string;
	status: "idle" | "running" | "done" | "error";
}

interface TeamTask {
	readonly id: string;
	readonly role: string;
	readonly brief: string;
	status: "running" | "done" | "error";
}

interface TeamMessage {
	readonly id: string;
	readonly from: string;
	readonly to: string;
	readonly text: string;
	readonly ts: string;
}

interface Team {
	readonly id: string;
	readonly name: string;
	readonly roles: readonly string[];
	readonly members: Map<string, TeamMember>;
	readonly tasks: Map<string, TeamTask>;
	readonly messages: TeamMessage[];
	destroyed: boolean;
}

export interface TeamManagerOptions {
	readonly startSubagent: (
		brief: string,
		options: { readonly teamId: string; readonly role: string; readonly sessionId: string },
	) => Promise<string>;
	readonly stopSubagent: (sessionId: string, taskId: string) => Promise<void>;
	readonly appendEvent: (sessionId: string, event: NewEvent) => Promise<void>;
	readonly now?: () => Date;
}

export class TeamManager {
	readonly #teams = new Map<string, Team>();
	readonly #options: TeamManagerOptions;

	constructor(options: TeamManagerOptions) {
		this.#options = options;
	}

	async create(name: string, roles: readonly string[], sessionId: string): Promise<string> {
		const id = randomUUID();
		const uniqueRoles = [...new Set(roles)];
		const team: Team = {
			id,
			name,
			roles: uniqueRoles,
			members: new Map(uniqueRoles.map((role) => [role, { role, status: "idle" }])),
			tasks: new Map(),
			messages: [],
			destroyed: false,
		};
		this.#teams.set(id, team);
		await this.#options.appendEvent(sessionId, {
			type: "team.created",
			payload: { teamId: id, name, roles: [...uniqueRoles] },
		});
		return id;
	}

	async assign(teamId: string, role: string, brief: string, sessionId: string): Promise<string> {
		const team = this.#require(teamId);
		const member = team.members.get(role);
		if (!member) throw new Error(`Unknown team role: ${role}`);
		if (member.taskId && member.status === "running") throw new Error(`Role ${role} already has a running task`);
		const taskId = await this.#options.startSubagent(brief, { teamId, role, sessionId });
		member.taskId = taskId;
		member.status = "running";
		team.tasks.set(taskId, { id: taskId, role, brief, status: "running" });
		await this.#options.appendEvent(sessionId, {
			type: "team.assigned",
			payload: { teamId, taskId, role, brief },
		});
		return taskId;
	}

	async message(teamId: string, from: string, to: string, text: string, sessionId: string): Promise<string> {
		const team = this.#require(teamId);
		const id = randomUUID();
		const ts = (this.#options.now?.() ?? new Date()).toISOString();
		team.messages.push({ id, from, to, text, ts });
		await this.#options.appendEvent(sessionId, {
			type: "team.message",
			payload: { teamId, messageId: id, from, to, text },
		});
		return id;
	}

	status(teamId: string, as?: string): Record<string, unknown> {
		const team = this.#require(teamId);
		return {
			teamId: team.id,
			name: team.name,
			roles: team.roles,
			destroyed: team.destroyed,
			members: [...team.members.values()].map((member) => ({ ...member })),
			tasks: [...team.tasks.values()].map((task) => ({ ...task })),
			messages: team.messages.filter((message) => as === undefined || message.to === as || message.from === as),
		};
	}

	async finish(teamId: string, sessionId: string, ok: boolean, summary: string): Promise<void> {
		const team = this.#require(teamId);
		team.destroyed = true;
		await this.#options.appendEvent(sessionId, {
			type: "team.finished",
			payload: { teamId, ok, summary },
		});
	}

	async destroy(teamId: string, sessionId: string): Promise<void> {
		const team = this.#require(teamId);
		for (const member of team.members.values()) {
			if (member.taskId && member.status === "running") {
				await this.#options.stopSubagent(sessionId, member.taskId).catch(() => undefined);
			}
		}
		await this.finish(teamId, sessionId, false, "Team stopped");
		this.#teams.delete(teamId);
	}

	list(): readonly { teamId: string; name: string; roles: readonly string[] }[] {
		return [...this.#teams.values()].map((team) => ({ teamId: team.id, name: team.name, roles: team.roles }));
	}

	updateTask(teamId: string, taskId: string, status: "done" | "error"): void {
		const team = this.#teams.get(teamId);
		if (!team) return;
		const task = team.tasks.get(taskId);
		if (task) task.status = status;
		const member = [...team.members.values()].find((entry) => entry.taskId === taskId);
		if (member) member.status = status;
	}

	#require(teamId: string): Team {
		const team = this.#teams.get(teamId);
		if (!team) throw new Error(`Unknown team: ${teamId}`);
		return team;
	}
}

export function createTeamTools(options: {
	readonly manager: TeamManager;
	readonly memberOnly?: boolean;
}): readonly ToolDefinition[] {
	const { manager, memberOnly } = options;
	const common: ToolDefinition[] = [
		{
			name: "team_message",
			description: "Send a message to another role in the current agent team. Messages are visible via team_status.",
			schema: MESSAGE_SCHEMA,
			resource: "read",
			execute: async (args, context) => {
				const { teamId, from, to, text } = MESSAGE_SCHEMA.parse(args);
				const id = await manager.message(teamId, from, to, text, context.sessionId);
				return { content: `Team message ${id} sent.` };
			},
		},
		{
			name: "team_status",
			description: "Read the current team roster, assigned tasks, and messages addressed to this role.",
			schema: STATUS_SCHEMA,
			resource: "read",
			execute: async (args) => {
				const { teamId, as } = STATUS_SCHEMA.parse(args);
				return { content: JSON.stringify(manager.status(teamId, as), null, 2) };
			},
		},
	];
	if (memberOnly) return common;
	return [
		{
			name: "team_create",
			description: "Create an agent team with named roles, then assign parallel work with team_assign.",
			schema: CREATE_SCHEMA,
			resource: "read",
			execute: async (args, context) => {
				const { name, roles } = CREATE_SCHEMA.parse(args);
				const id = await manager.create(name, roles, context.sessionId);
				return { content: `Team ${id} created with roles: ${[...new Set(roles)].join(", ")}.` };
			},
		},
		{
			name: "team_assign",
			description: "Assign a self-contained brief to one role in a team; the member runs as a background subagent.",
			schema: ASSIGN_SCHEMA,
			resource: "read",
			execute: async (args, context) => {
				const { teamId, role, brief } = ASSIGN_SCHEMA.parse(args);
				const taskId = await manager.assign(teamId, role, brief, context.sessionId);
				return { content: `Team task ${taskId} assigned to ${role}.` };
			},
		},
		...common,
		{
			name: "team_destroy",
			description: "Stop all running team members and close the team.",
			schema: TEAM_ID_SCHEMA,
			resource: "read",
			execute: async (args, context) => {
				const { teamId } = TEAM_ID_SCHEMA.parse(args);
				await manager.destroy(teamId, context.sessionId);
				return { content: `Team ${teamId} stopped.` };
			},
		},
	];
}
