# Hooks

Hooks 让外部命令在会话与工具生命周期的固定节点介入：读取上下文、补充提示词、放行或阻断操作。实现见 `packages/core/src/harness/hooks.ts`。

## 配置位置

按顺序读取并合并两个文件（同名事件的处理命令按读取顺序全部执行）：

1. 用户级：`~/.moros/hooks.json`
2. 项目级：`<projectRoot>/.moros/hooks.json`

项目级 hooks 属于可执行的工作区内容：工作区尚未取得信任时只加载用户级文件。配置文件在进程内首次读取后缓存，修改后需要重启会话进程生效。

无效的 JSON、不符合 schema 的配置或读取失败只会产生一条警告（经 `onWarning` 通道），并跳过该文件，不会中断会话。

## 文件格式

```json
{
	"enabled": true,
	"hooks": {
		"UserPromptSubmit": [
			{
				"command": "node .moros/hooks/add-context.js"
			}
		],
		"PreToolUse": [
			{
				"command": "node .moros/hooks/guard.js",
				"matcher": "bash,write",
				"timeoutMs": 5000
			}
		],
		"PostToolUse": [
			{
				"command": "pnpm exec prettier --write .",
				"matcher": "write,edit"
			}
		]
	}
}
```

顶层字段（严格校验，不允许其它字段）：

| 字段      | 类型    | 默认   | 说明                                      |
| --------- | ------- | ------ | ----------------------------------------- |
| `enabled` | boolean | `true` | 为 `false` 时整个文件被跳过               |
| `hooks`   | object  | `{}`   | 键只能是下面 7 个事件名，值为处理命令数组 |

每个处理命令的字段（严格校验）：

| 字段        | 类型    | 默认     | 说明                                                                                                                                                |
| ----------- | ------- | -------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| `command`   | string  | 必填     | 通过系统 shell 在 `projectRoot` 下执行，不能为空                                                                                                    |
| `matcher`   | string  | 全部匹配 | 逗号分隔的工具名列表（如 `"bash,write"`），`*` 或空串匹配全部。只对带 `tool` 字段的工具事件有意义：`PermissionRequest`、`PreToolUse`、`PostToolUse` |
| `timeoutMs` | integer | `30000`  | 100–600000 之间的毫秒数；超时后子进程被 kill，该命令的结果被忽略并产生警告                                                                          |

## 输入

每次触发都会把一份 JSON 写入命令的 stdin（一行，以 `\n` 结束），同时通过环境变量继承宿主进程环境。公共字段：

| 字段          | 说明            |
| ------------- | --------------- |
| `event`       | 事件名，见下表  |
| `sessionId`   | 会话 ID         |
| `projectRoot` | 项目根目录      |
| `cwd`         | 工作目录        |
| `timestamp`   | ISO 8601 时间戳 |

事件专属字段与行为：

| 事件                | 专属字段                                              | 触发时机                                               | `deny` 的效果                      | 附加上下文                                         |
| ------------------- | ----------------------------------------------------- | ------------------------------------------------------ | ---------------------------------- | -------------------------------------------------- |
| `SessionStart`      | `prompt`                                              | `moros exec` 启动运行前                                | 阻断本次运行，退出码 1             | 不注入                                             |
| `UserPromptSubmit`  | `prompt`                                              | 每次提交用户输入、进入模型循环前                       | 中断本次提交并报错                 | 并入本轮模型上下文                                 |
| `PermissionRequest` | `tool`、`toolInput`、`reason`                         | 工具需要审批时                                         | 直接拒绝，不进入审批界面           | 不消费；`decision: "allow"` 时跳过人工审批直接放行 |
| `PreToolUse`        | `tool`、`toolInput`                                   | 工具存在且参数通过 schema 校验之后、路径检查与执行之前 | 工具不执行，模型收到 hook 阻断错误 | 不消费                                             |
| `PostToolUse`       | `tool`、`toolInput`、`toolResult`、`isError?`         | 工具执行结束后                                         | 忽略（工具已经执行完）             | 不消费                                             |
| `Stop`              | `finalText`                                           | 一轮模型循环结束、回复生成后                           | 只记一条警告，不改变结果           | 不消费                                             |
| `SessionEnd`        | `reason?`（`SessionStart` 阻断时为 `"hook-blocked"`） | `moros exec` 收尾（无论成功、失败还是被阻断）          | 忽略                               | 不消费                                             |

`SessionStart` / `SessionEnd` 目前由非交互入口 `moros exec` 触发；其余 5 个事件由 Core 在 TUI、桌面端和 `exec` 中统一触发。

## 命令输出

命令退出码决定基础语义：

- **退出码 0**：读取 stdout。stdout 为空表示没有决定；以 `{` 开头的按 JSON 解析：

  ```json
  {
    "decision": "allow" | "deny",
    "reason": "给模型或用户看的原因",
    "additionalContext": "附加上下文文本"
  }
  ```

  三个字段都可选，其它字段会被忽略。`decision` 只接受 `allow` / `deny`。以 `{` 开头但 JSON 非法时产生警告并忽略该输出。

  非 JSON 的纯文本 stdout 只在 `SessionStart`、`UserPromptSubmit`、`Stop` 三个事件上会被当作 `additionalContext` 解析（当前只有 `UserPromptSubmit` 真正注入上下文），其它事件忽略纯文本输出。

- **退出码 2**：视为 `deny`，阻断原因取 stderr（去掉首尾空白）；stderr 为空时用 `"Blocked by hook"`。不需要输出 JSON。
- **其它退出码、被信号终止、spawn 失败或超时**：产生警告并忽略该命令的结果，不会阻断操作。

stdout 与 stderr 各最多截取 16 KB。同一事件的多个处理命令并发执行：只要任意一个返回 `deny` 即视为拒绝，原因取配置顺序中第一个 `deny`；多份 `additionalContext` 用空行（`\n\n`）拼接。

## 示例

### 提示词附加上下文（UserPromptSubmit）

`.moros/hooks/add-context.js`：

```js
let raw = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => (raw += chunk));
process.stdin.on("end", () => {
	JSON.parse(raw);
	process.stdout.write(JSON.stringify({ additionalContext: "发布前必须先跑 pnpm check。" }));
});
```

### 拦截危险命令（PreToolUse）

`.moros/hooks/guard.js`：

```js
let raw = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => (raw += chunk));
process.stdin.on("end", () => {
	const input = JSON.parse(raw);
	const command = input.toolInput?.command ?? "";
	if (/\brm\s+-rf\b/.test(command)) {
		process.stdout.write(JSON.stringify({ decision: "deny", reason: "rm -rf is blocked by hook" }));
	}
	// 没有输出表示不干预，继续进入正常审批流程
});
```

也可以用 shell 退出码阻断（下面的写法适用于 sh / bash 等 POSIX shell）：

```json
{
	"hooks": {
		"PreToolUse": [
			{
				"command": "grep -q 'rm -rf' && { echo 'rm -rf is blocked' >&2; exit 2; } || exit 0",
				"matcher": "bash"
			}
		]
	}
}
```

### 自动放行只读工具（PermissionRequest）

```json
{
	"hooks": {
		"PermissionRequest": [
			{
				"command": "echo '{\"decision\":\"allow\"}'",
				"matcher": "read"
			}
		]
	}
}
```

### 写入后自动格式化（PostToolUse）

```json
{
	"hooks": {
		"PostToolUse": [
			{
				"command": "pnpm exec prettier --write .",
				"matcher": "write,edit"
			}
		]
	}
}
```

### 会话开始审计（SessionStart）

```json
{
	"hooks": {
		"SessionStart": [
			{
				"command": "node .moros/hooks/audit.js"
			}
		]
	}
}
```

`audit.js` 从 stdin 读取 `{ event, sessionId, projectRoot, prompt, ... }` 并自行记录日志即可；若要阻止运行，在 stderr 写明原因并 `exit 2`。
