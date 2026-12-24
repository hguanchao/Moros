import js from "@eslint/js";
import tseslint from "typescript-eslint";

/** 桌面端 ESLint 配置（扁平配置）。 */
export default tseslint.config(
	{
		ignores: ["**/node_modules/**", "**/dist/**", "**/out/**", "**/release/**", "**/coverage/**", "src/shared/core-types/**"],
	},
	js.configs.recommended,
	...tseslint.configs.recommended,
	{
		files: ["src/**/*.{ts,tsx}", "tests/**/*.{ts,tsx}"],
		rules: {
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
			"no-console": ["error", { allow: ["warn", "error"] }],
		},
	},
);