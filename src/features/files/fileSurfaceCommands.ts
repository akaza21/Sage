import {
  formatKeymapChords,
  keymapBinding,
  matchesPlatformChord,
} from "../../domain/keymapRegistry";
import { usesMetaModifier } from "../../ui/shortcutLabel";

export interface FileSurfaceCommandActions {
  previewing: boolean;
  findOpen: boolean;
  goToOpen: boolean;
  closePreview: () => void;
  closeFind: () => void;
  closeGoToLine: () => void;
  openFind: () => void;
  openReplace: () => void;
  moveFind: (direction: 1 | -1) => void;
  openGoToLine: () => void;
  goToLocalSymbol: () => void;
  save: () => void;
}

/** Replace is Command+Option+F on macOS because Command+H hides the app. */
export function handleFileSurfaceCommandKey(
  event: {
    key: string;
    code?: string;
    altKey: boolean;
    ctrlKey: boolean;
    metaKey: boolean;
    shiftKey: boolean;
    preventDefault: () => void;
  },
  actions: FileSurfaceCommandActions,
  apple: boolean = usesMetaModifier(),
): boolean {
  const matches = (id: string) =>
    matchesPlatformChord(keymapBinding(id), event, apple);
  if (event.key === "Escape") {
    const close = actions.previewing
      ? actions.closePreview
      : actions.goToOpen
        ? actions.closeGoToLine
        : actions.findOpen
          ? actions.closeFind
          : null;
    if (!close) return false;
    event.preventDefault();
    close();
    return true;
  }
  if (matches("save")) {
    event.preventDefault();
    actions.save();
    return true;
  }
  const cmds: ReadonlyArray<readonly [string, () => void]> = [
    ["goToSymbol", actions.goToLocalSymbol],
    ["find", actions.openFind],
    ["replace", actions.openReplace],
    ["findNext", () => actions.moveFind(1)],
    ["findPrevious", () => actions.moveFind(-1)],
    ["goToLine", actions.openGoToLine],
  ];
  for (const [id, run] of cmds) {
    if (!matches(id)) continue;
    event.preventDefault();
    if (!actions.previewing) run();
    return true;
  }
  return false;
}

export function unsavedState(apple: boolean) {
  const [chord] = formatKeymapChords(keymapBinding("save"), apple);
  return {
    label: `Unsaved · ${chord}`,
    accessibleLabel: `Unsaved changes. Press ${apple ? "Command" : "Control"} plus S to save.`,
  };
}
