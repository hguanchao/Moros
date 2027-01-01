import { useEffect, useRef, useState, type JSX } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";

import { call, errorMessage } from "../api/api.ts";
import { useT } from "../i18n/index.tsx";
import { displayPath, fileName } from "../utils/format.ts";

function base64ToBytes(value: string): Uint8Array {
	const binary = atob(value);
	const bytes = new Uint8Array(binary.length);
	for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
	return bytes;
}

const TERM_THEME = {
	background: "#f7f7f5",
	foreground: "#2b2c31",
	cursor: "#2b6ff2",
	selectionBackground: "rgba(43, 111, 242, 0.18)",
	black: "#2b2c31",
	red: "#c63b3b",
	green: "#1f8a52",
	yellow: "#a7691a",
	blue: "#2b6ff2",
	magenta: "#8a4fd1",
	cyan: "#1a8a9a",
	white: "#6b6f78",
	brightBlack: "#8a8f99",
};

/**
 * 工作台内嵌终端：xterm.js 前端 + Rust portable-pty 持久 PTY（Windows ConPTY）。
 * 支持交互式程序、流式输出、窗口尺寸同步与真实 shell 退出；每个工作区根目录一个会话，切换或卸载时终止。
 */
export function TerminalPage({ root }: { readonly root: string | undefined }): JSX.Element {
	const t = useT();
	const hostRef = useRef<HTMLDivElement | null>(null);
	const [status, setStatus] = useState<"connecting" | "ready" | "exited">("connecting");
	const [error, setError] = useState<string | undefined>(undefined);
	const [branch, setBranch] = useState<string | undefined>(undefined);
	const [generation, setGeneration] = useState(0);

	useEffect(() => {
		setBranch(undefined);
		if (root === undefined) return;
		let cancelled = false;
		void call(window.moros.gitBranches(root))
			.then((result) => {
				if (!cancelled && result.current !== undefined) setBranch(result.current);
			})
			.catch(() => {
				// 非 Git 仓库或查询失败时不显示分支。
			});
		return () => {
			cancelled = true;
		};
	}, [root]);

	useEffect(() => {
		const host = hostRef.current;
		if (root === undefined || host === null) return;
		let disposed = false;
		let sessionId: string | undefined;
		setStatus("connecting");
		setError(undefined);

		const term = new Terminal({
			fontFamily: '"Geist Mono", "JetBrains Mono", Consolas, "Courier New", monospace',
			fontSize: 12,
			lineHeight: 1.4,
			cursorBlink: true,
			scrollback: 5000,
			theme: TERM_THEME,
		});
		const fit = new FitAddon();
		term.loadAddon(fit);
		term.open(host);
		const fitNow = (): void => {
			try {
				fit.fit();
			} catch {
				// 容器尚未布局完成时忽略，后续 ResizeObserver 会再次触发。
			}
			if (sessionId !== undefined) {
				void call(window.moros.terminalResize(sessionId, term.cols, term.rows)).catch(() => undefined);
			}
		};
		fitNow();

		const inputDisposable = term.onData((data) => {
			if (sessionId !== undefined) void call(window.moros.terminalWrite(sessionId, data)).catch(() => undefined);
		});
		const unsubscribeData = window.moros.onTerminalData((chunk) => {
			if (chunk.id === sessionId) term.write(base64ToBytes(chunk.dataBase64));
		});
		const unsubscribeExit = window.moros.onTerminalExit((info) => {
			if (info.id !== sessionId) return;
			const suffix = info.exitCode === null ? "" : `，退出码 ${info.exitCode}`;
			term.write(`\r\n\x1b[90m[进程已退出${suffix}]\x1b[0m\r\n`);
			setStatus("exited");
		});
		const observer = new ResizeObserver(() => fitNow());
		observer.observe(host);

		void call(
			window.moros.terminalOpen(root, undefined, term.cols > 0 ? term.cols : 80, term.rows > 0 ? term.rows : 24),
		)
			.then((info) => {
				if (disposed) {
					void call(window.moros.terminalKill(info.id)).catch(() => undefined);
					return;
				}
				sessionId = info.id;
				setStatus("ready");
				fitNow();
				term.focus();
			})
			.catch((cause: unknown) => {
				if (disposed) return;
				setError(errorMessage(cause));
				setStatus("exited");
			});

		return () => {
			disposed = true;
			observer.disconnect();
			inputDisposable.dispose();
			unsubscribeData();
			unsubscribeExit();
			if (sessionId !== undefined) void call(window.moros.terminalKill(sessionId)).catch(() => undefined);
			term.dispose();
		};
	}, [root, generation]);

	const workspaceName = root === undefined ? "" : fileName(displayPath(root));
	const meta = `${workspaceName}${branch === undefined ? "" : ` · ${branch}`}`;

	return (
		<div className="term-shell">
			<div className="term-topbar">
				<span className="term-tab">
					<span className="term-dot" />
					{t("终端")}
				</span>
				<span className="term-topmeta">{meta}</span>
			</div>
			{root === undefined ? (
				<div className="term-empty">
					<strong>{t("终端需要工作区")}</strong>
					<p>{t("打开工作区后即可在工作台内执行命令。")}</p>
				</div>
			) : (
				<>
					<div className="term-xterm" ref={hostRef} />
					{status === "connecting" ? <div className="term-status">{t("正在启动终端")}…</div> : null}
					{error === undefined ? null : (
						<div className="term-status is-error" role="alert">
							{error}
							<button type="button" className="term-restart" onClick={() => setGeneration((value) => value + 1)}>
								{t("重新启动")}
							</button>
						</div>
					)}
					{status === "exited" && error === undefined ? (
						<div className="term-status">
							{t("终端已退出")}
							<button type="button" className="term-restart" onClick={() => setGeneration((value) => value + 1)}>
								{t("重新启动")}
							</button>
						</div>
					) : null}
				</>
			)}
		</div>
	);
}
