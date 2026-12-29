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
		rollupOptions: {
			output: {
				// 第三方依赖按领域拆成可长期缓存的 vendor chunk，避免首屏单文件 1.16 MB 与重复下载。
				manualChunks(id) {
					if (!id.includes("node_modules")) return undefined;
					if (id.includes("lexical") || id.includes("@lexical")) return "vendor-lexical";
					if (id.includes("react-dom") || id.includes("/react/") || id.includes("scheduler")) return "vendor-react";
					if (
						id.includes("marked") ||
						id.includes("lowlight") ||
						id.includes("highlight.js") ||
						id.includes("dompurify")
					) {
						return "vendor-markdown";
					}
					if (id.includes("lucide-react")) return "vendor-icons";
					if (id.includes("@tauri-apps")) return "vendor-tauri";
					return "vendor";
				},
			},
		},
	},
});
