# Moros UI 改版方案 · AI Patterns × 纸感中性色

- 状态：第一批、第二批、1:1 复刻批次、Composer 浮层批次、审计修复批次与工作台缺失功能批次（终端 / 浏览器 / 对话流）已落地（tokens + Loopline 换肤 + Suggested Prompts + 审批风险标签 + Undo Toast + Citation Pill + 新建任务页 / Composer 尾栏 / 思考披露与工具步骤 / 变更卡 / 消息操作栏 / 工作台内容度量 + Scalable Model Picker 与 Loopline Effort Slider + 会话信息浮层定位 / 对话流细节 / 工作台启动器 / 设置页度量 + 工作台终端 / 浏览器 / 子任务对话流）；Response Versions / Voice Input 依赖后端，待后续批次
- 日期：2026-12-31
- 参考：Topinspo《Design Vocabulary》→ AI Patterns（16 条）与其样本配色；最终视觉以 `moros-ai-patterns-redesign.html` 的 Loopline Desktop Skin 层为准

## 实施记录（2026-12-31）

- 视觉 token：`base.css` 重写为浅色主主题 + `data-theme="dark"` 反相（stage / paper / surface-1..4 / ink-1..4 / blue / aqua / hairline / ring / shadow / primary / 语义色），旧语义名在文件内桥接；`fonts.css` 引入 Geist（`assets/fonts/geist.woff2`），中文回退 Noto Sans SC。
- 换肤层：新增 `loopline.css`（最后加载），实现主区 5px 舞台留白 + 白色圆角盒、侧栏、顶栏、对话气泡 / 工具步骤 / 思考披露 / 卡片 / 按钮、Composer 玻璃卡 26px 圆角与墨色发送、工作台、菜单 / 弹窗 / QuickPick、设置卡片。
- 新 pattern：新建任务页 Suggested Prompts（4 张建议卡，点击回填草稿）；审批卡增加风险 pill（低 / 中 / 高）与三按钮层级；Undo Toast（归档单个 / 批量会话后 6s 轻提示，可撤销恢复）；Citation Pill（每轮回答下方渲染本轮 web_search / web_fetch 来源卡，点击在右侧「来源」页定位到该来源）。
- 未做（需后端或状态支持）：Response Versions、Voice Input。
- 1:1 复刻批次：新建任务页按 demo 的 `.nt-inner / .nt-mark / .nt-title / .nt-sub / .sugg-card` 重建（M 方块 + 4 张建议卡带 hover 箭头）；Composer 尾栏改为 `.composer-foot`（`+ | 模型胶囊（provider-mark + 模型名 + 蓝色强度 pill）| 权限胶囊`，右侧上下文环 → 禁用 mic → 发送），下方补 `.composer-hint`；上下文环从顶栏移入输入框右下角（顶栏只保留搜索 + 工作台开关）；思考披露 / 工具步骤 / 变更卡改用 demo 结构与度量（变更卡头部带文件名副标题、+/− 统计与 Review 入口，点击打开工作台「变更」页）；消息操作栏顺序改为复制 → 点赞 → 点踩 → 时间；工作台内容页（摘要、来源、文件、变更）按 demo 卡片 / 列表 / 代码块度量对齐。
- 校验：`pnpm format:check`、`pnpm lint`、`pnpm typecheck`、`pnpm test`（520 passed）、`pnpm build`；dev 宿主已重编并实机截图走查浅色主题新建任务页（建议卡、Composer 尾栏、提示行渲染正常）。
- Composer 浮层批次（2026-12-31）：
  - **Scalable Model Picker**：`ModelPicker.tsx` 按 demo 的 `.model-picker / .mp-search / .mp-side / .mp-main / .mp-list / .mp-foot` 重建；搜索框跨供应商匹配（名称 / ID / 能力 meta）、左侧「最近使用 / 全部模型 / 各供应商」导航、右侧模型行（provider-mark + 名称 + 供应商副标题 + meta + 选中蓝字与 check）、↑↓ / Enter / Esc / 点击外部关闭、上方优先翻转定位；最近使用 6 条写入 `localStorage`（`moros.model-picker.recent`）。
  - **Loopline Effort Slider**：`EffortSlider.tsx` 按 demo 的 `.effort-panel / .effort-track / .effort-rail / .effort-energy / .effort-thumb` 重建；850 颗确定性星点 canvas、按档位切换的能量条渐变（off 石墨 / low 青绿 / medium 蓝 / high 紫罗兰 / xhigh·max 玫红）、流光与换色淡出过渡、拖拽 stretch 与吸附、range 键盘控制、Esc / 外部点击关闭；模型档位少于两档时隐藏入口。
  - Composer 尾栏拆为 `.pill-btn.model-pill`（provider-mark + 模型名 + chevron）与 `.pill-btn.effort-pill`（蓝色强度 pill，data-level 控制 off 灰态）；`utils/model.ts` 抽出 `effortStepsForModel` 供钳位与滑条共用；loopline.css 追加 demo 原样的 `.pill-btn / .effort-panel / .model-picker` CSS（并复位旧 `.model-picker` 菜单宽度约束）。
  - 校验：`pnpm format:check`、`pnpm lint`、`pnpm typecheck`、`pnpm test`（529 passed，新增 `tests/model-picker.test.tsx` 5 例与 `tests/model.test.ts` 的 `effortStepsForModel` 4 例）、`pnpm build`；dev 宿主重编后实机截图核对模型选择浮层（搜索、侧栏、59 个模型列表、选中态、底部快捷键）与思考强度滑条（最高档玫红 → 点选高档紫罗兰 → 复原最高档，composer 胶囊同步更新）。
- 审计修复批次（2026-12-31，自查桌面端与 demo 的残余差异）：
  - **会话信息浮层定位**：上下文环移入输入框后浮层仍固定向下展开导致溢出窗口；改为按 demo `placeInfoPopover` 逻辑默认向上展开、上方放不下且下方够时向下、横向围绕触发点居中并夹紧视口、写入 `transform-origin` 与 `is-below`，loopline 增加 `max-height: min(560px, calc(100vh - 20px))` 与内部滚动。
  - **对话流细节**：`TurnTrail` 头部改为 demo `.steps-head` 形态（chevron 在前 + 文案、26px 行、无边框、hover `surface-2`）；移除回合页脚分割线（`.turn-footer-divider` 不再渲染并 CSS 隐藏）；摘要胶囊去边框/改白底 `--shadow-btn`/不换行/12px，浮层去边框；消息操作按钮图标 12→14px，时间戳改为 demo 的 26px hover 圆角块；补回缺失的 `.btn` 按钮样式（Review → 等 `.btn.secondary.sm`）。
  - **工作台启动器**：按 demo `.launcher-*` 重建——标题「新标签页」、会话视图显示副标题、工具卡（代码与文档；会话且绑定工作区时显示「终端」调用系统终端）、资源区（变更 / 计划 / 产物 / 来源 / 轨迹 五行）；新建任务视图不显示副标题与资源区，单工具卡时占满整行；loopline 补齐 launcher-title / tools / resources 等 demo 样式；同步更新 `chat-workbench.test.tsx`、`workspace-views.test.tsx`。
  - **设置页度量**：loopline 按 demo `.set-*` 覆写——导航 188px + 右侧 hairline、内容列 640px（`is-wide` 保持 860）、页标题/分组标题 12.5px/500 `--ink-3`、卡片去边框 radius 14 `--shadow-card` padding 2px 16px、行 13px 0 + `--hairline-soft` 分隔、label 13/500、说明 12px `--ink-3` 可换行。
  - 校验：`pnpm format:check`、`pnpm lint`、`pnpm typecheck`、`pnpm test`（529 passed）、`pnpm build`；`cargo build -p moros-desktop`；实机截图核对新建任务视图工作台启动器（标题 + 整宽工具卡）。
- 工作台缺失功能批次（2026-12-31，补齐 demo 中未实现的工作台标签页）：
  - **终端**：Rust 新增 `terminal_exec(root, cwd, command)`（`host/project.rs` + `commands/project.rs` 注册）：`require_registered_root` 校验工作区，cwd 规范化后必须位于根目录内；`cd` 由后端解析并校验（返回新 `cwd`，越界 / 不存在 / 非目录给错误文案与退出码 1）；其他命令 Windows 走 `powershell.exe -NoLogo -NoProfile -NonInteractive`（UTF-8 输出、`Set-Location` 到 cwd、透传 `$LASTEXITCODE`、`CREATE_NO_WINDOW`），Unix 走 `sh -c`；180s 超时（退出码 124）、64KB 尾部截断。前端 `TerminalPage.tsx` 按 demo `.term-shell / .term-topbar / .term-scroll / .term-input-row` 重建：命令回显带路径 + 分支提示符、输出 / 错误着色、退出码提示、↑↓ 历史、`clear` / Ctrl+L、执行中状态、无工作区空态。
  - **浏览器**：`BrowserPage.tsx` 按 demo `.browser-shell / .browser-bar / .browser-nav-btn / .browser-address / .browser-page / .bp-*` 重建：后退 / 前进 / 刷新、地址栏（`localhost` / IP 自动补 `http://`，域名补 `https://`，仅允许 http(s)）、外部浏览器打开、iframe 预览（CSP 为 null 可用）、非法地址行内报错、起始页沿用 demo 品牌 + hero 结构。
  - **对话流（子任务详情）**：`SubtasksPage.tsx` 从事件流提取 `subagent.started / subagent.finished`（任务、状态、步数、tokens、耗时、结果 / 失败原因），按 demo `.wb-block / .subtask-agent-row / .subtask-detail-head / .subtask-status-pill / .subtask-chat-block` 展示子代理列表、选中成员详情与任务 / 结果块；无子代理时显示空态。
  - 工作台接入：`WorkbenchResourceKind` 新增 `terminal / browser / subtasks`，`TAB_META` 增加「终端 / 浏览器 / 对话流」，启动器工具卡改为 代码与文档 / 终端 / 浏览器 / 对话流（新建任务视图 3 张、会话视图 4 张；原「调用系统终端」入口改为打开工作台终端标签）。
  - 校验：新增 `tests/workbench-panes.test.tsx`（9 例）并更新 `workbench.test.ts` / `workspace-views.test.tsx`；`pnpm format:check`、`pnpm lint`、`pnpm typecheck`、`pnpm test`（538 passed）、`pnpm build`；`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`（含新增 4 个终端单测：cd 解析、输出截断、shell 退出码、UTF-8 中文输出）、`cargo build -p moros-desktop` 全过。
  - 仍未实现：Response Versions（需后端把重试结果与旧回复分组并支持切换生效版本）、Voice Input（无 STT 能力）。

## 0. 一句话

用 **AI Patterns** 作为 Moros 的界面语法、用它的**配色方案**作为视觉底座，把桌面端从「深色为主、多色强调、靠阴影分层」彻底改成「浅色纸面 + 唯一深色主按钮 + 语义红绿」的 Agent 工作台。

只改 `desktop/src` 的表现层：tokens、壳层、对话流、Composer、工作台、设置、弹层。`core/`、`cli/`、`tui/`、IPC 契约与状态管理不动。

### 四条原则

1. **一个强调色**：主按钮 = 唯一深色渐变；其余一律中性灰阶；红/绿只做语义。
2. **一个组件，一种 pattern**：每个高频交互对应词表里的一个名字（Prompt Composer / Thinking Disclosure / Tool Call Steps / Approval Gate…），按名字统一状态、文案与动效。
3. **层级靠留白、字重和 hairline**，不靠阴影叠加：卡片 = 1px ring + 一层 layered shadow。
4. **动效有物理感**：ease-out quint + spring，时长收敛到 120 / 200 / 250ms 三档。

## 1. 现状诊断（对照 Design Vocabulary）

| 维度 | 现状（desktop/src 代码） | 词表问题 |
|---|---|---|
| 强调色 | `--brand` 蓝、`--lane-model/tools/input` 三色、`--input-image/video/pdf`、`--ok/--warn/--danger`、`--diff-*` 并存；context ring 与 QuickPick 还在用 `--brand` | Accent：4 competing colors |
| 主操作 | 发送按钮 ready 态 = `--accent`（深色主题下即 N12 近白），与普通控件差距小 | Button Hierarchy：主次不分 |
| 表面与层次 | 5 层 surface + 3 级 elevation + 3 档 shadow；`--r-surface: 22px` 与 6 档圆角并存 | Nested Cards / Layered Shadow → Muddy |
| 边界 | `--line` = N12 10% 混色，落在不同亮度表面时深浅不一 | Hairline Border 不统一 |
| 动效 | sidebar 220ms / page 260ms / modal 220+130 / overlay 180+100 / fast 120，各用各的缓动 | Easing / Stiff |
| AI 交互 | Composer、思考过程、工具步骤、审批、计划、提问、变更已有雏形，但样式各自生长；缺 Citation Pill、Undo Toast、Suggested Prompts、Response Versions、Voice Input、Selection Toolbar | AI Patterns 覆盖不全 |

## 2. 配色系统（核心）

12 阶中性 ramp 的结构（`--n-1…--n-12`）保留，替换数值与方向：**浅色为主主题，深色为同结构反相**。

### 2.1 中性色 · 浅色（直接取 AI Patterns 样本值）

| Token | 值 | 用途 |
|---|---|---|
| `--stage` | `#f7f7f7` | 对话画布 / 样本舞台 |
| `--paper` | `#ffffff` | 卡片、输入框、弹窗、菜单 |
| `--surface-1` | `#fafafa` | 次级面板、代码块底 |
| `--surface-2` | `#f5f5f5` | 悬停底、表头 |
| `--surface-3` | `#f2f2f2` | 选中 / 按下、chip 底 |
| `--surface-4` | `#ececec` | 强填充、分段轨道 |
| `--ink-1` | `#171717` | 标题、强调正文 |
| `--ink-2` | `#404040` | 正文、次级 |
| `--ink-3` | `#737373` | 说明、元信息 |
| `--ink-4` | `#a3a3a3` | 占位、禁用文字 |

### 2.2 中性色 · 深色（同结构反相）

| Token | 值 |
|---|---|
| `--stage` | `#101012` |
| `--paper` | `#17181a` |
| `--surface-1` | `#1c1d20` |
| `--surface-2` | `#212226` |
| `--surface-3` | `#26272c` |
| `--surface-4` | `#2e3036` |
| `--ink-1` | `#f4f4f5` |
| `--ink-2` | `#d4d4d8` |
| `--ink-3` | `#a1a1aa` |
| `--ink-4` | `#71717a` |

### 2.3 描边、ring、阴影（取 AI Patterns 样本原值）

| Token | 浅色 | 用途 |
|---|---|---|
| `--hairline` | `rgb(0 0 0 / 8%)` | 0.5–1px 分隔线（行、卡内分隔） |
| `--ring` | `0 0 0 1px rgb(183 184 189 / 15%)` | 卡片 / 控件最外圈 ring |
| `--ring-strong` | `0 0 0 1px rgb(183 184 189 / 28%)` | hover、次按钮 |
| `--shadow-card` | ring + `0 1px 1px -0.5px rgb(24 24 27/5%)`、`0 3px 3px -1.5px rgb(24 24 27/5%)`、`0 6px 15px -3px rgb(24 24 27/5%)` | 卡片 |
| `--shadow-float` | 在 card 上追加 `0 6px 6px -3px`、`0 12px 12px -6px`、`0 24px 24px -12px rgb(24 24 27/5%)` | 菜单、弹窗、popover |
| `--inset-hi` | `inset 0 1px 0 0 rgb(255 255 255 / 12%)`、`inset 0 0 0 1px rgb(255 255 255 / 3%)` | 深色主按钮内高光 |

深色：`--hairline: rgb(255 255 255 / 8%)`，`--ring: 0 0 0 1px rgb(255 255 255 / 10%)`，阴影改 `rgb(0 0 0 / 40%)`。

### 2.4 主按钮（唯一高对比动作）

浅色：

```
background: linear-gradient(180deg, #27272a 0%, #18181b 100%);
color: #ffffff;
box-shadow:
  inset 0 1px 0 0 rgb(255 255 255 / 12%),
  inset 0 0 0 1px rgb(255 255 255 / 3%),
  0 0 0 0.5px #232326,
  0 0 0 1px rgb(9 9 11 / 20%),
  0 1px 1px 0 rgb(9 9 11 / 20%),
  0 3px 3px -1.5px rgb(24 24 27 / 5%);
```

深色：反相为浅色渐变 `linear-gradient(180deg, #fafafa 0%, #e4e4e7 100%)`，字色 `#18181b`，保持「暗底上只有一个最高对比按钮」。

- 次按钮：`#ffffff` 底 + `--ink-2` 文字 + `--shadow-card`
- 幽灵按钮：无底，hover `--surface-3`
- 危险按钮：常规只用 `--danger` 文字 / 描边；确认弹窗内才用 `#b42318` 实心 + 白字

### 2.5 语义色（只在这四类场景出现）

| Token | 浅色 | 深色 | 场景 |
|---|---|---|---|
| `--success` | `#15803d` | `#4ade80` | diff 新增、成功 toast、已批准 |
| `--danger` | `#b42318` | `#f87171` | diff 删除、错误、破坏性文字 / 描边 |
| `--live` | `#ef4444` | `#ef4444` | 录音 / 正在运行红点（Voice Input） |
| `--warning` | `#b45309` | `#fbbf24` | 仅「需要审批 / 中风险」标签 |

**被移除的彩色**：`--brand`、`--lane-model/tools/input`、`--input-image/video/pdf`（图标改单色、靠形状区分）、`--ok/--warn` 并入语义色；`--syn-*` 只保留在代码区域内，不属于界面 chrome。

### 2.6 圆角 / 间距 / 字号 / 动效

- **圆角四档**：`--r-card: 12px`（卡片、弹窗、菜单）、`--r-control: 8px`（按钮、输入框、菜单项）、`--r-sm: 6px`（小标签、图标容器）、`--r-pill: 999px`（chip、开关、分段滑块）。删除 `--r-surface: 22px` 与 10/14px 中间档。
- **间距**：4 基准；卡片 padding 20（紧凑 16），列表行高 32 / 36，分组间距 24 / 32，页边距 24。
- **字号**：22 页面标题 / 16 卡片标题 / 14 正文 / 13 UI / 12 caption；数字、耗时、token 用 mono + tabular-nums。
- **动效**：`--dur-fast: 120ms`、`--dur-base: 200ms`、`--dur-layout: 250ms`；主缓动 `cubic-bezier(0.32, 0.72, 0, 1)`，布局形变 `cubic-bezier(0.645, 0.045, 0.355, 1)`，按压 / 开关用 spring（stiffness 400 / damping 30）。

## 3. 壳层与信息架构

| 区域 | 现状 | 改版 |
|---|---|---|
| 标题栏 40px | 侧栏开关、搜索、前进 / 后退、窗口控制 | 结构保留；32px 图标按钮 + 中性 hover；搜索改成 `Ctrl K` pill（更像命令入口） |
| 侧栏 280px | 新建任务、技能·连接器、任务、工作区；状态点、批量选择 | 「新建任务」做成深色渐变主按钮（唯一 CTA，带 ⌘N 提示）；分组标题 12px `--ink-3`；任务行 32px；运行状态用 `--success` 点；选中行 `--surface-3` 填充，不用渐变 / 描边；底栏设置入口 |
| 主区顶栏 | 会话标题 + 状态 + context ring + 摘要胶囊 + 搜索 | 左：标题 + 状态 chip（Running / 等待审批 / 已暂停）；右：模型·推理 chip、context ring（hover 显示 `已用 / 窗口`）、摘要胶囊。删掉与标题栏重复的搜索图标 |
| 对话列 | 700–920px | 列宽保留，消息间距与留白按 4px 体系重排 |
| 右侧工作台 420px | 审阅台 + 7 分区（计划 / 变更 / 产物 / 文件 / 来源 / 轨迹 / 摘要） | 标题行 40px；Tab 改底部 2px 下划线式（tabs，不是 segmented），选中 `--ink-1`；内容卡统一 `--paper` + `--ring`；空态统一模板 |
| 新任务页 | new-task-stage | 中间大 Composer + 一句定位语 + 下方 4 张 Suggested Prompts 卡 |
| 设置页 | 独立导航 + 内容区 | 分组不变（外观 / 通用 / 供应商 / Agent 能力 / 个性化 / 归档 / 关于）；内容卡片 12px 圆角 + ring；字段 label 13/500，说明 12/`--ink-3` |

## 4. 对话流（Transcript）逐组件

| 组件 | 改版要点 | 词表术语 |
|---|---|---|
| 用户消息 | 浅灰气泡 `--surface-3`、radius 16（底角 4）、正文 14/1.6；hover 才露出复制 / 编辑 | Hover Reveal |
| 助手正文 | 无气泡；行内 code = `--surface-3` 4px 圆角、padding 1px 6px；代码块 `--surface-1` + hairline + mono 12 + hover 复制 | Inline Code |
| 思考过程 | 一行 `思考了 12s` + chevron 的 disclosure；展开正文 `--ink-3`；流式阶段只显示小号 ThinkingOrb + shimmer | Thinking Disclosure |
| 工具调用 | 32px 步骤行：状态图标（spinner / check / danger）+ 工具名 13/500 + 参数摘要 mono 12 `--ink-3` + 耗时；点击展开参数 / 结果；组头「已工作 1h 24m · 23 步」tabular-nums | Tool Call Steps |
| 审批 | 行内卡 `--paper` + `--ring` + `--shadow-card`；风险 pill（低 `--ink-3` / 中 `--warning` / 高 `--danger`）；命令 mono 块；三按钮：允许一次（Primary）、本会话允许（Secondary）、拒绝（Ghost→danger）；批准后折叠成一行 | Approval Gate |
| 结构化结果 | 计划卡 / 提问卡 / 待办卡 / 决策卡共用 output card：标题行（icon + 标题 + 状态）→ 内容 → footer（`批准并实施` Primary、`继续修改` Secondary） | Structured Output |
| 引用 | 回答内引用渲染为小 pill `[1] 文件名 · 行号`，`--surface-3` 底 8px 圆角；点击打开右侧「来源」tab 并定位；外链带 ↗ | Citation Pill |
| 变更摘要 | `3 files changed  +128 −24`：+ `--success`、− `--danger`；右侧 `Review` 次按钮 | Diff View |
| 回答版本（新增） | 消息底部 `‹ 2 / 3 ›` 切换；`重新生成` 生成新版本，旧版可回看 | Response Versions |
| 划词工具条（新增） | 选中文字浮出小条：引用（进 Composer chip）、复制、解释（可选） | Selection Toolbar |
| 流式输出 | 首字 ≤150ms；2px 光标闪烁；生成中发送按钮原位变 Stop，逻辑不动只换样式 | Streaming Text |
| 撤销（新增） | 删除会话 / 归档 / 回滚后底部 6s toast 带「撤销」，重复触发时替换 | Undo Toast |

## 5. Composer（Prompt Composer）重做

```
┌──────────────────────────────────────────────┐
│  （contenteditable 多行，自动增高 1–10 行）      │
│  [chip: @src/App.tsx ×] [chip: $技能 ×] [img ×] │
│                                              │
│  +   [模型 · 推理 ▾]  [权限模式 ▾]        (➤)  │
└──────────────────────────────────────────────┘
```

- 卡片：`--paper` 底、`--r-card` 12px、`--ring` + `--shadow-card`；聚焦时 ring 换成 `0 0 0 1.5px var(--ink-2)`；页面 `--stage` 上悬浮。
- 底栏：按钮 28px、图标 16；`+` 沿用现有多级菜单（本地文件 / 文件夹 / 连接器 / 技能 / 工作区文件）只统一样式；模型 chip 显示 `供应商/模型 · 推理强度`；权限 chip 显示 `每次询问 / 自动批准 / 计划`。
- 发送按钮：28px 圆形；空内容 disabled（`--surface-4` 底 + `--ink-4` 图标）；有内容 → 深色渐变主按钮；生成中 → Stop（square 图标，hover 转 `--danger`）。
- **Slash Command**：输入 `/` 在光标上方弹分组菜单（命令 / 技能 / MCP 连接器），↑↓ / Enter / Esc，选中项 `--surface-3`。
- **Context Chips**：引用 / 文件 / 技能 / 图片统一 24px chip：`--surface-3` 底、8px 圆角、12px 字、× hover 变深。
- **Ghost Text**：`--ink-4` 行内预览，Tab 接受、Esc 取消。
- **Queue**：Composer 上方队列面板，行 32px，拖拽手柄 hover reveal，hover 出现「立即发送 / 编辑 / 删除」。
- **Voice Input（二期）**：底栏麦克风；录音态 = `--live` 红点 + 计时 + 波形 + Stop，结束转写回填。

## 6. 通用组件（UI Patterns 规范化）

- **Button 四级**：Primary / Secondary / Ghost / Danger；高度 28·32·36；radius 8；focus ring 2px `--ink-1` 40%。
- **Input / Select / Combobox**：白底 + ring + `--shadow-card`；高度 32/36；focus 边框换 `--ink-2`；校验失败用 `--danger` 文案 + 边框（Inline Validation），不用红底块。
- **Tabs vs Segmented**：面板 / 页面切换用下划线 tabs；同位置内容切换用 segmented（白色滑块 + `--shadow-card`，轨道 `#0000000b`，选中字 `--ink-1`、未选 `--ink-3`）。
- **Switch vs Checkbox**：即时生效用 Switch；提交时生效用 Checkbox。
- **Popover vs Tooltip / Modal vs Drawer**：补充信息用 Tooltip（`#171717` 气泡白字 12px），可交互浮层用 Popover；阻塞确认用 Modal，侧边细节用 Drawer。
- **Command Palette（Ctrl K）**：白卡 12px + `--shadow-float`；遮罩浅色 `rgb(255 255 255 / 60%)` + blur 14px（深色 `rgb(0 0 0 / 50%)`）；分组标题 12 `--ink-4`，行 36，footer 快捷键提示。
- **Menu / Dropdown**：白卡 12px、padding 4、行 32、hover `--surface-3`、分组头 12 `--ink-4`、右侧快捷键 mono 12 `--ink-4`。
- **Toast**：底部居中白卡 + ring + shadow，左侧状态点，右侧 `撤销 / 查看` 文字按钮。
- **Empty State / Skeleton**：图标 24 `--ink-4` + 标题 14/500 + 说明 13 `--ink-3` + 可选按钮；Skeleton 用 `--surface-3` 圆角条 + 1.6s shimmer，不做彩色。
- **Dropzone**：拖入时输入卡 ring 变 `--ink-2` + 覆盖层「松开以添加图片」。
- **Hold to Confirm**：完全访问 / 删除工作区等高风险确认用长按 600ms 的 Primary 按钮（可选）。

## 7. 16 个 AI Patterns 落点表

| # | Pattern | Moros 现状 | 改版后落点 |
|---|---|---|---|
| 1 | Prompt Composer | Composer.tsx 已有（多行 + 工具栏 + 菜单） | 单卡结构、框内 chips、圆形发送、底栏重排（§5） |
| 2 | Streaming Text | live 流式增量 + 停止按钮 | 首字 ≤150ms、2px 光标、Stop 原位，只改样式 |
| 3 | Thinking Disclosure | ThinkingOrb + 思考过程折叠 | 折叠条一行 + 展开弱化正文；orb 缩为 12px |
| 4 | Citation Pill | 有来源页，对话内无 pill | 正文 `[1] 文件 · 行` pill → 打开来源 tab |
| 5 | Slash Command | 提示有 `/`，命令在 command-list.ts | `/` 触发分组菜单（命令 / 技能 / 连接器） |
| 6 | Diff View | ChangesPage / TurnChangesCard | 统一 `#15803d / #b42318` 语义色、行号、折叠、Review 入口 |
| 7 | Undo Toast | 删除 / 归档只有提示，无撤销 | 6s 可撤销 toast（删会话 / 归档 / 回滚） |
| 8 | Suggested Prompts | 新任务页为空 | 4 张建议卡，基于最近工作区 |
| 9 | Tool Call Steps | TranscriptBlocks 工具行 | 32px 步骤行 + 状态 / 耗时 / 参数摘要 + 展开详情 |
| 10 | Context Chips | 引用 / 附件 / 文件 chips 样式分散 | 统一 24px chip，框内显示，可删 |
| 11 | Approval Gate | 审批卡已有 | 行内卡 + 风险标签 + 三按钮层级 + 批准后折叠 |
| 12 | Structured Output | 计划 / 提问 / 待办 / 决策卡各自实现 | 统一 output card 骨架 |
| 13 | Ghost Text | InlineCompletion 已有 | 统一 `--ink-4` 预览 + Tab 接受提示 |
| 14 | Response Versions | 无 | 消息底部 `‹ 2 / 3 ›` 切换 + 重新生成 |
| 15 | Voice Input | 无 | 底栏麦克风 + 录音条（依赖后端，二期） |
| 16 | Selection Toolbar | SelectionQuote 有引用 | 划词浮条：引用 / 复制 / 解释 |

## 8. 实施顺序

0. 方案确认（本文件）。
1. **交互 Demo**：`desktop/design/moros-ai-patterns-redesign.html` 单文件，含壳层 + 对话流样例 + Composer + 工作台 + 浅 / 深切换与关键交互（菜单、审批、思考展开、diff、版本切换）。
2. **Tokens 层**：重写 `base.css` 的色板与语义 token；移除 `--brand` / `--lane-*` / `--input-*`；统一 radius / shadow / motion token。
3. **壳层 + 通用组件**：TitleBar、Sidebar、MainBar、Workbench tabs、Button / Input / Menu / Modal / Toast / Segmented。
4. **对话流**：TranscriptBlocks 全套（§4）。
5. **Composer**：Prompt Composer + Slash Command + Context Chips + Queue + Ghost Text。
6. **页面与工作台**：Workbench 7 个 tab、Files / Changes / Trace、新任务页 Suggested Prompts、Settings。
7. **补齐 patterns**：Undo Toast、Response Versions、Selection Toolbar、Voice Input（后端就绪后）。
8. **验收**：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`pnpm check`、`pnpm typecheck`；浅 / 深两套截图走查；重编 Tauri 宿主并重启验证。

## 9. 待拍板的三件事

1. **默认主题**：是否把主主题改成浅色（与 AI Patterns 原样一致）、深色做反相可选？还是维持深色默认、只换 token？
2. **改版范围**：壳层与页面布局一起重排（推荐，真正的大改），还是保留现有布局、只换视觉与组件？
3. **节奏**：先看 HTML Demo 确认视觉，再按 2 → 5 的顺序分批落地？还是先只做「配色 + 壳层 + Composer」这一批？

## 附：不做的事

- 不动 `core/`、`cli/`、`tui/`、Rust 与 IPC 契约
- 不引入新字体（沿用打包的 Roboto + Noto Sans SC）
- 不做主题编辑器、不做毛玻璃 / 彩色光晕 / 渐变装饰
- 不为了 pattern 而堆功能：Voice Input、Response Versions 这类新能力排在后批

- 真实实现重做批次（2026-12-31，用户要求上生产，禁止一次性 shell / 摘要卡 / iframe）：
  - **子任务对话流（已完成）**：`core` 事件模型新增 `subagent.event`（`payload: { toolCallId, event }`，`event` 为子会话完整事件记录）；`services/session/derived.rs::run_subagent` 在非 `defer_events` 时订阅子会话事件流，经有序通道逐条透传到父会话（带 toolCallId，排除嵌套 `subagent.event`），结束前 flush 再写 `subagent.finished`；审计摘要 / 导出 / 事件样本 fixture 同步补齐。前端 `SubtasksPage` 用 `deriveSubagentEventStreams` 按 toolCallId 归组子会话事件，`buildTimelineBase` 生成 TurnView 后直接复用主 `Transcript` 组件渲染选中成员的完整对话流（思考、工具步骤、回答）；运行中且尚无事件时显示等待态，失败时保留失败原因。
  - **待做**：终端换 `portable-pty` 持久 PTY + xterm.js；浏览器换 Tauri 子 WebView（需评估 `unstable` feature）。上一轮的一次性 `terminal_exec`、iframe 预览和摘要卡属于不合格实现，待替换。

- 真实实现重做批次续（2027-01-01）：
  - **终端（已完成，替换一次性 terminal_exec）**：新增 `commands/terminal.rs`——`portable-pty` 持久伪终端（Windows ConPTY / powershell.exe，Unix 用 `$SHELL`），`terminal_open` 校验已登记工作区与 cwd（`host/project.rs::resolve_terminal_cwd`，cwd 必须在根目录内），读线程按原始字节 base64 通过 `moros:terminal-data` 事件流推送，退出线程推送 `moros:terminal-exit`（含退出码）并移除会话；`terminal_write` 写 stdin、`terminal_resize` 同步行列、`terminal_kill` 终止并清理。前端 `TerminalPage.tsx` 改用 `@xterm/xterm@6` + `@xterm/addon-fit` 渲染真实终端（字节流解码写入、onData 回写、ResizeObserver 触发 fit+resize、退出/启动失败状态条与「重新启动」、卸载/切换工作区终止会话）；`contract.ts` / `tauri.ts` 移除 `terminalExec`，新增 `terminalOpen/Write/Resize/Kill` 与 `onTerminalData/onTerminalExit` 订阅。新增 `tests/terminal-pty.test.tsx`（3 例，mock xterm）。
  - 校验：`pnpm format:check`、`pnpm lint`、`pnpm typecheck`、`pnpm test`（60 文件 / 538 例）、`pnpm build`；`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`（hooks 并发用例一次偶发失败、单独复跑通过）、`cargo build -p moros-desktop`。
  - 备注：旧 `terminal_exec`（Rust 命令/host 方法/单测）已无前端调用，待浏览器批次一并删除。
  - **待做**：浏览器换 Tauri 子 WebView（需评估 `unstable` feature）。

- 真实实现重做批次收尾（2027-01-01）：
  - **浏览器（已完成，替换 iframe）**：`desktop/src-tauri` 启用 tauri `unstable` feature；新增 `commands/browser.rs`——`browser_open` 用 `WebviewBuilder::new("moros-browser", WebviewUrl::External(url)).on_navigation(...)` 经 `window.add_child` 创建原生子 WebView（WebView2），导航事件推送 `moros:browser-url`；`browser_navigate/back/forward/reload/set_bounds/set_visible/close` 分别做真实导航、历史前进后退（history.back/forward）、刷新、按面板逻辑像素同步位置尺寸、显隐与释放；仅允许 http(s)。前端 `BrowserPage.tsx` 移除 iframe，改为 `.browser-frame-host` 占位 + ResizeObserver/窗口 resize 同步 bounds、`active` 控制显隐、导航事件回写地址栏与历史项、卸载时 browserClose；`contract.ts`/`tauri.ts` 新增 `browserOpen/Navigate/Back/Forward/Reload/SetBounds/SetVisible/Close/onBrowserUrl`。新增 `tests/browser-webview.test.tsx`（4 例）。
  - **清理**：删除旧 `terminal_exec`（Tauri 命令注册、commands/project.rs 转发、host 方法、解析/执行辅助函数与单测）。
  - 校验：`pnpm format:check`、`pnpm lint`、`pnpm typecheck`、`pnpm test`（539 例）、`pnpm build`；`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo build -p moros-desktop` 全部通过。三项真实实现（子任务对话流 / PTY 终端 / 原生 WebView 浏览器）均已完成。

- 全量代码清洗/重构批次（2027-01-01，累计七批）：
  - 第 1 批：`ConversationPanel` 抽离 `WorkbenchLauncher.tsx`（配置表驱动工具卡）；`formatMs` 合并到 `utils/duration.ts`；删除 22 组死 CSS；修复 PTY 会话登记竞态与子进程泄漏；补 `pty_size` / `parse_http_url` Rust 单测。
  - 第 2 批：`loopline.css` 按原顺序拆为 `loopline/01-shell ~ 07-workbench-panes.css` 七个模块，入口保留 `@import`。
  - 第 3 批：`store/state.tsx` 拆为 `store/reducer.ts`（纯状态机）+ 24 行 React 绑定（`export * from "./reducer.ts"` 保持导入路径）；`asRecord` 统一到 `utils/guards.ts`；`opLabel` 三处合并为 `utils/labels.ts::changeOpLabel`。
  - 第 4 批：`TranscriptBlocks.tsx` 抽离 `TranscriptRecordCards.tsx`（PlanRecord / SpecCard / QuestionAnswerCard / AnswerSources + 私有辅助）。
  - 第 5 批：`ProvidersTab.tsx` 抽离 `providers-tab-options.tsx`（API/上下文/最大输出预设、输入/能力/推理档选项构造器、inputTypeIcon / FieldLabel / ModelPresetOptions）。
  - 第 6 批：`Composer.tsx` 抽离 `ComposerAttachMenu.tsx`（+ 附件与引用菜单：本地文件 / 工作区文件 / 命令 / 技能 / 连接器）。
  - 第 7 批：`Composer.tsx` 抽离 `hooks/use-project-files.ts`（工作区文件树遍历 + 按工作区 key 缓存）与 `utils/inline-files.ts`（`isExternalPath`、`collectInlineFilesFromMentions`）；修复错误条「切换模型」按钮在模型选择器改版后仍查询旧 `.model-picker .dropdown-trigger` 的失效问题，改为 `.model-pill`；删除 `composer.css` 中已无引用的旧模型下拉菜单样式（47 行）及 `loopline/06-pages-tools.css` 对应复位块。
- Rust 大文件评估：`core/src/loop/agent_loop.rs`（1,333 行）为单一 `AgentLoop` 状态机 impl，`desktop/src-tauri/src/host/app.rs`（1,221 行）为单一 `AppHost` 门面 impl，内部方法共享私有状态且已有子模块承接领域逻辑（session/workspace/chat/subagent_task 等）；强行拆为跨文件 impl 收益低、访问面风险高，决定保持现状，不拆。
