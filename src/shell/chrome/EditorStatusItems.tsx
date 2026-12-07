import { useEditorCaretStore } from "../../app/editor/editorCaretStore";
import { useEditorSettingsStore } from "../../app/editor/editorSettingsStore";
import { useWorkbenchStore } from "../../app/store";
import { caretStatusLabel } from "../../app/editor/editorCaretStore";

/** Editor-only subscriptions live with their visible status items. */
export function EditorStatusItems() {
  const tabSize = useEditorSettingsStore(
    (state) => state.settings["editor.tabSize"],
  );
  const insertSpaces = useEditorSettingsStore(
    (state) => state.settings["editor.insertSpaces"],
  );
  const caretLabel = caretStatusLabel(
    useEditorCaretStore((state) => state.caret),
  );
  const lineEnding = useWorkbenchStore((state) => {
    const tab = state.tabs.find((item) => item.id === state.activeTabId);
    return tab?.kind === "file" && state.activeEditor?.phase === "ready"
      ? state.activeEditor.document.lineEnding
      : null;
  });
  return (
    <>
      {caretLabel ? (
        <button
          className="status-bar__button"
          type="button"
          title="Caret position"
          aria-label={`Go to Line (${caretLabel})`}
          onClick={() =>
            window.dispatchEvent(new CustomEvent("sage:open-go-to-line"))
          }
        >
          {caretLabel}
        </button>
      ) : null}
      <span title="Indentation">
        {insertSpaces ? "Spaces" : "Tabs"}: {tabSize}
      </span>
      {lineEnding !== null ? <span title="Encoding">UTF-8</span> : null}
      {lineEnding && lineEnding !== "none" ? (
        <span title="End of line sequence">{lineEnding.toUpperCase()}</span>
      ) : null}
    </>
  );
}

export default EditorStatusItems;
