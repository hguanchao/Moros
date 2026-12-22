/*
 * 三卡交互测试台。
 *
 * 用法：pnpm --filter @moros/desktop test-cards
 *
 * 启动一个本地 mock LLM + 一个隔离的桌面端实例。在输入框输入下面口令：
 *   「提问卡」 → ask_user 工具 → 提问卡（占输入框位置，跳过 / 下一步 / 最后一题发送）
 *   「审批卡」 → powershell 工具 + approval=ask → 审批卡（危险内容区 + 三按钮）
 *   「计划卡」 → plan 工具 → 计划卡（先在权限菜单开「计划模式」；占输入框位置，虚线框可预览 MD）
 *
 * 三张卡都在输入框位置；回答 / 审批 / 批准后只在对话流里留只读记录。
 *
 * 退出：Ctrl+C 或关闭桌面端窗口。
 */
import { createServer } from "node:http";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { _electron as electron } from "playwright-core";

const root = resolve(import.meta.dirname, "..");
const temp = await mkdtemp(join(process.env["TEMP"] ?? tmpdir(), "moros-cards-"));
const home = join(temp, "home");
const userData = join(temp, "userData");
const project = join(temp, "project");
await mkdir(join(home, ".moros"), { recursive: true });
await mkdir(userData, { recursive: true });
await mkdir(project, { recursive: true });

const CARD_TRIGGERS = [
	{
		keyword: "提问卡",
		tool: "ask_user",
		args: {
			questions: [
				{
					header: "方案",
					question: "这次「按 demo 改造」的范围到哪里？",
					options: [
						{ label: "全站统一（推荐）", description: "三张卡共用同一套骨架与语义" },
						{ label: "只改编辑与流水线", description: "保持当前范围不变" },
						{ label: "只改骨架与公共样式", description: "不动业务逻辑" },
					],
					multiSelect: false,
				},
			],
		},
	},
	{
		keyword: "审批卡",
		tool: "powershell",
		args: {
			command: "Set-ItemProperty -Path HKCU:\\Environment -Name MOROS_KEY -Value ***",
		},
	},
	{
		keyword: "计划卡",
		tool: "plan",
		args: {
			plan: "# 统一三卡的边框、圆角与阴影规范\n\n1. 读取现有配色 token，梳理中性灰阶与语义色映射。\n2. 在 base.css 建立明暗两套 12 阶中性色。\n3. 把组件里的硬编码色值替换为语义 token。\n4. 运行对比度审计与截图回归，确认两个主题。",
		},
	},
];

const server = createServer((request, response) => {
	let body = "";
	request.on("data", (chunk) => {
		body += chunk;
	});
	request.on("end", () => {
		let payload;
		try {
			payload = JSON.parse(body);
		} catch {
			response.writeHead(400).end("bad json");
			return;
		}
		const messages = Array.isArray(payload.messages) ? payload.messages : [];
		const hasToolResult = messages.some((message) => message.role === "tool");
		const lastUser = [...messages].reverse().find((message) => message.role === "user");
		const lastUserText =
			typeof lastUser?.content === "string" ? lastUser.content : JSON.stringify(lastUser?.content ?? "");

		let chunks;
		if (hasToolResult) {
			chunks = [
				{ choices: [{ index: 0, delta: { role: "assistant", content: "已收到你的选择，我按这个继续。" } }] },
				{ choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
			];
		} else {
			const trigger = CARD_TRIGGERS.find((item) => lastUserText.includes(item.keyword));
			if (trigger === undefined) {
				chunks = [
					{
						choices: [
							{
								index: 0,
								delta: { role: "assistant", content: "请输入「提问卡」「审批卡」或「计划卡」来触发对应卡片。" },
							},
						],
					},
					{ choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
				];
			} else {
				process.stdout.write(`[mock] 触发 ${trigger.keyword} → ${trigger.tool}\n`);
				chunks = [
					{
						choices: [
							{
								index: 0,
								delta: {
									role: "assistant",
									tool_calls: [
										{
											index: 0,
											id: `call_${trigger.tool}_1`,
											type: "function",
											function: { name: trigger.tool, arguments: JSON.stringify(trigger.args) },
										},
									],
								},
							},
						],
					},
					{ choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] },
				];
			}
		}
		response.writeHead(200, {
			"content-type": "text/event-stream",
			"cache-control": "no-cache",
			connection: "keep-alive",
		});
		for (const chunk of chunks) response.write(`data: ${JSON.stringify(chunk)}\n\n`);
		response.write("data: [DONE]\n\n");
		response.end();
	});
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;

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
					baseUrl: `http://127.0.0.1:${port}/v1`,
					apiKey: "",
					models: [{ id: "mock-model", name: "Mock", maxTokens: 4096, contextWindow: 8192, reasoning: false }],
				},
			},
		},
		null,
		2,
	),
	"utf8",
);

process.stdout.write(`\n三卡测试台已启动（mock 服务端口 ${port}）\n`);
process.stdout.write(`隔离数据目录：${temp}\n\n`);
process.stdout.write(`在桌面端输入框输入以下口令触发卡片：\n`);
process.stdout.write(`  提问卡  → ask_user 提问卡（占输入框位置，点选项即提交）\n`);
process.stdout.write(`  审批卡  → 审批卡（危险内容区 + 三按钮）\n`);
process.stdout.write(`  计划卡  → 计划卡（对话流内，虚线框步骤）\n\n`);
process.stdout.write(`首次启动会弹「信任此文件夹？」，点「信任并继续」即可。\n`);

const env = { ...process.env, MOROS_HOME: home, MOROS_DESKTOP_USER_DATA: userData, MOROS_DESKTOP_PROJECT: project };
delete env.ELECTRON_RUN_AS_NODE;
const app = await electron.launch({
	executablePath: join(root, "node_modules", "electron", "dist", "electron.exe"),
	args: [root, "--no-sandbox", "--disable-dev-shm-usage"],
	cwd: root,
	env,
	timeout: 30_000,
});

const cleanup = () => {
	server.close();
	void app.close();
};
process.on("SIGINT", cleanup);
try {
	const page = await app.firstWindow({ timeout: 20_000 });
	await page.waitForSelector(".composer .composer-input", { timeout: 20_000 });
	process.stdout.write("桌面端已就绪。\n");
	await new Promise((resolve) => {
		app.on("closed", resolve);
		page.on("close", resolve);
	});
} finally {
	cleanup();
}
