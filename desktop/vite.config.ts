import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

/** Tauri 前端构建：产物写入 out/renderer，由 tauri.conf.json 的 frontendDist 加载。 */
export default defineConfig({
	root: ".",
	base: "./",
	plugins: [react()],
	build: {
		outDir: "out/renderer",
		emptyOutDir: true,
	},
});