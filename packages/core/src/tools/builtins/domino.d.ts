// 包内声明使用未加作用域的模块名 domino。
declare module "@mixmark-io/domino" {
	export function createDocument(html: string): Document;
}
