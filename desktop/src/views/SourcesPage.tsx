import { useEffect, useMemo, useState, type JSX } from "react";

import type { EventRecord } from "@moros/core";
import { call } from "../api/api.ts";
import { useT } from "../i18n/index.tsx";
import { deriveSummarySources, type SummaryDetailRequest, type SummarySource } from "../utils/summary.ts";
import { ArrowLeftIcon, CopyIcon, FileIcon, GlobeIcon, LinkIcon } from "../components/Icons.tsx";

export function SourcesPage({
	events,
	summaryRequest,
}: {
	readonly events: readonly EventRecord[];
	readonly summaryRequest?: SummaryDetailRequest | undefined;
}): JSX.Element {
	const t = useT();
	const sources = useMemo(() => deriveSummarySources(events), [events]);
	const [singleId, setSingleId] = useState<string | undefined>(undefined);
	const requestNonce = summaryRequest?.nonce;

	useEffect(() => {
		if (summaryRequest === undefined) {
			setSingleId(undefined);
			return;
		}
		setSingleId(summaryRequest.mode === "single" ? summaryRequest.target : undefined);
	}, [requestNonce, summaryRequest]);

	const single = singleId === undefined ? undefined : (sources.find((source) => source.id === singleId) ?? sources[0]);
	if (single !== undefined) {
		return (
			<div className="summary-workbench">
				<div className="summary-workbench-title-row">
					<div className="summary-workbench-title-wrap">
						<div className="summary-workbench-eyebrow">
							<LinkIcon size={12} />
							<span>{t("来源 · 单个来源")}</span>
						</div>
						<h2 className="summary-workbench-title">{single.title}</h2>
						<p className="summary-workbench-subtitle">{single.url ?? single.detail}</p>
					</div>
					<button type="button" className="ghost-button small" onClick={() => setSingleId(undefined)}>
						<ArrowLeftIcon size={13} />
						{t("查看全部")}
					</button>
				</div>
				<SourceCard source={single} actions />
			</div>
		);
	}

	return (
		<div className="summary-workbench">
			<div className="summary-workbench-head">
				<div className="summary-workbench-eyebrow">
					<LinkIcon size={12} />
					<span>{t("来源")}</span>
				</div>
				<h2 className="summary-workbench-title">{t("本次会话引用的来源")}</h2>
				<p className="summary-workbench-subtitle">{t("网页搜索、抓取与网络图片都会汇总到这里；每个来源单独展示。")}</p>
			</div>
			{sources.length === 0 ? (
				<div className="page-empty">
					<LinkIcon size={20} />
					<p>{t("当前会话还没有来源")}</p>
				</div>
			) : (
				<div className="summary-source-list">
					{sources.map((source) => (
						<SourceCard key={source.id} source={source} />
					))}
				</div>
			)}
		</div>
	);
}

function SourceCard({
	source,
	actions = false,
}: {
	readonly source: SummarySource;
	readonly actions?: boolean;
}): JSX.Element {
	const t = useT();
	const open = (): void => {
		if (source.url === undefined) return;
		void call(window.moros.openExternal(source.url)).catch((error: unknown) =>
			console.error(`[moros] ${String(error)}`),
		);
	};
	const copy = (): void => {
		if (source.url === undefined) return;
		void call(window.moros.copyText(source.url)).catch((error: unknown) => console.error(`[moros] ${String(error)}`));
	};
	return (
		<article className="summary-source-card">
			<div className="summary-source-head">
				<span className="summary-source-icon" aria-hidden="true">
					{source.kind === "image" ? <FileIcon size={14} /> : <GlobeIcon size={14} />}
				</span>
				<div className="summary-source-copy">
					<div className="summary-source-title">{source.title}</div>
					{source.url === undefined ? null : <div className="summary-source-url">{source.url}</div>}
				</div>
			</div>
			{source.detail.length > 0 ? <div className="summary-source-body">{source.detail}</div> : null}
			{actions ? (
				<div className="summary-source-actions">
					<button type="button" className="ghost-button small" disabled={source.url === undefined} onClick={open}>
						<GlobeIcon size={13} />
						{t("打开来源")}
					</button>
					<button type="button" className="ghost-button small" disabled={source.url === undefined} onClick={copy}>
						<CopyIcon size={13} />
						{t("复制链接")}
					</button>
				</div>
			) : null}
		</article>
	);
}
