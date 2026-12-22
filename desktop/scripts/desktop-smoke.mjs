/*
 * Local desktop smoke tests: temporary home/project and loopback Chat Completions mock.
 * Run after `pnpm desktop:build`; screenshots and all test data stay under temp directories.
 */
import { access, mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

import { Core } from "@moros/core";
import { _electron as electron } from "playwright-core";

const root = resolve(import.meta.dirname, "..");
const temp = await mkdtemp(join(tmpdir(), "moros-desktop-smoke-"));
const home = join(temp, "home");
const userData = join(temp, "userData");
const project = join(temp, "project");
const archiveProject = join(temp, "archive-two");
const shots = join(temp, "shots");
await mkdir(join(home, ".moros"), { recursive: true });
await mkdir(userData, { recursive: true });
await mkdir(project, { recursive: true });
await mkdir(archiveProject, { recursive: true });
await mkdir(shots, { recursive: true });
await writeFile(join(project, "README.md"), "# Smoke project\n\nHello from the desktop smoke test.\n", "utf8");
await writeFile(join(project, "AGENTS.md"), "# Smoke instructions\n\nKeep responses short.\n", "utf8");

const WRITE_PATH = "notes/hello.txt";
const WRITE_CONTENT = "created by the desktop smoke test\n";
const INSTRUCTION_PROBE_TEXT = "Verify Smoke instruction propagation";
const SAVED_INSTRUCTION_MARKER = "Smoke instruction applied to the next model turn.";
const TARGET_ARCHIVE_TITLE = "Smoke archive 00 title target";
const RECOVERED_ARCHIVE_TITLE = "Smoke archive 54 recover target";
const DELETED_ARCHIVE_TITLE = "Smoke archive 06 delete target";
const ARCHIVED_SESSION_COUNT = 55;
const ARCHIVED_SECOND_PROJECT_COUNT = Math.floor(ARCHIVED_SESSION_COUNT / 2);
const ARCHIVE_PAGE_SIZE = 50;
const archiveSessionIds = new Map();
let resolveInstructionProbeRequest;
let instructionProbePayload;
const instructionProbeRequest = new Promise((resolveRequest) => {
	resolveInstructionProbeRequest = resolveRequest;
});
const shellTool = process.platform === "win32" ? "powershell" : "bash";
const shellCommand =
	process.platform === "win32"
		? "New-Item -ItemType Directory -Force notes | Out-Null; Set-Content -Path notes/shell.txt -Value 'shell wrote this' -NoNewline"
		: "mkdir -p notes && printf 'shell wrote this' > notes/shell.txt";

const server = createServer((request, response) => {
	let body = "";
	request.on("data", (chunk) => {
		body += chunk;
	});
	request.on("end", () => {
		if (!request.url?.endsWith("/chat/completions")) {
			response.writeHead(404).end("not found");
			return;
		}
		let payload;
		try {
			payload = JSON.parse(body);
		} catch {
			response.writeHead(400).end("bad json");
			return;
		}
		const messages = Array.isArray(payload.messages) ? payload.messages : [];
		const hasToolResult = messages.some((message) => message.role === "tool");
		const toolNames = (Array.isArray(payload.tools) ? payload.tools : []).map(
			(tool) => tool?.function?.name ?? tool?.name,
		);
		const lastUser = [...messages].reverse().find((message) => message.role === "user");
		const lastUserText =
			typeof lastUser?.content === "string" ? lastUser.content : JSON.stringify(lastUser?.content ?? "");
		if (request.method === "POST" && lastUserText === INSTRUCTION_PROBE_TEXT) {
			instructionProbePayload = payload;
			resolveInstructionProbeRequest(payload);
		}
		const planTool = messages.some(
			(message) => message.role === "tool" && String(message.tool_call_id).startsWith("call_smoke_plan"),
		);
		const mode =
			lastUserText === INSTRUCTION_PROBE_TEXT
				? "instruction-probe"
				: lastUserText.startsWith("Implement this plan:")
					? "implemented"
					: planTool
						? "plan-done"
						: toolNames.includes("plan") && lastUserText.includes("请提交计划")
							? "plan"
							: hasToolResult
								? "final"
								: "tool";
		process.stdout.write(`[mock] ${request.method} ${request.url} ${mode}\n`);
		response.writeHead(200, {
			"content-type": "text/event-stream",
			"cache-control": "no-cache",
			connection: "keep-alive",
		});
		const stop = (text) => [
			{ choices: [{ index: 0, delta: { role: "assistant", content: text } }] },
			{
				choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
				usage: { prompt_tokens: 40, completion_tokens: 12, total_tokens: 52 },
			},
		];
		const toolCall = (toolCalls) => [
			{
				choices: [
					{
						index: 0,
						delta: { role: "assistant", tool_calls: toolCalls },
					},
				],
			},
			{ choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] },
		];
		const chunks =
			mode === "instruction-probe"
				? stop("用户级说明已到达模型请求。")
				: mode === "plan-done"
					? stop("计划已提交，请批准。")
					: mode === "implemented"
						? stop("计划已实施。")
						: mode === "plan"
							? toolCall([
									{
										index: 0,
										id: "call_smoke_plan",
										type: "function",
										function: {
											name: "plan",
											arguments: JSON.stringify({
												plan: "# 计划\n\n1. 阅读当前说明文件\n2. 创建 notes/plan.txt\n3. 汇报结果",
											}),
										},
									},
								])
							: mode === "final"
								? stop("文件已写入，请在变更页查看 Diff。")
								: toolCall([
										{
											index: 0,
											id: "call_smoke_write",
											type: "function",
											function: {
												name: "write",
												arguments: JSON.stringify({ path: WRITE_PATH, content: WRITE_CONTENT }),
											},
										},
										{
											index: 1,
											id: "call_smoke_shell",
											type: "function",
											function: {
												name: shellTool,
												arguments: JSON.stringify({ command: shellCommand }),
											},
										},
									]);
		for (const chunk of chunks) response.write(`data: ${JSON.stringify(chunk)}\n\n`);
		response.write("data: [DONE]\n\n");
		response.end();
	});
});

await new Promise((resolveListen) => server.listen(0, "127.0.0.1", resolveListen));
const address = server.address();
if (address === null || typeof address === "string") throw new Error("mock server failed to bind");
const baseUrl = `http://127.0.0.1:${address.port}/v1`;

async function seedArchivedSessions() {
	let clockTick = 0;
	const core = new Core({ homeDir: home, now: () => new Date(Date.now() + clockTick++) });
	try {
		for (let index = 0; index < ARCHIVED_SESSION_COUNT; index += 1) {
			const projectRoot = index % 2 === 0 ? project : archiveProject;
			const title =
				index === 0
					? TARGET_ARCHIVE_TITLE
					: index === 6
						? DELETED_ARCHIVE_TITLE
						: index === 54
							? RECOVERED_ARCHIVE_TITLE
							: `Smoke archive ${String(index).padStart(2, "0")}`;
			const session = await core.createSession(projectRoot, { title });
			archiveSessionIds.set(title, session.meta.id);
			await session.append({ type: "user.input", payload: { text: title } });
			await core.archiveSession(session, true);
		}
	} finally {
		await core.dispose();
	}
}

await seedArchivedSessions();
await writeFile(
	join(home, ".moros", "config.toml"),
	`provider = "mock"\nmodel = "mock-model"\napproval = "ask"\n\n[limits]\nmaxTurns = 8\n\n[ui]\nlanguage = "zh-CN"\n`,
	"utf8",
);
await writeFile(
	join(home, ".moros", "providers.json"),
	JSON.stringify(
		{
			providers: {
				mock: {
					api: "chat-completions",
					baseUrl,
					apiKey: "",
					models: [
						{
							id: "mock-model",
							name: "Mock Model",
							maxTokens: 1024,
							contextWindow: 8192,
							reasoning: false,
							input: ["text", "image", "video", "pdf"],
						},
					],
				},
			},
		},
		null,
		2,
	),
	"utf8",
);

const packaged = process.env.MOROS_SMOKE_EXE;
const app = await electron.launch({
	executablePath: packaged === undefined ? join(root, "node_modules", "electron", "dist", "electron.exe") : packaged,
	args: packaged === undefined ? [root] : [],
	cwd: root,
	env: {
		...process.env,
		MOROS_HOME: home,
		MOROS_DESKTOP_USER_DATA: userData,
		MOROS_DESKTOP_PROJECT: project,
	},
	timeout: 30_000,
});

const errors = [];
try {
	const page = await app.firstWindow({ timeout: 20_000 });
	page.on("console", (message) => {
		if (message.type() === "error" || message.type() === "warning") {
			process.stdout.write(`[renderer:${message.type()}] ${message.text()}\n`);
		}
	});
	page.on("pageerror", (error) => {
		errors.push(error.message);
		process.stdout.write(`[pageerror] ${error.stack ?? error.message}\n`);
	});

	await page.waitForSelector(".composer .composer-input", { timeout: 20_000 });
	const initialWorkspace = await page.evaluate(async () => {
		const result = await window.moros.appState();
		if (!result.ok) throw new Error(`appState failed: ${result.error.message}`);
		return result.value;
	});
	if (initialWorkspace.project?.target.kind !== "project") {
		throw new Error("desktop did not open the isolated smoke project");
	}
	const typography = await page.evaluate(() => {
		const host = document.createElement("div");
		host.style.cssText = "position:fixed;left:-9999px;top:0;visibility:hidden";
		host.innerHTML =
			"<h1>x</h1><h2>x</h2><h3>x</h3><h4>x</h4><h5>x</h5><h6>x</h6><p>x</p><small>x</small><code>x</code><pre>x</pre>";
		document.body.append(host);
		const read = (element) => {
			const style = getComputedStyle(element);
			return { size: Number.parseFloat(style.fontSize), family: style.fontFamily, weight: style.fontWeight };
		};
		const entries = [...host.querySelectorAll("h1,h2,h3,h4,h5,h6,p,small,code,pre")].map((element) => [
			element.tagName.toLowerCase(),
			read(element),
		]);
		host.remove();
		return { entries, body: read(document.body) };
	});
	const fonts = Object.fromEntries(typography.entries);
	const expected = { h1: 24, h2: 20, h3: 18, h4: 17, h5: 16, h6: 15, p: 14, small: 13 };
	for (const [tag, size] of Object.entries(expected)) {
		if (fonts[tag]?.size !== size) throw new Error(`typography ${tag}: expected ${size}px, got ${fonts[tag]?.size}`);
	}
	const levels = ["h1", "h2", "h3", "h4", "h5", "h6", "p", "small"];
	for (let index = 0; index < levels.length - 1; index += 1) {
		const current = fonts[levels[index]];
		const next = fonts[levels[index + 1]];
		if (current.size <= next.size) {
			throw new Error(`typography order: ${levels[index]}=${current.size}px <= ${levels[index + 1]}=${next.size}px`);
		}
	}
	const rootSize = await page.evaluate(() => Number.parseFloat(getComputedStyle(document.documentElement).fontSize));
	if (rootSize !== 16) throw new Error(`root font-size: expected 16px, got ${rootSize}px`);
	// 界面文字统一一种字体；代码元素（code/pre）刻意使用等宽字体，不参与该断言。
	const uiFamilies = new Set(
		["h1", "h2", "h3", "h4", "h5", "h6", "p", "small"].map((tag) => fonts[tag].family).concat(typography.body.family),
	);
	if (uiFamilies.size !== 1) throw new Error(`typography has ${uiFamilies.size} UI font families`);
	if (fonts.code.family === typography.body.family) {
		throw new Error("code blocks should use the monospace font stack");
	}
	const sidebarProjectSize = await page
		.locator(".project-name")
		.evaluate((element) => Number.parseFloat(getComputedStyle(element).fontSize));
	process.stdout.write(
		`typography: ${Object.entries(fonts)
			.map(([tag, entry]) => `${tag}=${entry.size}px/${entry.weight}`)
			.join(
				", ",
			)}; body=${typography.body.size}px; sidebar project=${sidebarProjectSize}px; UI family unified, code monospace\n`,
	);

	await page.waitForFunction(() => !document.documentElement.hasAttribute("data-theme-transition"), undefined, {
		timeout: 5_000,
	});
	const readSidebar = () =>
		page.evaluate(() => {
			const sidebar = document.querySelector(".sidebar");
			if (sidebar === null) throw new Error("sidebar is missing");
			const style = getComputedStyle(sidebar);
			return {
				width: sidebar.getBoundingClientRect().width,
				collapsed: sidebar.classList.contains("is-collapsed"),
				transition: style.transitionProperty,
				duration: style.transitionDuration,
			};
		});
	const sidebarOpen = await readSidebar();
	if (sidebarOpen.collapsed || sidebarOpen.width <= 0)
		throw new Error(`sidebar should start open: ${JSON.stringify(sidebarOpen)}`);
	if (!sidebarOpen.transition.includes("width") || sidebarOpen.duration === "0s") {
		throw new Error(`sidebar width transition missing: ${JSON.stringify(sidebarOpen)}`);
	}
	await page.getByRole("button", { name: "收起侧栏" }).click();
	await page.waitForFunction(() => document.querySelector(".sidebar")?.classList.contains("is-collapsed") === true);
	await page.waitForFunction(() => document.querySelector(".sidebar")?.getBoundingClientRect().width === 0);
	const sidebarCollapsed = await readSidebar();
	if (!sidebarCollapsed.collapsed || sidebarCollapsed.width !== 0)
		throw new Error(`sidebar did not collapse: ${JSON.stringify(sidebarCollapsed)}`);
	await page.getByRole("button", { name: "展开侧栏" }).click();
	await page.waitForFunction(() => document.querySelector(".sidebar")?.classList.contains("is-collapsed") === false);
	await page.waitForFunction(
		(openWidth) => (document.querySelector(".sidebar")?.getBoundingClientRect().width ?? 0) >= openWidth - 1,
		sidebarOpen.width,
	);
	process.stdout.write(`sidebar toggle: ${sidebarOpen.width}px -> 0 -> back, width animated\n`);

	// 打开项目即询问信任（信任遮罩从标题栏下方开始，上面的侧栏开关仍可用）。
	const startupTrustDialog = page.getByRole("dialog", { name: "信任此文件夹？" });
	if (await startupTrustDialog.isVisible().catch(() => false)) {
		await page.screenshot({ path: join(shots, "01-trust.png") });
		await page.getByRole("button", { name: "信任并继续" }).click();
		await startupTrustDialog.waitFor({ state: "detached", timeout: 10_000 });
	}

	await page.screenshot({ path: join(shots, "01-chat-empty.png") });
	await page.getByRole("button", { name: "在 project 中新建任务" }).click();
	await page.fill(".composer .composer-input", "写一个说明文件");
	await page.click(".send-button");
	await page.waitForSelector(".approval-card", { timeout: 20_000 });
	const sidebarHierarchy = await page.evaluate(() => {
		const project = document.querySelector(".project-group .project-name");
		const session = document.querySelector(".project-group .session-title");
		if (project === null || session === null) return undefined;
		return {
			project: Number.parseFloat(getComputedStyle(project).fontSize),
			session: Number.parseFloat(getComputedStyle(session).fontSize),
		};
	});
	if (sidebarHierarchy === undefined || sidebarHierarchy.project !== sidebarHierarchy.session) {
		throw new Error(`sidebar project/session typography should match: ${JSON.stringify(sidebarHierarchy)}`);
	}
	// 等卡片高度展开动画结束再截图，避免截到折叠中途的半张卡。
	await page.waitForTimeout(400);
	await page.screenshot({ path: join(shots, "02-approval.png") });
	await page.getByRole("button", { name: "允许一次" }).click();
	await page.waitForFunction(() => document.body.innerText.includes("文件已写入"), undefined, { timeout: 20_000 });
	await page.waitForSelector(".turn-trail", { timeout: 10_000 });
	const collapsedTrails = page.locator(".turn-trail:not(.is-open) > .turn-trail-head");
	for (let index = 0; index < (await collapsedTrails.count()); index += 1) {
		await collapsedTrails.nth(index).click();
	}
	await page.waitForSelector(".file-row", { timeout: 10_000 });
	await page.screenshot({ path: join(shots, "03-chat-tool.png") });
	await access(join(project, WRITE_PATH));

	await page.locator(".composer .permission .dropdown-trigger").click();
	await page.locator(".composer .permission .dropdown-option").filter({ hasText: "计划模式" }).click();
	await page.fill(".composer .composer-input", "请提交计划");
	await page.click(".send-button");
	await page.waitForSelector(".plan-card", { timeout: 20_000 });
	await page.screenshot({ path: join(shots, "04-plan.png") });
	await page.getByRole("button", { name: "批准并实施" }).click();
	await page.waitForFunction(() => document.body.innerText.includes("计划已实施"), undefined, { timeout: 20_000 });
	await page.screenshot({ path: join(shots, "05-plan-approved.png") });

	await page.locator('.sidebar-footer button[aria-label="设置"]').click();
	await page.waitForSelector(".settings-app", { timeout: 10_000 });
	await page.getByRole("button", { name: "个性化", exact: true }).click();
	await page.waitForSelector("#user-instructions-editor", { timeout: 10_000 });
	const instructionEditor = page.locator("#user-instructions-editor");
	await page.waitForFunction(() => document.querySelector("#user-instructions-editor")?.disabled === false);
	await instructionEditor.fill("Smoke test user instructions.\n");
	await page.getByRole("button", { name: "保存", exact: true }).click();
	await page.getByText("个性化指令已保存", { exact: false }).waitFor({ timeout: 10_000 });
	const savedSnapshot = await page.evaluate(async () => {
		const result = await window.moros.userInstructionsGet();
		if (!result.ok) throw new Error(`userInstructionsGet failed: ${result.error.message}`);
		return result.value;
	});
	const savedInstructions = savedSnapshot.content;
	if (savedInstructions !== "Smoke test user instructions.\n" || savedSnapshot.revision === null) {
		throw new Error(`user instructions were not persisted: ${JSON.stringify(savedSnapshot)}`);
	}
	await instructionEditor.fill("cancelled draft");
	await page.getByRole("button", { name: "取消", exact: true }).click();
	if ((await instructionEditor.inputValue()) !== savedInstructions)
		throw new Error("cancel did not restore saved instructions");

	const externalInstructions = "Smoke test external instruction edit.\n";
	const instructionsPath = join(home, ".moros", "AGENTS.md");
	await writeFile(instructionsPath, externalInstructions, "utf8");
	await instructionEditor.fill("stale instruction draft");
	await page.getByRole("button", { name: "保存", exact: true }).click();
	await page.getByText("已在其他位置修改", { exact: false }).waitFor({ timeout: 10_000 });
	if ((await instructionEditor.inputValue()) !== "stale instruction draft") {
		throw new Error("external edit conflict did not preserve the unsaved instruction draft");
	}
	if ((await readFile(instructionsPath, "utf8")) !== externalInstructions) {
		throw new Error("external edit conflict overwrote the newer on-disk instructions");
	}
	await page.getByRole("button", { name: /丢弃草稿并重新载入/ }).click();
	await page.waitForFunction(
		(expected) => document.querySelector("#user-instructions-editor")?.value === expected,
		externalInstructions,
	);
	const reloadedInstructions = await instructionEditor.inputValue();
	if (reloadedInstructions !== externalInstructions) {
		throw new Error(`external instruction reload lost its contents: ${JSON.stringify(reloadedInstructions)}`);
	}
	const nextTurnInstructions = `${reloadedInstructions}${SAVED_INSTRUCTION_MARKER}\n`;
	await instructionEditor.fill(nextTurnInstructions);
	await page.getByRole("button", { name: "保存", exact: true }).click();
	await page.getByText("个性化指令已保存", { exact: false }).waitFor({ timeout: 10_000 });
	const nextTurnSnapshot = await page.evaluate(async () => {
		const result = await window.moros.userInstructionsGet();
		if (!result.ok) throw new Error(`userInstructionsGet failed after saving reload: ${result.error.message}`);
		return result.value;
	});
	if (nextTurnSnapshot.content !== nextTurnInstructions || nextTurnSnapshot.revision === null) {
		throw new Error(`new user instructions were not persisted: ${JSON.stringify(nextTurnSnapshot)}`);
	}
	process.stdout.write("personalization: save, cancel, conflict preserves draft, explicit reload and re-save\n");

	await page.getByRole("button", { name: "返回工作区" }).click();
	await page.waitForSelector(".composer .composer-input", { timeout: 10_000 });
	await page.fill(".composer .composer-input", INSTRUCTION_PROBE_TEXT);
	await page.click(".send-button");
	let probeTimeout;
	await Promise.race([
		instructionProbeRequest,
		new Promise((_, reject) => {
			probeTimeout = setTimeout(() => reject(new Error("mock did not receive the instruction probe request")), 15_000);
		}),
	]).finally(() => clearTimeout(probeTimeout));
	const systemMessage = instructionProbePayload.messages?.find((message) => message.role === "system")?.content;
	if (typeof systemMessage !== "string" || !systemMessage.includes(SAVED_INSTRUCTION_MARKER)) {
		throw new Error("the next model request did not include the newly saved user instructions");
	}
	// 流式正文与最终事件可能短暂同时存在，同一段文字会出现两个节点。
	await page.getByText("用户级说明已到达模型请求。", { exact: false }).first().waitFor({ timeout: 10_000 });
	process.stdout.write("personalization: newly saved user instruction reached the next mock request\n");

	await page.locator('.sidebar-footer button[aria-label="设置"]').click();
	await page.waitForSelector(".settings-app", { timeout: 10_000 });
	await page.getByRole("button", { name: "归档管理", exact: true }).click();
	await page.waitForSelector(".archive-toolbar", { timeout: 10_000 });
	const archiveRows = page.locator(".archive-row");
	await page.waitForFunction(
		(expected) => document.querySelectorAll(".archive-row").length === expected,
		ARCHIVE_PAGE_SIZE,
		{ timeout: 10_000 },
	);
	const initialArchiveRows = await archiveRows.locator(".archive-row-main strong").allTextContents();
	if (initialArchiveRows.length !== ARCHIVE_PAGE_SIZE || initialArchiveRows.includes(TARGET_ARCHIVE_TITLE)) {
		throw new Error(
			`archive first page should show ${ARCHIVE_PAGE_SIZE} recent of ${ARCHIVED_SESSION_COUNT} seeded sessions: ${initialArchiveRows.length} rows`,
		);
	}
	await page.getByRole("button", { name: "加载更多" }).click();
	await page.waitForFunction(
		(expected) => document.querySelectorAll(".archive-row").length === expected,
		ARCHIVED_SESSION_COUNT,
		{ timeout: 10_000 },
	);
	if (!(await archiveRows.getByText(TARGET_ARCHIVE_TITLE, { exact: true }).count())) {
		throw new Error("load more did not reveal the older targeted archived session");
	}
	const archiveQuery = page.locator(".archive-toolbar input[placeholder='搜索标题']");
	await archiveQuery.fill("title target");
	await page.waitForFunction(
		(expected) =>
			[...document.querySelectorAll(".archive-row strong")].map((row) => row.textContent).join("|") === expected,
		TARGET_ARCHIVE_TITLE,
		{ timeout: 10_000 },
	);
	await archiveQuery.fill("");
	await page.waitForFunction(
		(expected) => document.querySelectorAll(".archive-row").length === expected,
		ARCHIVE_PAGE_SIZE,
		{ timeout: 10_000 },
	);
	// 项目筛选已改为统一 Dropdown 组件：打开菜单后点击对应项目选项。
	const archiveProjectFilter = page.locator(".archive-project-select .dropdown-trigger");
	await archiveProjectFilter.click();
	await page.waitForSelector(".archive-project-select .dropdown-menu", { state: "visible", timeout: 10_000 });
	const archiveTwoOption = page
		.locator(".archive-project-select .dropdown-menu .dropdown-option")
		.filter({ hasText: "archive-two" });
	if ((await archiveTwoOption.count()) === 0) {
		throw new Error("archive project filter did not offer the second project");
	}
	await archiveTwoOption.click();
	await page.waitForFunction(
		(expectedCount) =>
			document.querySelectorAll(".archive-row").length === expectedCount &&
			[...document.querySelectorAll(".archive-row small")].every((row) =>
				row.getAttribute("title")?.replaceAll("\\", "/").endsWith("/archive-two"),
			),
		ARCHIVED_SECOND_PROJECT_COUNT,
		{ timeout: 10_000 },
	);
	if ((await archiveRows.count()) !== ARCHIVED_SECOND_PROJECT_COUNT) {
		throw new Error(
			`project filter should return only ${ARCHIVED_SECOND_PROJECT_COUNT} second-project archives; got ${await archiveRows.count()}`,
		);
	}
	await archiveProjectFilter.click();
	await page.waitForSelector(".archive-project-select .dropdown-menu", { state: "visible", timeout: 10_000 });
	await page
		.locator(".archive-project-select .dropdown-menu .dropdown-option")
		.filter({ hasText: "所有工作区" })
		.click();
	await page.waitForFunction(
		(expected) => document.querySelectorAll(".archive-row").length === expected,
		ARCHIVE_PAGE_SIZE,
		{ timeout: 10_000 },
	);
	const recoveryRow = archiveRows.filter({ hasText: RECOVERED_ARCHIVE_TITLE });
	await recoveryRow.getByRole("button", { name: "恢复", exact: true }).click();
	await recoveryRow.waitFor({ state: "detached", timeout: 10_000 });
	const recoveredId = archiveSessionIds.get(RECOVERED_ARCHIVE_TITLE);
	if (recoveredId === undefined) throw new Error(`missing recovery fixture id for ${RECOVERED_ARCHIVE_TITLE}`);
	await page.getByRole("button", { name: "返回工作区" }).click();
	await page.waitForSelector(".composer .composer-input", { timeout: 10_000 });
	const sidebarProjectGroup = page
		.locator(".project-group")
		.filter({ has: page.locator(".project-name").filter({ hasText: /^project$/ }) });
	const sidebarSession = sidebarProjectGroup.locator(".session-row").filter({ hasText: RECOVERED_ARCHIVE_TITLE });
	await sidebarSession.waitFor({ state: "visible", timeout: 10_000 });
	const sidebarSessions = await page.evaluate(() =>
		[...document.querySelectorAll(".project-group")].map((group) => ({
			project: group.querySelector(".project-name")?.textContent?.trim(),
			titles: [...group.querySelectorAll(".session-row")].map((row) => row.textContent?.trim()),
		})),
	);
	const recoveredProjects = sidebarSessions.filter((group) =>
		group.titles.some((title) => title?.includes(RECOVERED_ARCHIVE_TITLE)),
	);
	if (recoveredProjects.length !== 1 || recoveredProjects[0].project !== "project") {
		throw new Error(
			`recovered session should appear only in the active project's sidebar: ${JSON.stringify(sidebarSessions)}`,
		);
	}
	await sidebarSession.click();
	await page.waitForFunction(
		(expected) => document.querySelector(".conversation-title")?.textContent === expected,
		RECOVERED_ARCHIVE_TITLE,
		{ timeout: 10_000 },
	);
	const recoveredWorkspace = await page.evaluate(async () => {
		const result = await window.moros.appState();
		if (!result.ok) throw new Error(`appState failed after restore: ${result.error.message}`);
		return result.value.project;
	});
	if (recoveredWorkspace?.target.kind !== "project" || recoveredWorkspace.target.root !== project) {
		throw new Error(`recovered session changed the active project: ${JSON.stringify(recoveredWorkspace?.target)}`);
	}

	await page.locator('.sidebar-footer button[aria-label="设置"]').click();
	await page.waitForSelector(".settings-app", { timeout: 10_000 });
	await page.getByRole("button", { name: "归档管理", exact: true }).click();
	await page.waitForSelector(".archive-toolbar", { timeout: 10_000 });
	const deleteRow = page.locator(".archive-row").filter({ hasText: DELETED_ARCHIVE_TITLE });
	await deleteRow.waitFor({ state: "visible", timeout: 10_000 });
	const deleteDialog = page.getByRole("dialog", { name: "永久删除已归档会话" });
	const deleteMenuButton = deleteRow.getByRole("button", { name: /^(会话操作|更多操作)$/ });
	await deleteMenuButton.click();
	const deleteMenu = deleteRow.getByRole("menu");
	await deleteMenu.getByRole("menuitem", { name: "永久删除", exact: true }).click();
	await deleteDialog.waitFor({ state: "visible", timeout: 10_000 });
	await deleteDialog.getByRole("button", { name: "取消", exact: true }).click();
	await deleteDialog.waitFor({ state: "detached", timeout: 10_000 });
	await deleteRow.waitFor({ state: "visible", timeout: 10_000 });
	await deleteMenuButton.click();
	await deleteRow.getByRole("menu").getByRole("menuitem", { name: "永久删除", exact: true }).click();
	await deleteDialog.waitFor({ state: "visible", timeout: 10_000 });
	await deleteDialog.getByRole("button", { name: "永久删除", exact: true }).click();
	await deleteRow.waitFor({ state: "detached", timeout: 10_000 });

	const seedCore = new Core({ homeDir: home });
	try {
		const allSessions = await seedCore.listSessions();
		const removedIds = [...archiveSessionIds.values()].filter(
			(id) => !allSessions.some((session) => session.id === id),
		);
		const expectedDeletedId = archiveSessionIds.get(DELETED_ARCHIVE_TITLE);
		if (expectedDeletedId === undefined || JSON.stringify(removedIds) !== JSON.stringify([expectedDeletedId])) {
			throw new Error(`confirmed delete removed unexpected session ids: ${JSON.stringify(removedIds)}`);
		}
		const remainingArchives = await seedCore.listArchivedSessionsPage({ limit: 100 });
		if (remainingArchives.items.length !== ARCHIVED_SESSION_COUNT - 2) {
			throw new Error(`one delete and one restore should leave 53 archives; got ${remainingArchives.items.length}`);
		}
		for (const [title, id] of archiveSessionIds) {
			if (title === DELETED_ARCHIVE_TITLE) continue;
			const session = await seedCore.openSession(id);
			if (session.meta.archived !== (title !== RECOVERED_ARCHIVE_TITLE)) {
				throw new Error(`unexpected archive state after deletion for ${title}: ${session.meta.archived}`);
			}
		}
	} finally {
		await seedCore.dispose();
	}
	process.stdout.write(
		"archive: 50-item pagination, load more, title/project filters, sidebar recovery, delete cancel and targeted confirmation\n",
	);

	await page.getByRole("button", { name: "常规", exact: true }).click();
	await page.getByRole("button", { name: "外观", exact: true }).click();
	const settingsType = await page.evaluate(() => {
		const read = (selector) => {
			const element = document.querySelector(selector);
			if (element === null) return undefined;
			const style = getComputedStyle(element);
			return { size: Number.parseFloat(style.fontSize), weight: style.fontWeight };
		};
		return { pageTitle: read(".settings-page-title"), sectionTitle: read(".settings-section-heading") };
	});
	if (
		settingsType.pageTitle === undefined ||
		settingsType.sectionTitle === undefined ||
		settingsType.pageTitle.size <= settingsType.sectionTitle.size
	) {
		throw new Error(`settings heading hierarchy: ${JSON.stringify(settingsType)}`);
	}
	process.stdout.write(
		`settings headings: h1=${settingsType.pageTitle.size}px > h2=${settingsType.sectionTitle.size}px\n`,
	);

	await page.getByRole("button", { name: "供应商", exact: true }).click();
	await page.waitForSelector(".provider-card", { timeout: 10_000 });
	await page.waitForSelector(".prov-model-card", { timeout: 10_000 });
	const modelRow = await page.locator(".prov-model-card").evaluate((card) => {
		const title = card.querySelector(".prov-model-title");
		return {
			modelId: title?.querySelector("strong")?.textContent ?? "",
			name:
				title?.querySelector(":scope > span:not(.prov-model-context):not(.prov-model-input-icon)")?.textContent ?? "",
			context: title?.querySelector(".prov-model-context")?.textContent ?? "",
			inputIcons: [...(title?.querySelectorAll(".prov-model-input-icon") ?? [])].map((icon) =>
				icon.getAttribute("data-tooltip"),
			),
			buttons: [...card.querySelectorAll(".prov-model-actions button")].map((button) => {
				const rect = button.getBoundingClientRect();
				return {
					width: rect.width,
					height: rect.height,
					iconWidth: button.querySelector("svg")?.getAttribute("width"),
				};
			}),
		};
	});
	if (
		modelRow.modelId !== "mock-model" ||
		modelRow.name !== "Mock Model" ||
		modelRow.context !== "8K" ||
		JSON.stringify(modelRow.inputIcons) !== JSON.stringify(["支持图片", "支持视频", "支持 PDF"]) ||
		modelRow.buttons.length !== 3 ||
		modelRow.buttons.some((button) => button.width !== 28 || button.height !== 28 || button.iconWidth !== "14")
	) {
		throw new Error(`provider model row: ${JSON.stringify(modelRow)}`);
	}
	process.stdout.write("provider model row: compact identity, context badge, input icons and actions ok\n");
	await page.screenshot({ path: join(shots, "06-provider-models.png") });
	await page.locator('.prov-model-card button[data-tooltip="删除模型"]').click();
	const deleteModelDialog = page.getByRole("dialog", { name: "删除模型" });
	await deleteModelDialog.waitFor({ state: "visible", timeout: 10_000 });
	await deleteModelDialog.getByRole("button", { name: "删除", exact: true }).click();
	await page.waitForFunction(
		async () => {
			const result = await window.moros.settingsGet();
			if (!result.ok) throw new Error(`settingsGet failed while waiting for model deletion: ${result.error.message}`);
			return result.value.providers.find((provider) => provider.name === "mock")?.models.length === 0;
		},
		undefined,
		{ polling: 100, timeout: 10_000 },
	);
	await page.getByRole("button", { name: "常规", exact: true }).click();
	await page.waitForSelector(".prov-page", { state: "detached", timeout: 10_000 });
	await page.getByRole("button", { name: "供应商", exact: true }).click();
	await page.waitForSelector(".provider-card", { timeout: 10_000 });
	await page.waitForSelector(".prov-models .prov-empty", { timeout: 10_000 });
	const modelCountAfterReturn = await page.locator(".prov-model-card").count();
	const emptyModelText = await page.locator(".prov-models .prov-empty").innerText();
	if (modelCountAfterReturn !== 0 || emptyModelText !== "当前没有配置模型，添加模型后可在聊天中使用。") {
		throw new Error(
			`provider model deletion did not survive navigation: ${modelCountAfterReturn} model(s), ${emptyModelText}`,
		);
	}
	process.stdout.write("provider model deletion: persisted empty list survives settings navigation\n");
	await page.getByRole("button", { name: "外观", exact: true }).click();
	await page.waitForSelector(".settings-stepper-input", { timeout: 10_000 });
	// 外观页现在有两个步进器：界面字号（第一个）与代码字号；冒烟只验证界面字号。
	const fontSizeInput = page.locator(".settings-stepper-input").first();
	const readFontSize = () => page.evaluate(() => Number.parseFloat(getComputedStyle(document.body).fontSize));
	if ((await fontSizeInput.inputValue()) !== "14") throw new Error("default ui font size should be 14px");
	await fontSizeInput.fill("16");
	await fontSizeInput.press("Enter");
	await page.waitForTimeout(300);
	const scaled = await readFontSize();
	if (scaled < 15.5) throw new Error(`ui font size did not scale to 16px, got ${scaled}px`);
	await fontSizeInput.fill("14");
	await fontSizeInput.press("Enter");
	await page.waitForTimeout(300);
	const restored = await readFontSize();
	if (restored > 14.5) throw new Error(`ui font size did not reset to 14px, got ${restored}px`);
	process.stdout.write(`ui font size: 14px -> ${scaled}px -> ${restored}px\n`);
	await page.locator(".settings-app .settings-row .dropdown-box .dropdown-trigger").first().click();
	await page.locator('.settings-app .dropdown-option[data-value="dark"]').first().click();
	await page.waitForTimeout(500);
	await page.screenshot({ path: join(shots, "07-theme.png") });
	await page.getByRole("button", { name: "返回工作区" }).click();
	await page.waitForSelector(".composer .composer-input", { timeout: 10_000 });
	process.stdout.write("settings: back to workspace ok\n");

	const core = new Core({ homeDir: home });
	try {
		const metas = await core.listSessions(project);
		const smokeSession = metas.find((meta) => !meta.archived);
		if (smokeSession === undefined) throw new Error("Core cannot see the desktop session");
		const events = await core.replay(smokeSession.id);
		const hasUser = events.some((event) => event.type === "user.input" && event.payload.text === "写一个说明文件");
		const hasReply = events.some((event) => event.type === "llm.response" && event.payload.text.includes("文件已写入"));
		if (!hasUser || !hasReply) throw new Error("Core replay is missing the desktop conversation");
		process.stdout.write(`core sees ${metas.length} project session(s), ${events.length} events\n`);
	} finally {
		await core.dispose();
	}

	process.stdout.write(`smoke ok\nscreenshots: ${shots}\n`);
	if (errors.length > 0) process.exitCode = 1;
} finally {
	await app.close().catch(() => undefined);
	server.close();
	process.stdout.write(`temp: ${temp}\n`);
}
