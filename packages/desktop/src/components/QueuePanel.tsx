import { useEffect, useRef, useState, type DragEvent, type JSX } from "react";

import type { PreparedImage, QueueImageEditReference, QueuedImagePreview, QueuedMessage } from "../shared/contract.ts";
import { call, errorMessage } from "../api/api.ts";
import { useT } from "../i18n/index.tsx";
import { ArrowUpIcon, ImageIcon, PencilIcon, TrashIcon, XIcon } from "./Icons.tsx";
import { parseUserPrompt } from "../utils/user-prompt.ts";

interface EditableImage {
	readonly key: string;
	readonly reference: QueueImageEditReference;
	readonly preview: QueuedImagePreview;
}

interface EditorState {
	readonly id: string;
	readonly text: string;
	readonly images: readonly EditableImage[];
}

export function QueuePanel({
	sessionId,
	items,
}: {
	readonly sessionId: string;
	readonly items: readonly QueuedMessage[];
}): JSX.Element {
	const t = useT();
	const [order, setOrder] = useState<readonly string[]>([]);
	const [editing, setEditing] = useState<EditorState | undefined>(undefined);
	const [busyId, setBusyId] = useState<string | undefined>(undefined);
	// 同一 tick 内连续点击时 state 尚未刷新，用 ref 兜住重复操作。
	const busyRef = useRef(false);
	const [notice, setNotice] = useState<string | undefined>(undefined);
	const [error, setError] = useState<string | undefined>(undefined);
	const [draggedId, setDraggedId] = useState<string | undefined>(undefined);

	useEffect(() => setOrder(items.map((item) => item.id)), [items]);

	const itemById = new Map(items.map((item) => [item.id, item]));
	const ordered = order.flatMap((id) => {
		const item = itemById.get(id);
		return item === undefined ? [] : [item];
	});
	for (const item of items) if (!order.includes(item.id)) ordered.push(item);

	const runItem = async (id: string, operation: () => Promise<void>, onError?: () => void): Promise<void> => {
		if (busyRef.current) return;
		busyRef.current = true;
		setBusyId(id);
		setError(undefined);
		setNotice(undefined);
		try {
			await operation();
		} catch (cause) {
			onError?.();
			setError(errorMessage(cause));
		} finally {
			busyRef.current = false;
			setBusyId(undefined);
		}
	};

	const clearQueue = (): void => {
		void runItem(
			"__clear__",
			async () => {
				await call(window.moros.chatClearQueue());
			},
			undefined,
		);
	};

	const editItem = async (id: string): Promise<void> => {
		if (busyRef.current) return;
		setError(undefined);
		try {
			const content = await call(window.moros.chatQueueItemGet(sessionId, id));
			setEditing({
				id: content.id,
				// 编辑框只回填用户正文：引用属于元数据，塞进 textarea 只会变成一串协议文本
				text: parseUserPrompt(content.text).text,
				images: content.images.map((preview) => ({
					key: preview.id,
					reference: { type: "existing", id: preview.id },
					preview,
				})),
			});
		} catch (cause) {
			setError(errorMessage(cause));
		}
	};

	const addImage = async (): Promise<void> => {
		if (editing === undefined || busyRef.current) return;
		try {
			const image = await call(window.moros.imagesPick());
			if (image === null) return;
			setEditing((current) =>
				current === undefined
					? current
					: {
							...current,
							images: [
								...current.images,
								{
									key: image.id,
									reference: { type: "prepared", id: image.id },
									preview: image as PreparedImage,
								},
							],
						},
			);
		} catch (cause) {
			setError(errorMessage(cause));
		}
	};

	const saveEdit = async (): Promise<void> => {
		if (editing === undefined || busyRef.current) return;
		busyRef.current = true;
		setBusyId(editing.id);
		setError(undefined);
		try {
			await call(
				window.moros.chatQueueItemEdit({
					sessionId,
					id: editing.id,
					text: editing.text,
					images: editing.images.map((image) => image.reference),
				}),
			);
			setEditing(undefined);
		} catch (cause) {
			setError(errorMessage(cause));
		} finally {
			busyRef.current = false;
			setBusyId(undefined);
		}
	};

	const handleDrop = (event: DragEvent<HTMLDivElement>, targetId: string): void => {
		if (busyRef.current) return;
		const sourceId = draggedId ?? event.dataTransfer.getData("text/plain");
		if (sourceId.length === 0) return;
		event.preventDefault();
		event.stopPropagation();
		setDraggedId(undefined);
		if (sourceId.length === 0 || sourceId === targetId) return;
		const queued = ordered.filter((item) => item.state === "queued");
		const sourceIndex = queued.findIndex((item) => item.id === sourceId);
		const targetIndex = queued.findIndex((item) => item.id === targetId);
		if (sourceIndex < 0 || targetIndex < 0) return;
		const reordered = [...queued];
		const [moved] = reordered.splice(sourceIndex, 1);
		if (moved === undefined) return;
		reordered.splice(targetIndex, 0, moved);
		const ids = reordered.map((item) => item.id);
		const previousOrder = ordered.map((item) => item.id);
		setOrder([...ordered.filter((item) => item.state === "sending").map((item) => item.id), ...ids]);
		void runItem(
			sourceId,
			async () => {
				await call(window.moros.chatQueueReorder(sessionId, ids));
			},
			() => setOrder(previousOrder),
		);
	};

	return (
		<section className="queue-panel" aria-label={t("排队消息")}>
			<div className="queue-panel-head">
				<strong>{t("排队消息")}</strong>
				<span>{t("共 {count} 条", { count: items.length })}</span>
				<button
					type="button"
					className="ghost-button small"
					disabled={busyId !== undefined || items.every((item) => item.state === "sending")}
					onClick={clearQueue}
				>
					{t("清空队列")}
				</button>
			</div>
			{notice === undefined ? null : <div className="queue-panel-notice">{notice}</div>}
			{error === undefined ? null : (
				<div className="queue-panel-error" role="alert">
					{error}
				</div>
			)}
			<div className="queue-list">
				{ordered.map((item, index) => (
					<div
						className={`queue-item ${item.state === "sending" ? "is-sending" : ""} ${draggedId === item.id ? "is-dragging" : ""}`}
						key={item.id}
						onDragOver={(event) => {
							if (!event.dataTransfer.types.includes("text/plain")) return;
							event.preventDefault();
							event.stopPropagation();
						}}
						onDrop={(event) => handleDrop(event, item.id)}
					>
						<button
							type="button"
							className="queue-drag-handle"
							aria-label={t("拖动以调整顺序")}
							draggable={item.state === "queued"}
							disabled={item.state !== "queued" || busyId !== undefined}
							onDragStart={(event) => {
								setDraggedId(item.id);
								event.dataTransfer.setData("text/plain", item.id);
								event.dataTransfer.effectAllowed = "move";
							}}
							onDragEnd={() => setDraggedId(undefined)}
						>
							⠿
						</button>
						<div className="queue-item-content">
							<div className="queue-item-meta">
								<span>{t("第 {index} 条", { index: index + 1 })}</span>
								{item.state === "sending" ? <span className="queue-item-state">{t("待加入当前运行")}</span> : null}
							</div>
							{item.text.length === 0 ? (
								<span className="queue-item-empty">{t("仅图片消息")}</span>
							) : (
								(() => {
									const prompt = parseUserPrompt(item.text);
									return (
										<>
											{prompt.quotes.map((quote, index) => (
												<p className="queue-item-quote" key={`${index}-${quote.slice(0, 8)}`}>
													{quote}
												</p>
											))}
											{prompt.text.length > 0 ? <p>{prompt.text}</p> : null}
										</>
									);
								})()
							)}
							{item.images.map((image) => (
								<span className="queue-item-image" key={image.id}>
									<ImageIcon size={13} />
									{image.width} × {image.height}
								</span>
							))}
						</div>
						<div className="queue-item-actions">
							<button
								className="icon-button"
								aria-label={t("编辑排队消息")}
								data-tooltip={t("编辑")}
								disabled={item.state !== "queued" || busyId !== undefined}
								onClick={() => void editItem(item.id)}
							>
								<PencilIcon size={14} />
							</button>
							<button
								className="icon-button"
								aria-label={t("立即发送排队消息")}
								data-tooltip={t("立即发送")}
								disabled={item.state !== "queued" || busyId !== undefined}
								onClick={() =>
									void runItem(item.id, async () => {
										const result = await call(window.moros.chatQueueSendNow(sessionId, item.id));
										setNotice(
											result.state === "inserted"
												? t("已加入当前运行，将在下个模型请求前发送")
												: result.state === "started"
													? t("正在立即发送")
													: t("已移到队首，将在当前回合后发送"),
										);
									})
								}
							>
								<ArrowUpIcon size={14} />
							</button>
							<button
								className="icon-button danger"
								aria-label={t("删除排队消息")}
								data-tooltip={t("删除")}
								disabled={item.state !== "queued" || busyId !== undefined}
								onClick={() =>
									void runItem(item.id, async () => call(window.moros.chatQueueItemDelete(sessionId, item.id)))
								}
							>
								<TrashIcon size={14} />
							</button>
						</div>
					</div>
				))}
				{items.length === 0 ? <div className="queue-empty">{t("没有排队消息")}</div> : null}
			</div>

			{editing === undefined ? null : (
				<div className="modal-backdrop" onClick={() => (busyId === undefined ? setEditing(undefined) : undefined)}>
					<div
						className="modal queue-edit-modal"
						role="dialog"
						aria-label={t("编辑排队消息")}
						onClick={(event) => event.stopPropagation()}
					>
						<div className="modal-head">
							<h2>{t("编辑排队消息")}</h2>
							<button
								className="icon-button"
								aria-label={t("关闭")}
								disabled={busyId !== undefined}
								onClick={() => setEditing(undefined)}
							>
								<XIcon size={16} />
							</button>
						</div>
						<div className="queue-edit-body">
							<label className="queue-edit-field">
								<span>{t("消息内容")}</span>
								<textarea
									className="form-area"
									rows={8}
									value={editing.text}
									onChange={(event) => setEditing({ ...editing, text: event.target.value })}
								/>
							</label>
							<div className="queue-edit-images">
								<div className="queue-edit-images-head">
									<span>{t("图片附件")}</span>
									<button
										className="ghost-button small"
										disabled={busyId !== undefined}
										onClick={() => void addImage()}
									>
										{t("添加图片")}
									</button>
								</div>
								{editing.images.length === 0 ? <span className="queue-edit-no-images">{t("没有图片附件")}</span> : null}
								<div className="queue-edit-image-list">
									{editing.images.map((image) => (
										<div className="queue-edit-image" key={image.key}>
											<img src={image.preview.dataUrl} alt="" />
											<span>
												{image.preview.width} × {image.preview.height}
											</span>
											<button
												className="icon-button danger"
												aria-label={t("移除图片")}
												disabled={busyId !== undefined}
												onClick={() =>
													setEditing({ ...editing, images: editing.images.filter((entry) => entry.key !== image.key) })
												}
											>
												<XIcon size={13} />
											</button>
										</div>
									))}
								</div>
							</div>
							{error === undefined ? null : <div className="inline-notice notice-error">{error}</div>}
						</div>
						<div className="modal-actions">
							<button className="ghost-button" disabled={busyId !== undefined} onClick={() => setEditing(undefined)}>
								{t("取消")}
							</button>
							<button className="primary-button" disabled={busyId !== undefined} onClick={() => void saveEdit()}>
								{busyId === editing.id ? t("保存中…") : t("保存")}
							</button>
						</div>
					</div>
				</div>
			)}
		</section>
	);
}
