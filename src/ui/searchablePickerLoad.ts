import type * as PopoverChunk from "./SearchablePickerPopover";

export const SEARCHABLE_PICKER_MAX_CANDIDATES = 500;

let Popover: typeof PopoverChunk.SearchablePickerPopover | null = null;
let pending: Promise<void> | null = null;
const listeners = new Set<() => void>();
export const loadedSearchablePickerPopover = () => Popover;
export function subscribeSearchablePicker(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}
export function preloadSearchablePicker(): Promise<void> {
  return (pending ??= import("./SearchablePickerPopover").then(
    (chunk) => {
      Popover = chunk.SearchablePickerPopover;
      for (const listener of listeners) listener();
    },
    (error: unknown) => {
      pending = null;
      throw error;
    },
  ));
}
