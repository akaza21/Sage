import { createContext } from "react";

export type AgentTool = "changes" | "terminal" | "files" | "sideChat";

export type AgentToolLaunch = {
  tool: Exclude<AgentTool, "terminal">;
  chatId: string;
  focus: HTMLElement | null;
  seq: number;
};

export type AgentLaunch =
  AgentToolLaunch | (Omit<AgentToolLaunch, "tool"> & { tool: "sessionImport" });

export type AgentToolRequest = {
  tool: "changes" | "files";
  projectId: string;
  chatId: string;
  generation: number;
};

export const AgentToolsContext = createContext<{
  launch: (tool: AgentTool | "sessionImport", chatId?: string) => void;
  chatAvailable: boolean;
  terminalAvailable: boolean;
}>({
  launch: () => undefined,
  chatAvailable: false,
  terminalAvailable: false,
});
