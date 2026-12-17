/** 规范化 Google Generative Language API 的 Base URL，保证落在 `/v1beta`。 */
export function googleBaseUrl(baseUrl: string): string {
	const base = baseUrl.trim().replace(/\/+$/, "");
	if (base.endsWith("/v1beta/models")) return base.slice(0, -"/models".length);
	if (base.endsWith("/models")) return `${base.slice(0, -"/models".length)}/v1beta`;
	if (base.endsWith("/v1beta")) return base;
	return `${base}/v1beta`;
}

/** 把用户填写或上游返回的模型 ID 规范为 Google API 使用的 `models/{id}`。 */
export function googleModelId(model: string): string {
	const trimmed = model.trim().replace(/^models\//, "");
	return `models/${trimmed}`;
}
