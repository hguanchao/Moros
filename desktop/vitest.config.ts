import { defineConfig } from "vitest/config";

/** 桌面端测试配置；测试目录镜像源码分层结构（tests 与 src）。 */
export default defineConfig({
	test: {
		environment: "node",
		include: ["tests/**/*.test.ts", "tests/**/*.test.tsx"],
		testTimeout: 30_000,
	},
});