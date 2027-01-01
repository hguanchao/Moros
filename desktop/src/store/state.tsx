import { createContext, useContext, useReducer, type Dispatch, type JSX, type ReactNode } from "react";

import { initialState, reducer, type Action, type AppState } from "./reducer.ts";

export * from "./reducer.ts";

interface AppContextValue {
	readonly state: AppState;
	readonly dispatch: Dispatch<Action>;
}

const AppContext = createContext<AppContextValue | undefined>(undefined);

/** 应用级状态 Provider：状态机在 reducer.ts，这里只提供 React 绑定。 */
export function AppProvider({ children }: { readonly children: ReactNode }): JSX.Element {
	const [state, dispatch] = useReducer(reducer, initialState);
	return <AppContext.Provider value={{ state, dispatch }}>{children}</AppContext.Provider>;
}

export function useApp(): AppContextValue {
	const value = useContext(AppContext);
	if (value === undefined) throw new Error("useApp must be used inside AppProvider");
	return value;
}
