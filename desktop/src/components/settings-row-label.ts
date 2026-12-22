import { createContext, useContext } from "react";

/**
 * 设置行标签的 id：SettingsRow 生成并向下提供，Dropdown / Toggle / 输入控件
 * 用它作为 aria-labelledby，读屏不会只念“深色”而漏掉“颜色主题”。
 */
export const SettingsRowLabelContext = createContext<string | undefined>(undefined);

export function useSettingsRowLabel(): string | undefined {
	return useContext(SettingsRowLabelContext);
}
