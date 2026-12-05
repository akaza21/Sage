import { useId, useRef, useState, type ReactNode } from "react";
import {
  FileDiff,
  FileText,
  Globe2,
  MoreHorizontal,
  TerminalSquare,
} from "../../ui/leanIcons";
import { Folders } from "../../ui/leanIconNodesLazy";
import { formatKeymapChords, keymapBinding } from "../../domain/keymapRegistry";
import type { AgentTool } from "../../shared/state/agentToolsContext";
import { MenuPopover } from "../../ui/MenuPopover";
import type { BrowserSuggestedSites } from "./browserSuggestions";
import { BrowserFavicon } from "./browserFavicon";
import "./BrowserNewTab.css";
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
  terminalAvailable,
  newPageDisabled = false,
}: NewTabProps) {
  const toolsId = useId();
  const suggestedId = useId();
  const terminalMenuId = useId();
  const terminalTrigger = useRef<HTMLButtonElement>(null);
  const [terminalMenu, setTerminalMenu] = useState(false);
  const apple = /Mac|iPhone|iPad/.test(navigator.platform);
  const tools = [
    ["changes", "Changes", FileDiff, chatAvailable, "Open a chat first"],
    ["files", "Files", Folders, chatAvailable, "Open a chat first"],
    [
      "terminal",
      "Terminal",
      TerminalSquare,
      terminalAvailable,
      "Desktop app only",
    ],
  ] as const;
  return (
    <div className="browser-new-tab">
      <section aria-labelledby={toolsId}>
        <h2 id={toolsId}>Tools</h2>
        <div className="browser-new-tab__tools">
          {tools.map(([tool, label, Icon, available, disabledReason]) => {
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
                  title={available ? undefined : disabledReason}
                  onClick={() => onTool(tool)}
                >
                  <Icon size={14} aria-hidden="true" />
                  <span>
                    <span>{label}</span>
                    {!available ? <small>{disabledReason}</small> : null}
                  </span>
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
            aria-label="Artifacts"
            disabled={!chatAvailable || !onOpenArtifacts}
            title={
              chatAvailable && onOpenArtifacts
                ? "View docs, diagrams, and HTML artifacts for this chat"
                : !chatAvailable
                  ? "Open a chat first"
                  : "No artifacts yet"
            }
            onClick={onOpenArtifacts}
          >
            <FileText size={14} aria-hidden="true" />
            <span>
              <span>Artifacts</span>
              {!chatAvailable || !onOpenArtifacts ? (
                <small>
                  {!chatAvailable ? "Open a chat first" : "No artifacts yet"}
                </small>
              ) : null}
            </span>
            {artifactsCount > 0 ? (
              <kbd aria-hidden="true">{artifactsCount}</kbd>
            ) : null}
          </button>
          <button
            type="button"
            aria-label="Browser tab"
            disabled={newPageDisabled}
            title={
              newPageDisabled
                ? "Browser tab limit (64)"
                : "Open a live in-app browser tab"
            }
            onClick={onNewTab}
          >
            <Globe2 size={14} aria-hidden="true" />
            <span>
              <span>Browser tab</span>
              {newPageDisabled ? <small>Browser tab limit (64)</small> : null}
            </span>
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
