import type { MouseEvent } from "react";
import { recentEditorFiles } from "../app/editor/editorHistory";
import { useWorkbenchStore } from "../app/store";
import { formatKeymapChords, keymapBinding } from "../domain/keymapRegistry";
import {
  openCommandPalette,
  openQuickOpen,
  recentFiles,
} from "../features/quickOpen/quickOpenState";
import { SageMark } from "../ui/leanIconCore";
import { Command, Files, MessageSquare, Search } from "../ui/leanIcons";
import { usesMetaModifier } from "../ui/shortcutLabel";

export function EditorWelcome({ onOpenAgent }: { onOpenAgent: () => void }) {
  const project = useWorkbenchStore((s) => s.project);
  const { setSidebarView, openFile, openSettings } =
    useWorkbenchStore.getState();
  const apple = usesMetaModifier();
  const chord = (id: string) => formatKeymapChords(keymapBinding(id), apple)[0];

  const browseFiles = (event: MouseEvent<HTMLButtonElement>) => {
    const button = event.currentTarget;
    setSidebarView("explorer");
    const focusTree = (frames: number) => {
      const a = document.activeElement;
      if (a && a !== button && a !== document.body && !a.matches(".sidebar"))
        return;
      const tree = document.querySelector(
        '[role="tree"][aria-label="Project files"]',
      );
      const target =
        tree?.querySelector<HTMLElement>(
          ".tree__row--selected:not(:disabled)",
        ) ??
        tree?.querySelector<HTMLElement>('[role="treeitem"]:not(:disabled)') ??
        (frames > 0 ? null : tree?.querySelector<HTMLElement>("button"));
      if (target) target.focus();
      else if (frames > 0) requestAnimationFrame(() => focusTree(frames - 1));
    };
    requestAnimationFrame(() => focusTree(30));
  };

  const recent = project
    ? ((r) => (r.length ? r : recentFiles(project.id).slice(0, 5)))(
        recentEditorFiles(project.id, 5),
      )
    : [];

  const actions = [
    ["Browse files", Files, "toggleSidebar", browseFiles],
    ["Quick Open file", Search, "quickOpen", openQuickOpen],
    ["Command Palette", Command, "commandPalette", openCommandPalette],
    ["Switch to Agent", MessageSquare, "toggleWindowMode", onOpenAgent],
  ] as const;

  return (
    <section className="editor-welcome" aria-label="Editor welcome">
      <SageMark className="editor-welcome__mark" />
      <div className="editor-welcome__actions">
        {actions.map(([label, Icon, key, onClick]) => (
          <button key={key} type="button" onClick={onClick}>
            <Icon size={16} aria-hidden="true" />
            <span>{label}</span>
            <kbd aria-hidden="true">{chord(key)}</kbd>
          </button>
        ))}
      </div>
      {recent.length > 0 ? (
        <div className="editor-welcome__recent" aria-label="Recent files">
          <h4 className="editor-welcome__recent-heading">Recent</h4>
          <ul className="editor-welcome__recent-list">
            {recent.map((r) => (
              <li key={`${r.rootId}:${r.relativePath}`}>
                <button
                  type="button"
                  className="editor-welcome__recent-item"
                  title={r.relativePath}
                  onClick={() => void openFile(r)}
                >
                  <span className="editor-welcome__recent-name">
                    {r.relativePath.split("/").pop() ?? r.relativePath}
                  </span>
                  <span className="editor-welcome__recent-path">
                    {r.relativePath}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      <p>
        Use{" "}
        <button
          type="button"
          className="editor-welcome__settings-link"
          onClick={() => void openSettings("appearance")}
        >
          Settings
        </button>{" "}
        <kbd aria-hidden="true">{chord("openSettings")}</kbd> to tune how every
        file is displayed.
      </p>
    </section>
  );
}
