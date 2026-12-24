/** 规范化 Google Generative Language API 的 Base URL，保证落在 `/v1beta`。 */
export declare function googleBaseUrl(baseUrl: string): string;
/** 把用户填写或上游返回的模型 ID 规范为 Google API 使用的 `models/{id}`。 */
export declare function googleModelId(model: string): string;
