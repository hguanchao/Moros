import js from "@eslint/js";
import tseslint from "typescript-eslint";

/**
 * 全仓 ESLint 配置（扁平配置）。
 *
 * 定位：类型与格式已经由 `tsc --noEmit` + Prettier 把关，这里只补它们覆盖不到的
 * 逻辑类问题——条件宽松比较、可变常量、未使用变量、显式 any、console 残留。
 * 不引入 type-checked 规则集：那需要为各包单独开 project，代价大于收益。
 */
export default tseslint.config(
	{
		ignores: [
			"**/node_modules/**",
			"**/dist/**",
			"**/dist-desktop/**",
			"**/out/**",
			"**/release/**",
			"**/coverage/**",
			"**/*.mjs",
		],
	},
	js.configs.recommended,
	...tseslint.configs.recommended,
	{
		files: ["packages/**/*.{ts,tsx}", "desktop/src/**/*.{ts,tsx}", "desktop/tests/**/*.{ts,tsx}"],
		rules: {
			// 类型检查已能发现大部分未使用符号，这里只兜住 type-only 之外的残留
			"@typescript-eslint/no-unused-vars": [
				"error",
				{ argsIgnorePattern: "^_", varsIgnorePattern: "^_", caughtErrors: "none" },
			],
			"@typescript-eslint/no-explicit-any": "error",
			"@typescript-eslint/no-empty-object-type": "off",
			eqeqeq: ["error", "smart"],
			"no-var": "error",
			"prefer-const": "error",
			"no-throw-literal": "error",
			// 诊断信息一律走 warn/error；console.log 只允许出现在 CLI 输出层
			"no-console": ["error", { allow: ["warn", "error"] }],
		},
	},
	{
		files: ["packages/terminal/src/cli/**", "packages/core/scripts/**"],
		rules: { "no-console": "off" },
	},
	{
		// 终端渲染层按定义要处理 ANSI 控制字符与 NUL，正则里出现控制字符是需求本身
		files: ["packages/terminal/src/tui/**"],
		rules: { "no-control-regex": "off" },
	},
);
