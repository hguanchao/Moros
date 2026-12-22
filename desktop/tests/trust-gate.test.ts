import { describe, expect, it } from "vitest";

import type { WorkspaceTrustView } from "../src/shared/contract.ts";
import { needsWorkspaceTrust } from "../src/utils/trust.ts";

function trust(patch: Partial<WorkspaceTrustView>): WorkspaceTrustView {
	return { required: true, decision: null, files: [], skillDirectories: [], ...patch };
}

describe("工作区信任门", () => {
	it("带项目层资源且未决策时，打开/添加项目即需要询问", () => {
		expect(needsWorkspaceTrust(trust({}))).toBe(true);
	});

	it("已信任或已拒绝后不再询问", () => {
		expect(needsWorkspaceTrust(trust({ decision: true }))).toBe(false);
		expect(needsWorkspaceTrust(trust({ decision: false }))).toBe(false);
	});

	it("没有项目配置、项目技能或 AGENTS.md 的项目不询问", () => {
		expect(needsWorkspaceTrust(trust({ required: false }))).toBe(false);
		expect(needsWorkspaceTrust(undefined)).toBe(false);
	});
});
