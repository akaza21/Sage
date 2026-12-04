import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import {
  FileDiff,
  FileText,
  Globe2,
  MoreHorizontal,
  TerminalSquare,
} from "../../ui/leanIcons";
import { CirclePlus, Folders } from "../../ui/leanIconNodesLazy";
import { formatKeymapChords, keymapBinding } from "../../domain/keymapRegistry";
import type { AgentTool } from "../../workbench/AgentToolsProvider";
import { MenuPopover } from "../../ui/MenuPopover";
import type { BrowserSuggestedSites } from "./browserSuggestions";
import { BrowserFavicon } from "./browserFavicon";
import "./BrowserNewTab.css";
import { useWorkbenchStore } from "../../app/store";
import { usePinnedAgentChatOwner } from "../../app/agentChatOwner";
import { useSideChatState } from "../../workbench/sideChatState";
export { AgentToolHost } from "../../workbench/AgentToolPanel";

type NewTabProps = {
  suggestions: BrowserSuggestedSites;
  children?: ReactNode;
  onNavigate: (url: string) => void;
  onNewTab: () => void;
  onOpenArtifacts?: () => void;
  artifactsCount?: number;
  onTool: (tool: AgentTool) => void;
  chatAvailable: boolean;
  /** Defaults to whether this Chat has a selected answer or a side chat. */
  sideChatAvailable?: boolean;
  terminalAvailable: boolean;
  /** The pane launcher disables New page at the browser tab cap. */
  newPageDisabled?: boolean;
};

export function BrowserNewTab({
  suggestions,
  children,
  onNavigate,
  onNewTab,
  onOpenArtifacts,
  artifactsCount = 0,
  onTool,
  chatAvailable,
  sideChatAvailable,
  terminalAvailable,
  newPageDisabled = false,
}: NewTabProps) {
  const toolsId = useId();
  const suggestedId = useId();
  const terminalMenuId = useId();
  const terminalTrigger = useRef<HTMLButtonElement>(null);
  const [terminalMenu, setTerminalMenu] = useState(false);
  const apple = /Mac|iPhone|iPad/.test(navigator.platform);
  const sideChat = useSideChatAvailable(chatAvailable);
  const tools = [
    ["changes", "Changes", FileDiff, chatAvailable],
    ["terminal", "Terminal", TerminalSquare, terminalAvailable],
    ["files", "Files", Folders, chatAvailable],
    [
      "sideChat",
      "Side chat",
      CirclePlus,
      chatAvailable && (sideChatAvailable ?? sideChat),
    ],
  ] as const;
  return (
    <div className="browser-new-tab">
      <section aria-labelledby={toolsId}>
        <h2 id={toolsId}>Tools</h2>
        <div className="browser-new-tab__tools">
          {tools.map(([tool, label, Icon, available]) => {
            const binding = keymapBinding(`agent.${tool}`);
            const ariaShortcut = [false, true]
              .map((mac) =>
                formatKeymapChords(binding, mac)[0].replace(
                  mac ? "Cmd" : "Ctrl",
                  mac ? "Meta" : "Control",
                ),
              )
              .join(" ");
            return (
              <div className="browser-new-tab__tool" key={tool}>
                <button
                  type="button"
                  aria-label={label}
                  aria-keyshortcuts={ariaShortcut}
                  disabled={!available}
                  title={
                    available
                      ? undefined
                      : !chatAvailable
                        ? "Open a chat in Agent mode first"
                        : tool === "sideChat"
                          ? "Select an answer or open a side chat first"
                          : "Terminal requires the desktop app"
                  }
                  onMouseDown={
                    tool === "sideChat"
                      ? (event) => event.preventDefault()
                      : undefined
                  }
                  onClick={() => onTool(tool)}
                >
                  <Icon size={14} aria-hidden="true" />
                  <span>{label}</span>
                  <kbd aria-hidden="true">
                    {formatKeymapChords(binding, apple)[0]}
                  </kbd>
                </button>
                {tool === "terminal" ? (
                  <button
                    ref={terminalTrigger}
                    className="browser-new-tab__terminal-more"
                    type="button"
                    aria-label="Terminal options"
                    aria-haspopup="menu"
                    aria-controls={terminalMenuId}
                    aria-expanded={terminalMenu}
                    disabled={!available}
                    onClick={() => setTerminalMenu((open) => !open)}
                  >
                    <MoreHorizontal size={14} aria-hidden="true" />
                  </button>
                ) : null}
              </div>
            );
          })}
          <button
            type="button"
            disabled={!chatAvailable || !onOpenArtifacts}
            title={
              chatAvailable && onOpenArtifacts
                ? "View docs, diagrams, and HTML artifacts for this chat"
                : "Open a chat in Agent mode first"
            }
            onClick={onOpenArtifacts}
          >
            <FileText size={14} aria-hidden="true" />
            <span>Artifacts</span>
            {artifactsCount > 0 ? (
              <kbd aria-hidden="true">{artifactsCount}</kbd>
            ) : null}
          </button>
          <button
            type="button"
            disabled={newPageDisabled}
            title="Open a live in-app browser tab"
            onClick={onNewTab}
          >
            <Globe2 size={14} aria-hidden="true" />
            Browser tab
          </button>
        </div>
      </section>
      <MenuPopover
        id={terminalMenuId}
        open={terminalMenu}
        triggerRef={terminalTrigger}
        ariaLabel="Terminal options"
        onDismiss={() => setTerminalMenu(false)}
      >
        <button
          type="button"
          role="menuitem"
          className="menu-item"
          onClick={() => {
            setTerminalMenu(false);
            onTool("terminal");
          }}
        >
          Open terminal dock
        </button>
      </MenuPopover>
      {children}
      {!children && suggestions.length > 0 ? (
        <section aria-labelledby={suggestedId}>
          <h2 id={suggestedId}>Suggested</h2>
          <div className="browser-new-tab__suggestions">
            {suggestions.slice(0, 4).map(({ url, title, favicon }) => (
              <button
                key={url}
                type="button"
                title={title?.trim() || new URL(url).host}
                onClick={() => onNavigate(url)}
              >
                <span aria-hidden="true">
                  <BrowserFavicon
                    key={favicon ?? ""}
                    value={favicon}
                    fallback="◎"
                  />
                </span>
                {title?.trim() || new URL(url).host}
              </button>
            ))}
          </div>
        </section>
      ) : null}
    </div>
  );
}

export function useSideChatAvailable(chatAvailable: boolean) {
  const projectId = useWorkbenchStore((state) => state.project?.id);
  const chatId = usePinnedAgentChatOwner();
  const sides = useSideChatState((state) => state.sides);
  const [selectedChat, setSelectedChat] = useState(selectedAnswerChat);
  useEffect(() => {
    const selectionChanged = () => setSelectedChat(selectedAnswerChat());
    document.addEventListener("selectionchange", selectionChanged);
    return () =>
      document.removeEventListener("selectionchange", selectionChanged);
  }, []);
  return (
    chatAvailable &&
    (selectedChat === chatId ||
      sides.some(
        (side) =>
          side.projectId === projectId &&
          (side.parentChatId === chatId || side.id === chatId),
      ))
  );
}

function selectedAnswerChat(): string | null {
  const selection = window.getSelection();
  const pane =
    selection?.anchorNode?.parentElement?.closest<HTMLElement>(
      "[data-chat-id]",
    );
  const answer = selection?.anchorNode?.parentElement?.closest(
    "[data-selectable-answer]",
  );
  const endAnswer = selection?.focusNode?.parentElement?.closest(
    "[data-selectable-answer]",
  );
  return selection && !selection.isCollapsed && answer && answer === endAnswer
    ? (pane?.dataset.chatId ?? null)
    : null;
}
