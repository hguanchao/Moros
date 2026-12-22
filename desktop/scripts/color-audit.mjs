/**
 * 配色审计：在真实渲染进程里读取 token 的计算值，逐对检查 WCAG 对比度。
 *
 * 用法：node scripts/color-audit.mjs
 * 退出码非 0 表示有文字对 < 4.5:1 或 UI 边界对 < 3:1。
 */
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

import { _electron as electron } from "playwright-core";

const root = resolve(import.meta.dirname, "..");
const temp = await mkdtemp(join(process.env["TEMP"] ?? tmpdir(), "moros-color-audit-"));
const home = join(temp, "home");
const userData = join(temp, "userData");
const project = join(temp, "project");
await mkdir(join(home, ".moros"), { recursive: true });
await mkdir(userData, { recursive: true });
await mkdir(project, { recursive: true });
await writeFile(
	join(home, ".moros", "config.toml"),
	'provider = "alpha"\nmodel = "alpha-large"\napproval = "ask"\n\n[ui]\nlanguage = "zh-CN"\ntheme = "light"\n',
	"utf8",
);
await writeFile(
	join(home, ".moros", "providers.json"),
	JSON.stringify(
		{
			providers: {
				alpha: {
					api: "chat-completions",
					baseUrl: "http://127.0.0.1:9/v1",
					apiKey: "sk-test",
					models: [{ id: "alpha-large", name: "Alpha Large", maxTokens: 1024, contextWindow: 8192, reasoning: false }],
				},
			},
		},
		null,
		2,
	),
	"utf8",
);

const launchEnv = {
	...process.env,
	MOROS_HOME: home,
	MOROS_DESKTOP_USER_DATA: userData,
	MOROS_DESKTOP_PROJECT: project,
};
delete launchEnv.ELECTRON_RUN_AS_NODE;

const app = await electron.launch({
	executablePath: join(root, "node_modules", "electron", "dist", "electron.exe"),
	args: [root, "--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage"],
	cwd: root,
	env: launchEnv,
	timeout: 30_000,
});

const audit = async (page, theme) => {
	const result = await page.evaluate((themeName) => {
		const style = getComputedStyle(document.documentElement);
		const token = (name) => style.getPropertyValue(name).trim();
		const parse = (value) => {
			const rgb = /rgba?\((\d+),\s*(\d+),\s*(\d+)(?:,\s*([\d.]+))?\)/.exec(value);
			if (rgb !== null) {
				return {
					r: Number(rgb[1]),
					g: Number(rgb[2]),
					b: Number(rgb[3]),
					a: rgb[4] === undefined ? 1 : Number(rgb[4]),
				};
			}
			const mix = /^color-mix\(in srgb,\s*(#[0-9a-f]{3,8})\s+([\d.]+)%,\s*transparent\)$/i.exec(value);
			if (mix !== null) {
				const base = parse(mix[1]);
				return base === null ? null : { ...base, a: Number(mix[2]) / 100 };
			}
			const srgb = /^color\(srgb\s+([\d.]+)\s+([\d.]+)\s+([\d.]+)(?:\s*\/\s*([\d.]+))?\)$/.exec(value);
			if (srgb !== null) {
				return {
					r: Math.round(Number(srgb[1]) * 255),
					g: Math.round(Number(srgb[2]) * 255),
					b: Math.round(Number(srgb[3]) * 255),
					a: srgb[4] === undefined ? 1 : Number(srgb[4]),
				};
			}
			const hex = /^#([0-9a-f]{3,8})$/i.exec(value);
			if (hex !== null) {
				let h = hex[1];
				if (h.length === 3) h = [...h].map((c) => c + c).join("");
				if (h.length === 4) h = [...h].map((c) => c + c).join("");
				return {
					r: parseInt(h.slice(0, 2), 16),
					g: parseInt(h.slice(2, 4), 16),
					b: parseInt(h.slice(4, 6), 16),
					a: h.length === 8 ? parseInt(h.slice(6, 8), 16) / 255 : 1,
				};
			}
			return null;
		};
		const over = (fg, bg) => ({
			r: fg.r * fg.a + bg.r * (1 - fg.a),
			g: fg.g * fg.a + bg.g * (1 - fg.a),
			b: fg.b * fg.a + bg.b * (1 - fg.a),
			a: 1,
		});
		const lum = (color) => {
			const channel = (value) => {
				const c = value / 255;
				return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
			};
			return 0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b);
		};
		const contrast = (a, b) => {
			const la = lum(a);
			const lb = lum(b);
			return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
		};

		const surfaces = {
			main: parse(token("--surface-main")),
			sidebar: parse(token("--surface-sidebar")),
			chrome: parse(token("--surface-chrome")),
			raised: parse(token("--surface-raised")),
			bubble: parse(token("--bubble")),
		};
		const text = {
			primary: parse(token("--text-primary")),
			secondary: parse(token("--text-secondary")),
			muted: parse(token("--text-muted")),
			dim: parse(token("--text-dim")),
			faint: parse(token("--text-faint")),
		};
		// 装饰性边框/填充：只报告数值，不参与 3:1 判定（WCAG 1.4.11 针对承担识别职责的边界）
		const decorative = {
			"line-strong": parse(token("--line-strong")),
			"fill-strong": parse(token("--fill-strong")),
		};
		const ui = {
			brand: parse(token("--brand")),
			danger: parse(token("--danger")),
			ok: parse(token("--ok")),
			warn: parse(token("--warn")),
			accent: parse(token("--accent")),
		};

		const checks = [];
		const add = (kind, name, fg, bg, threshold) => {
			if (fg === null || bg === null) {
				checks.push({
					kind,
					name,
					ratio: null,
					threshold,
					pass: false,
					reason: `${name}: ${token(`--${name.split(" / ")[0]}`)}`,
				});
				return;
			}
			const composed = fg.a < 1 ? over(fg, bg) : fg;
			const ratio = contrast(composed, bg);
			checks.push({ kind, name, ratio: Math.round(ratio * 100) / 100, threshold, pass: ratio >= threshold });
		};

		for (const [surfaceName, bg] of Object.entries(surfaces)) {
			for (const [textName, fg] of Object.entries(text)) {
				add("text", `${textName} / ${surfaceName}`, fg, bg, 4.5);
			}
			for (const [uiName, fg] of Object.entries(ui)) {
				add("ui", `${uiName} / ${surfaceName}`, fg, bg, 3);
			}
			for (const [uiName, fg] of Object.entries(decorative)) {
				add("info", `${uiName} / ${surfaceName}`, fg, bg, 0);
			}
		}
		const accent = ui.accent;
		const accentContrast = parse(token("--accent-contrast"));
		add("text", "accent-contrast / accent", accentContrast, accent, 4.5);

		return { theme: themeName, checks, dataTheme: document.documentElement.dataset.theme ?? "(auto)" };
	}, theme);
	return result;
};

let failures = 0;
try {
	const page = await app.firstWindow({ timeout: 20_000 });
	await page.waitForSelector(".composer .composer-input", { timeout: 20_000 });

	for (const theme of ["light", "dark"]) {
		await page.evaluate((next) => {
			// 审计只关心 CSS 变量解析结果，直接切换 data-theme 即可，避免依赖设置持久化
			if (next === "light") document.documentElement.dataset.theme = "light";
			else delete document.documentElement.dataset.theme;
		}, theme);
		await page.waitForTimeout(400);
		const { checks, dataTheme } = await audit(page, theme);
		process.stdout.write(`\n=== ${theme} (data-theme=${dataTheme}) ===\n`);
		for (const check of checks) {
			const label = check.ratio === null ? "n/a" : `${check.ratio.toFixed(2)}:1`;
			process.stdout.write(
				`  ${check.pass ? "PASS" : "FAIL"} ${check.kind.padEnd(4)} ${check.name.padEnd(30)} ${label.padStart(8)} / ${check.threshold}${check.reason === undefined ? "" : `  ${check.reason}`}\n`,
			);
			if (!check.pass) failures += 1;
		}
	}

	process.stdout.write(`\nfailures: ${failures}\n`);
	process.exitCode = failures === 0 ? 0 : 1;
} finally {
	await app.close();
}
