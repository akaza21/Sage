import { readWorkbenchNavigationSnapshot } from "../../app/workbenchReads";
import type { WorkbenchWindowMode } from "../../shared/state/workbenchWindowMode";
import { highlightRuns, shortcutKeys } from "./quickOpenDomain";

export function Highlighted({
  text,
  offset,
  positions,
}: {
  text: string;
  offset: number;
  positions: readonly number[];
}) {
  return highlightRuns(text, offset, positions).map((run, index) =>
    run.matched ? (
      <span key={index} className="quick-open__match">
        {run.text}
      </span>
    ) : (
      run.text
    ),
  );
}

export function focusBack(
  previous: Element | null,
  windowMode: WorkbenchWindowMode = "editor",
) {
  const target =
    previous instanceof HTMLElement &&
    previous !== document.body &&
    previous.isConnected
      ? previous
      : document.querySelector<HTMLElement>(
          windowMode === "agent" ? ".composer textarea" : ".cm-content",
        );
  target?.focus();
}

export function activeFile() {
  const { tabs, activeTabId } = readWorkbenchNavigationSnapshot();
  const tab = tabs.find((item) => item.id === activeTabId);
  return tab?.kind === "file" ? tab.resource : undefined;
}

export const REFRESH_RETRY_MS = 150;
export const MAX_REFRESH_RETRIES = 40;
export const COMMAND_FOCUS_GRACE_MS = 150;
export const INDEXING_DELAY_MS = 120;

export const requestKey = (projectId: string, epoch: number, query: string) =>
  `${projectId}\u0000${epoch}\u0000${query}`;

export const matchKey = (match: { rootId: string; relativePath: string }) =>
  `${match.rootId}:${match.relativePath}`;

/** The outer <kbd> is the whole combination, so it reads as one "Ctrl+Shift+P". */
export function ShortcutKeys({ label }: { label: string }) {
  const keys = shortcutKeys(label);
  return (
    <kbd className="quick-open__shortcut" aria-label={label}>
      {keys.map((key, index) => (
        <span key={index} className="quick-open__shortcut-part">
          {index > 0 ? (
            <span className="quick-open__shortcut-plus" aria-hidden="true">
              +
            </span>
          ) : null}
          <kbd className="keycap">{key}</kbd>
        </span>
      ))}
    </kbd>
  );
}
