import {
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useRef,
  type RefObject,
} from "react";

import { X } from "../../ui/leanIcons";

export function BrowserFindControls({
  findField,
  findText,
  onFindTextChange,
  onFind,
  onClose,
}: {
  findField: RefObject<HTMLInputElement | null>;
  findText: string;
  onFindTextChange: (value: string) => void;
  onFind: (action: "start" | "previous" | "next" | "stop") => void;
  onClose: () => void;
}) {
  const last = useRef("");
  const run = useEffectEvent(onFind);
  useLayoutEffect(() => findField.current?.focus(), [findField]);
  useEffect(() => {
    if (!findText) {
      if (last.current) run("stop");
      last.current = "";
      return;
    }
    const id = setTimeout(() => {
      if (last.current !== findText) run(((last.current = findText), "start"));
    }, 150);
    return () => clearTimeout(id);
  }, [findText]);
  return (
    <form
      className="browser-surface__find"
      onSubmit={(e) => {
        e.preventDefault();
        if (findText)
          onFind(
            last.current === findText
              ? "next"
              : ((last.current = findText), "start"),
          );
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          onClose();
        } else if (
          e.key === "Enter" &&
          e.shiftKey &&
          findText &&
          last.current === findText
        ) {
          e.preventDefault();
          onFind("previous");
        }
      }}
    >
      <input
        ref={findField}
        aria-label="Find text"
        placeholder="Find in page…"
        value={findText}
        maxLength={256}
        onChange={(event) => onFindTextChange(event.target.value)}
      />
      <button type="submit" disabled={!findText}>
        Find
      </button>
      <button
        type="button"
        aria-label="Previous match"
        disabled={!findText}
        onClick={() => onFind("previous")}
      >
        ↑
      </button>
      <button
        type="button"
        aria-label="Next match"
        disabled={!findText}
        onClick={() => onFind("next")}
      >
        ↓
      </button>
      <button type="button" aria-label="Close find" onClick={onClose}>
        <X size={16} aria-hidden="true" />
      </button>
    </form>
  );
}
