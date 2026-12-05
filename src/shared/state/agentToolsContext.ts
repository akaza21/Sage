import { createContext } from "react";

export type AgentTool = "changes" | "terminal" | "files" | "sideChat";

export const AgentToolsContext = createContext<{
  launch: (tool: AgentTool | "sessionImport", chatId?: string) => void;
  chatAvailable: boolean;
  terminalAvailable: boolean;
}>({
  launch: () => undefined,
  chatAvailable: false,
  terminalAvailable: false,
});
