import {
	MOUSE_BUTTON_MASK,
	MOUSE_MOTION_BIT,
	MOUSE_WHEEL_BIT,
	displayWidth,
	historyKey,
	menuKey,
	queuedEditKey,
	stripFocusEvents,
	stripMouseEvents,
	type MouseInput,
} from "../../term/index.ts";
import { SCROLL_BUTTON_THRESHOLD } from "../runtime/constants.ts";
import { inputRowSpans, inputView, moveInputRow } from "../widget/footer.ts";
import { imageMarker } from "../image.ts";
import { editInput } from "./keys.ts";
import { scrollButtonHit, scrollButtonPlacement } from "../widget/scroll-button.ts";
import { STATUS } from "../copy/index.ts";
import { armClear, clearDraft, disarmClear } from "./draft.ts";
import { stopDragScroll, updateDragScroll } from "./selection-scroll.ts";
import { expandPaste, markerAtColumn, pasteInsertion } from "../paste.ts";
import { menuPanelTop } from "../runtime/approval.ts";
import { menuVisibleLimit } from "../runtime/geometry.ts";
import { closeModalMenus, completeCommandMenu } from "../runtime/panels.ts";
import { commandMenuHeight } from "../panel/command-menu.ts";
import { fileMenuHeight } from "../panel/file-menu.ts";
import { skillMenuHeight } from "../panel/skill-menu.ts";
import { applyDragScroll, applyWheelScroll, handleScrollKey, handleToggleKey, trackClick } from "./scroll.ts";
import type { InputDeps } from "./deps.ts";
import { handleMenuMouse, inlineMenuTarget } from "./menus.ts";
import { selectionPoint, selectionSpans, selectionText, toolHeaderInView } from "../transcript/index.ts";
import type { TuiHost } from "../runtime/types.ts";

/**
 * 文件与技能补全面板共用的键盘：不抢输入焦点，只接管选择相关按键。
 *
 * 有匹配时 Tab/回车都插入选中项；没有匹配时 Tab 吞掉（补全无事可做），回车放行给提交
 * —— 使用者写的可能是带 @/$ 的普通消息，不该因为补全没命中就发不出去。返回 true 表示
 * 按键已被面板消费。
 */
function inlineCompletionKeys(
	host: TuiHost,
	text: string,
	menu: { readonly items: readonly unknown[] },
	insert: () => void,
	close: (dismissed: boolean) => void,
	render: () => void,
): boolean {
	const key = menuKey(text);
	if (key === "up" || key === "down") {
		host.moveMenu(key === "up" ? -1 : 1);
		return true;
	}
	if (key === "tab" || key === "enter") {
		if (menu.items.length > 0) {
			insert();
			return true;
		}
		if (key === "tab") return true;
	}
	if (key === "escape") {
		close(true);
		render();
		return true;
	}
	return false;
}

export function handleTranscriptInput(
	host: TuiHost,
	deps: InputDeps,
	text: string,
	keys: string,
	mouseOf: () => readonly MouseInput[],
	pasting: boolean,
): void {
	const state = host.state;
	const width = host.terminalWidth();
	const mainHeight = host.mainAreaHeight();
	const menuLimit = menuVisibleLimit(state);
	const beforeScroll = state.scrollTop;
	const withoutMouse = stripMouseEvents(stripFocusEvents(text));
	let focusChanged = false;
	let hoverChanged = false;
	let selectionChanged = false;
	// 键盘输入说明已经离开鼠标拖选；松开事件丢失时不能把高亮留在屏幕上
	if (withoutMouse.length > 0 && state.selection !== undefined) {
		state.selection = undefined;
		stopDragScroll(state);
		selectionChanged = true;
	}
	let wheelSteps = 0;
	let dragRow: number | undefined;
	/** 任何菜单面板开着时滚轮都不该动对话流：面板盖着，滚动看不见的底层内容只会让人以为界面没反应。 */
	const menuOpen = host.menuOpen();
	/** 置底按钮；命中判定与悬停都用同一份位置，保证画在哪里就能点在哪里。 */
	const bottomButton = menuOpen ? undefined : scrollButtonPlacement(width, mainHeight);
	/** 按钮此刻是否真的画着：没画出来的位置不该被点中，也不该响应悬停。 */
	const buttonShown = bottomButton !== undefined && host.maxScroll() - state.scrollTop >= SCROLL_BUTTON_THRESHOLD;
	/** 补全面板画在输入框上方，落在它上面的点击不参与焦点判定。 */
	const completionOpen =
		state.commandMenu !== undefined || state.fileMenu !== undefined || state.skillMenu !== undefined;
	/** 行内补全面板的屏幕范围；滚轮停在面板上时交给菜单，停在面板外时滚对话流。 */
	let inlineMenuTop: number | undefined;
	let inlineMenuBottom = 0;
	if (state.commandMenu !== undefined) {
		inlineMenuTop = menuPanelTop(state, host.options);
		inlineMenuBottom = inlineMenuTop + commandMenuHeight(state.commandMenu.items.length);
	} else if (state.fileMenu !== undefined) {
		inlineMenuTop = menuPanelTop(state, host.options);
		inlineMenuBottom = inlineMenuTop + fileMenuHeight(state.fileMenu.items.length);
	} else if (state.skillMenu !== undefined) {
		inlineMenuTop = menuPanelTop(state, host.options);
		inlineMenuBottom = inlineMenuTop + skillMenuHeight(state.skillMenu.items.length);
	}

	for (const event of mouseOf()) {
		const motion = (event.button & MOUSE_MOTION_BIT) !== 0 && (event.button & MOUSE_WHEEL_BIT) === 0;
		// 滚轮向上（64）的低两位同样是 0，不能只按低两位判断是不是左键
		const left = (event.button & MOUSE_BUTTON_MASK) === 0 && (event.button & MOUSE_WHEEL_BIT) === 0;
		// 低两位是 3 表示没有按键：1003 模式下这类事件只是指针在移动，也就是悬停
		const hover = motion && (event.button & MOUSE_BUTTON_MASK) === 3;
		const overInlineMenu = inlineMenuTop !== undefined && event.row >= inlineMenuTop && event.row < inlineMenuBottom;

		if (hover) {
			// 没有按键的移动只说明指针在挪；松开事件丢失时顺手清掉残留选区
			if (state.selection !== undefined) {
				state.selection = undefined;
				selectionChanged = true;
			}
			const over = buttonShown && scrollButtonHit(bottomButton, event.row, event.column);
			if (over !== state.buttonHovered) {
				state.buttonHovered = over;
				hoverChanged = true;
			}
			continue;
		}

		// 带修饰键时按钮码是 64+修饰位；先看滚轮位，再用低两位区分上下。
		if (event.press && (event.button & MOUSE_WHEEL_BIT) !== 0) {
			const direction = event.button & MOUSE_BUTTON_MASK;
			// 停在菜单上时滚轮归菜单；停在别处时仍然滚动对话流
			if (direction === 0 && !overInlineMenu) wheelSteps -= 1;
			else if (direction === 1 && !overInlineMenu) wheelSteps += 1;
		} else if (event.press && left && !motion) {
			// 置底按钮盖在对话流上，命中就回到底部并恢复跟随，不再往下走双击与聚焦判断
			if (buttonShown && scrollButtonHit(bottomButton, event.row, event.column)) {
				state.scrollTop = host.maxScroll();
				state.follow = true;
				state.draggingScrollbar = false;
				state.selection = undefined;
				state.lastClick = undefined;
				deps.render();
				return;
			}

			// 双击推理标题、工具组、任务卡或子代理组，展开或收起
			const doubleClick = trackClick(state, event);
			if (doubleClick && host.toggleTranscriptAt(event.row, event.column, mainHeight, width)) {
				return;
			}

			// 单击工具行把它记成 Ctrl+G 的查看目标；展开/收起仍归双击
			if (event.column < width - 1) {
				const selected = toolHeaderInView(host.currentTranscript(width), mainHeight, state.scrollTop, event.row);
				if (selected !== undefined) state.viewerTool = selected;
			}

			// 常驻面板头行:双击收起/展开条目。面板在对话流外面,行号要按自己的位置算
			if (
				doubleClick &&
				state.currentTodo !== undefined &&
				host.todoPanelHeight() > 0 &&
				event.row === mainHeight + 1 &&
				event.column < width - 1
			) {
				state.currentTodo.collapsed = state.currentTodo.collapsed !== true;
				state.lastClick = undefined;
				deps.render();
				return;
			}

			// 落在补全面板上的点击交给下面的菜单分支处理，不能拿它改输入框焦点：
			// 面板画在输入框上方，按位置算就是「输入框外」，会把焦点判成失焦，
			// 于是紧接着的回车只会被当成抢回焦点，选中的命令反而执行不了
			if (completionOpen && event.row >= menuPanelTop(state, host.options)) continue;

			// 新的按下终止上一次拖动留下的自动滚动
			stopDragScroll(state);
			// 左键在对话流里按下：开始一次拖选。单击不动没有选区，松开时不会复制
			if (event.column < width - 1) {
				const point = selectionPoint(
					host.currentTranscript(width),
					mainHeight,
					state.scrollTop,
					event.row,
					event.column,
				);
				if (point !== undefined) {
					state.selection = { anchor: point, focus: point };
					selectionChanged = true;
				} else if (state.selection !== undefined) {
					state.selection = undefined;
					selectionChanged = true;
				}
			} else if (state.selection !== undefined) {
				state.selection = undefined;
				selectionChanged = true;
			}

			// 可点区域要含上下两条边框：使用者把那个方框整体当成输入框，点在边框上
			// 却没有任何反应，会以为界面卡住了
			const view = inputView(state.input, width, state.inputCursor);
			const inputLineTotal = view.lines.length;
			const inputTop = host.inputTopRow(mainHeight);
			const insideInput = event.row >= inputTop - 1 && event.row <= inputTop + inputLineTotal;

			// 双击折叠标记 = 展开成原文：与对话流里「双击展开」同一套手势，也不依赖
			// 剪贴板里还留着同一段内容——这是它原来唯一的展开方式，粘贴一次别的就没了
			if (doubleClick && insideInput) {
				const line = view.lines[event.row - inputTop];
				const id =
					line === undefined ? undefined : markerAtColumn(line.text, event.column - displayWidth(line.prefix) - 1);
				const expanded = id === undefined ? undefined : expandPaste(state.pastes, state.input, id);
				if (expanded !== undefined) {
					// 双击本身就落在输入框里：展开的同时把焦点收回来，下一次回车才是提交
					state.focused = true;
					host.setInput(expanded.text, expanded.cursor);
					state.historyIndex = -1;
					host.updateCommandMenu();
					host.updateFileMenu();
					host.updateSkillMenu();
					state.lastClick = undefined;
					deps.render();
					return;
				}
			}
			if (insideInput !== state.focused) {
				state.focused = insideInput;
				focusChanged = true;
			}
			if (!insideInput && event.column === width && event.row <= mainHeight && state.turns.length > 0) {
				state.draggingScrollbar = true;
				dragRow = event.row;
			} else {
				state.draggingScrollbar = false;
			}
		} else if (event.press && left && motion) {
			if (state.draggingScrollbar) {
				dragRow = event.row;
			} else if (state.selection !== undefined) {
				// 拖到内容区上下边缘就持续滚动：鼠标停住不动也要继续，屏幕外的内容才选得到
				updateDragScroll(host, state, event.row, event.column, mainHeight);
				const point = selectionPoint(
					host.currentTranscript(width),
					mainHeight,
					state.scrollTop,
					event.row,
					event.column,
				);
				if (
					point !== undefined &&
					(point.line !== state.selection.focus.line || point.cell !== state.selection.focus.cell)
				) {
					state.selection = { anchor: state.selection.anchor, focus: point };
					selectionChanged = true;
				}
			}
		} else if (!event.press) {
			state.draggingScrollbar = false;
			stopDragScroll(state);
			if (state.selection !== undefined) {
				const selection = state.selection;
				// 松手即收起高亮：复制已经发生，留着色块只会让正文看起来还没结束
				state.selection = undefined;
				selectionChanged = true;
				// 只有真的拖过一段才复制；原地点击与双击不该带走任何文字
				if (selectionSpans(selection)) {
					const text = selectionText(host.currentTranscript(width), selection);
					if (text.trim().length > 0) host.copyText(text);
				}
			}
		}
	}

	// 滚轮一旦滚动，选区的行号就不在同一屏上了；残留高亮跟着清掉
	if (wheelSteps !== 0 && state.selection !== undefined) {
		state.selection = undefined;
		stopDragScroll(state);
		selectionChanged = true;
	}
	applyWheelScroll(host, state, wheelSteps);
	if (dragRow !== undefined) applyDragScroll(host, state, dragRow, mainHeight);
	const scrollChanged = state.scrollTop !== beforeScroll;

	if (state.commandMenu !== undefined) {
		// 命令补全面板不拦截文字输入，只接管上下键、Esc 与鼠标
		const commandPanelTop = menuPanelTop(state, host.options);
		const menu = state.commandMenu;
		if (
			handleMenuMouse(
				mouseOf(),
				inlineMenuTarget(
					menu,
					commandPanelTop,
					commandMenuHeight(menu.items.length, menuLimit),
					() => completeCommandMenu(host),
					menuLimit,
				),
				deps.render,
			)
		) {
			return;
		}

		const key = menuKey(keys);
		if (key === "up" || key === "down") {
			host.moveMenu(key === "up" ? -1 : 1);
			return;
		}
		if (key === "tab") {
			completeCommandMenu(host, true);
			return;
		}
		if (key === "escape") {
			state.commandMenu = undefined;
			// 记下这次主动关闭：输入不变就不再自动弹回来
			state.commandMenuDismissed = true;
			deps.render();
			return;
		}
	}

	if (state.fileMenu !== undefined) {
		// 文件补全和命令补全一样不抢输入焦点，只接管选择相关的按键与鼠标
		const menu = state.fileMenu;
		const filePanelTop = menuPanelTop(state, host.options);
		const insert = (): void => {
			host.insertFileReference();
		};
		if (
			handleMenuMouse(
				mouseOf(),
				inlineMenuTarget(menu, filePanelTop, fileMenuHeight(menu.items.length, menuLimit), insert, menuLimit),
				deps.render,
			)
		) {
			return;
		}

		if (inlineCompletionKeys(host, keys, menu, insert, (dismissed) => host.closeFileMenu(dismissed), deps.render)) {
			return;
		}
	}

	if (state.skillMenu !== undefined) {
		// 技能补全和文件补全同一套按键与鼠标：不抢焦点，回车在无匹配时放行给提交
		const menu = state.skillMenu;
		const skillPanelTop = menuPanelTop(state, host.options);
		const insert = (): void => {
			host.insertSkillReference();
		};
		if (
			handleMenuMouse(
				mouseOf(),
				inlineMenuTarget(menu, skillPanelTop, skillMenuHeight(menu.items.length, menuLimit), insert, menuLimit),
				deps.render,
			)
		) {
			return;
		}

		if (inlineCompletionKeys(host, keys, menu, insert, (dismissed) => host.closeSkillMenu(dismissed), deps.render)) {
			return;
		}
	}

	/** 任何要编辑输入框的动作都把输入焦点收回来；只滚对话流或展开内容的按键不算。 */
	const focusInput = (): void => {
		if (state.focused) return;
		state.focused = true;
		focusChanged = true;
	};

	// Ctrl+G：把最近一块长内容（工具输出/详情、推理、提示）打开成整屏页
	if (
		withoutMouse === "\x07" &&
		!pasting &&
		state.commandMenu === undefined &&
		state.fileMenu === undefined &&
		!host.modalMenuOpen()
	) {
		host.openViewer();
		return;
	}

	// Ctrl+Z：撤销上一次输入改动；连打的字符合并成一步，空栈时不动
	if (withoutMouse === "\x1a" && !pasting && host.undoInput()) {
		deps.render();
		return;
	}

	// 输入框失焦后，回车只负责把焦点抢回来：这一下不提交，避免误发已经打好的内容。
	// 只认单独的换行块，粘贴进来的多行内容不会被当成聚焦键吞掉。
	if (!state.focused && (withoutMouse === "\r" || withoutMouse === "\n")) {
		state.focused = true;
		deps.render();
		return;
	}
	// Ctrl+V 读剪贴板：文本按粘贴规则入框，图片插成附件标记；终端自己处理的粘贴不会走到这里
	if (withoutMouse === "\x16" && !pasting) {
		focusInput();
		host.attachClipboard();
		return;
	}
	// 拖入终端只会得到一段路径文本；整段就是本地图片或图片 URL 时插成正文标记，不填进输入框
	if (state.commandMenu === undefined && !pasting) {
		const pasted = host.pastedImage(text);
		if (pasted !== undefined) {
			focusInput();
			if (pasted.kind === "file") host.attachImagePath(pasted.value);
			else host.attachImageUrl(pasted.value);
			return;
		}
	}

	const previous = state.input;
	const previousCursor = state.inputCursor;
	if (state.commandMenu === undefined && handleToggleKey(state, keys)) {
		deps.render();
		return;
	}
	if (handleScrollKey(host, state, keys, mainHeight)) {
		deps.render();
		return;
	}
	// 排队消息的三个操作：Esc 中止并立即发队首，Alt+Up 撤回队尾，Alt+Down 丢弃队尾
	if (state.commandMenu === undefined) {
		if (withoutMouse === "\x1b" && state.activeTurn !== undefined) {
			// Esc 就是中止当前回合；只有存在排队消息时才额外约定「中止后立即发队首」。
			if (state.queued.length > 0) state.sendQueuedAfterAbort = true;
			host.options.approval?.denyAll();
			state.activeTurn.controller.abort("user");
			host.setStatus(STATUS.stopping);
			deps.render();
			return;
		}
		// 空闲时连按两次 Esc 才清空（含多行与图片附件）：整段草稿不该被一下按掉。
		// 回合中的 Esc 属于中止语义，不在这里抢；输入框为空时 Esc 无事可做。
		if (withoutMouse === "\x1b" && state.activeTurn === undefined) {
			if (state.input.length > 0 || state.pendingImages.length > 0) {
				if (state.escClearArmed) {
					clearDraft(host, state);
				} else {
					armClear(state, () => {
						disarmClear(state);
						// 只收起自己那条提示：期间可能已有别的状态写进来，不能一并抹掉
						if (state.statusText === STATUS.clearArmed) host.clearStatus();
						deps.render();
					});
					host.setStatus(STATUS.clearArmed, "notice");
				}
				deps.render();
				return;
			}
		}

		const queueKey = queuedEditKey(withoutMouse);
		// 撤回与编辑是同一条路径：取回即出队，清掉文字就是取消
		if (queueKey === "recall") {
			const recalled = state.queued.pop();
			if (recalled !== undefined) {
				// 队列里的正文已经带着标记，把对应图片数据接回来，删除标记仍能取消那张图
				for (const image of recalled.images) {
					const token = imageMarker(image.name);
					if (!state.pendingImages.some((item) => item.token === token)) {
						state.pendingImages.push({ token, image });
					}
				}
				focusInput();
				host.setInput(state.input.length === 0 ? recalled.text : `${recalled.text}\n${state.input}`);
				host.updateCommandMenu();
				host.updateFileMenu();
				host.updateSkillMenu();
				deps.render();
				return;
			}
		}
		// 丢弃不回填输入框：排错了的消息直接扔掉，不必先取回再删
		if (queueKey === "discard" && state.queued.pop() !== undefined) {
			deps.render();
			return;
		}
	}

	const step = historyKey(withoutMouse);
	if (step !== undefined && state.commandMenu === undefined) {
		const rows = inputRowSpans(state.input, width);
		const atEdge = state.inputCursor === 0 || state.inputCursor === state.input.length;
		// 正在翻历史、且光标还在首/末位置：继续翻，哪怕这一条是多行消息——
		// 否则翻到一条多行记录就再也退不回草稿。草稿里则方向键只走光标：
		// 长段落不会被一下 ↑ 换成上一条历史。
		const browsingHistory = state.historyIndex !== -1;
		if (rows.length > 1 && !(browsingHistory && atEdge)) {
			const moved = moveInputRow(state.input, state.inputCursor, step < 0 ? -1 : 1, width);
			if (moved === undefined) return;
			if (moved !== state.inputCursor) {
				focusInput();
				host.setInput(state.input, moved);
				deps.render();
			}
			return;
		}
		// 单行、光标又已经移进历史记录中间：没有可移动的行，也不该换掉这条记录
		if (browsingHistory && !atEdge) return;

		const consumed = host.recallHistory(step);
		if (consumed) {
			if (!state.focused) {
				state.focused = true;
				deps.render();
			}
			return;
		}
	}

	// 真正落到编辑器的键盘输入都表示使用者想继续编辑：把焦点收回来。
	// 否则文字能进输入框，边框与光标却还是失焦态，紧接着的回车也只被当成抢焦点。
	if (withoutMouse.length > 0 && withoutMouse !== "\x1b") focusInput();

	// 粘贴区间跨块时由调用方记着，这里只按传进来的状态处理本块
	const edit = editInput(state.input, state.inputCursor, withoutMouse, pasting, (text, before) =>
		pasteInsertion(state.pastes, text, before),
	);
	if (edit.text !== previous) {
		state.historyIndex = -1;
		// 已经重新开始打字，Ctrl+Z 不会再覆盖新内容，那条撤销提示别再挂着
		if (state.statusText === STATUS.cleared) host.clearStatus();
		// 输入变了，之前用 Esc 关掉补全面板的决定就作废：新内容该有自己的补全
		state.commandMenuDismissed = false;
		state.fileMenuDismissed = false;
		state.skillMenuDismissed = false;
	}
	// 去掉尾随空白后内容才真正变化时才收起选择面板：命令名后的空格只是分隔符，
	// 多敲一个空格不该把已经打开的二级菜单关掉。命令补全面板相反，跟着新输入继续过滤
	if (edit.text.trimEnd() !== previous.trimEnd() && host.modalMenuOpen()) {
		closeModalMenus(state);
	}
	host.setInput(edit.text, edit.cursor);
	host.updateCommandMenu();
	host.updateFileMenu();
	host.updateSkillMenu();
	// 配置不可用时主区域要一直保留警告，不能因为敲了字就切到对话流。
	// 这里只记录「对话已经开始」；斜杠命令不算对话内容，输入框里的字由渲染层临时收起启动画面。
	if (state.input.length > 0 && !state.input.startsWith("/") && state.ready) state.hasInput = true;

	if (edit.submit) {
		const submitted = host.submit();
		if (!submitted && (focusChanged || scrollChanged || selectionChanged)) deps.render();
		return;
	}
	if (
		state.input !== previous ||
		state.inputCursor !== previousCursor ||
		edit.handled ||
		focusChanged ||
		hoverChanged ||
		scrollChanged ||
		selectionChanged
	) {
		deps.render();
	}
}
