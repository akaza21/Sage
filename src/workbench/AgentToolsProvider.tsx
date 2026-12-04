import {
  createContext,
  useCallback,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { useWorkbenchStore } from "../app/store";
import { lazyParts } from "../features/chat/lazyParts";
import type * as NewTabChunk from "../features/browser/BrowserNewTab";
import {
  pinnedAgentChatOwner,
  usePinnedAgentChatOwner,
} from "../app/agentChatOwner";
import { keymapBinding, matchesPlatformChord } from "../domain/keymapRegistry";
import { isTauriRuntime } from "../ports/nativeInvoke";
import { usesMetaModifier } from "../ui/shortcutLabel";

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

export const AgentHeaderMenuContext = createContext<{
  close: () => void;
  returnFocus: () => void;
} | null>(null);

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

export const AgentToolsPart = lazyParts<typeof NewTabChunk>(
  () => import("../features/browser/BrowserNewTab"),
);
const KEYBOARD_TOOLS: readonly ("changes" | "files")[] = ["changes", "files"];
let launchSeq = 0;

function agentToolOwner(explicitId?: string): string | null {
  const state = useWorkbenchStore.getState();
  const owner = explicitId ?? pinnedAgentChatOwner();
  return state.project &&
    !state.projectTransitioning &&
    state.tabs.some((tab) => tab.id === owner && tab.kind === "chat")
    ? owner
    : null;
}

export function AgentToolsProvider({
  children,
  onOpenTerminal,
}: {
  children: ReactNode;
  onOpenTerminal?: () => void;
}) {
  const transitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const chatId = usePinnedAgentChatOwner();
  const [launched, setLaunched] = useState<AgentLaunch | null>(null);
  const terminalAvailable = isTauriRuntime() && Boolean(onOpenTerminal);
  const launch = useCallback(
    (tool: AgentTool | "sessionImport", explicitId?: string) => {
      // The terminal dock is the window's, as the toolbar toggle: a draft
      // can open it too.
      if (tool === "terminal") {
        if (terminalAvailable) onOpenTerminal?.();
        return;
      }
      const owner = agentToolOwner(explicitId);
      if (!owner) return;
      setLaunched({
        tool,
        chatId: owner,
        focus:
          document.activeElement instanceof HTMLElement
            ? document.activeElement
            : null,
        seq: ++launchSeq,
      });
    },
    [onOpenTerminal, terminalAvailable],
  );
  useEffect(() => {
    const keyDown = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        document.querySelector("dialog[open]")
      )
        return;
      const apple = usesMetaModifier();
      const tool = KEYBOARD_TOOLS.find((candidate) =>
        matchesPlatformChord(keymapBinding(`agent.${candidate}`), event, apple),
      );
      if (!tool) return;
      event.preventDefault();
      launch(tool);
    };
    const onAgentCommand = (event: Event) => {
      if (!(event instanceof CustomEvent)) return;
      if (event.detail === "changes" || event.detail === "files") {
        launch(event.detail);
      }
    };
    window.addEventListener("keydown", keyDown);
    window.addEventListener("sage:agent-command", onAgentCommand);
    return () => {
      window.removeEventListener("keydown", keyDown);
      window.removeEventListener("sage:agent-command", onAgentCommand);
    };
  }, [launch]);
  const chatAvailable = Boolean(chatId) && !transitioning;
  // Stable context avoids unrelated header/New-tab renders.
  const value = useMemo(
    () => ({ launch, chatAvailable, terminalAvailable }),
    [launch, chatAvailable, terminalAvailable],
  );
  return (
    <AgentToolsContext value={value}>
      {children}
      {launched ? (
        <AgentToolsPart
          part="AgentToolHost"
          key={launched.seq}
          launch={launched}
          fallback={
            <p role="status" className="load-delay">
              Loading chat resources…
            </p>
          }
        />
      ) : null}
    </AgentToolsContext>
  );
}
