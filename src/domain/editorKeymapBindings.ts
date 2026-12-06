import { keymapChord, type KeymapBinding } from "./keymapRegistry";

export type DescribedKeymapBinding = KeymapBinding & { description: string };

const ed = (
  id: string,
  label: string,
  key: string,
  mods: Parameters<typeof keymapChord>[4],
  description: string,
  apple?: NonNullable<Parameters<typeof keymapChord>[5]>["apple"],
) =>
  keymapChord(`editor.${id}`, label, "Editor", key, mods, {
    description,
    apple,
  });

export const EDITOR_EDITING_BINDINGS: readonly DescribedKeymapBinding[] =
  Object.freeze([
    ed(
      "indent",
      "Indent lines",
      "tab",
      "faf",
      "Tab indents the selected lines and Shift+Tab outdents them. Press Esc, then Tab, to move focus out of the editor.",
    ),
    ed(
      "selectNextOccurrence",
      "Add next occurrence",
      "d",
      "rff",
      "Selects the next copy of the selected text as well.",
    ),
    ed(
      "selectAllOccurrences",
      "Select all occurrences",
      "l",
      "rrf",
      "Selects every occurrence of the current selection.",
    ),
    ed(
      "addCursorAbove",
      "Add cursor above",
      "arrowup",
      "rfr",
      "Adds a cursor on the line above.",
    ),
    ed(
      "addCursorBelow",
      "Add cursor below",
      "arrowdown",
      "rfr",
      "Adds a cursor on the line below.",
    ),
    ed(
      "moveLineUp",
      "Move line up",
      "arrowup",
      "ffr",
      "Moves the current line or selection up one line.",
    ),
    ed(
      "moveLineDown",
      "Move line down",
      "arrowdown",
      "ffr",
      "Moves the current line or selection down one line.",
    ),
    ed(
      "copyLineUp",
      "Copy line up",
      "arrowup",
      "frr",
      "Duplicates the current line or selection above.",
    ),
    ed(
      "copyLineDown",
      "Copy line down",
      "arrowdown",
      "frr",
      "Duplicates the current line or selection below.",
    ),
    ed(
      "deleteLine",
      "Delete line",
      "k",
      "rrf",
      "Deletes the current line or selected lines.",
    ),
    ed(
      "toggleLineComment",
      "Toggle line comment",
      "/",
      "rff",
      "Comments or uncomments the selected lines.",
    ),
    ed(
      "toggleBlockComment",
      "Toggle block comment",
      "a",
      "frr",
      "Wraps the selection in a block comment, or removes it.",
    ),
    ed("fold", "Fold", "[", "rrf", "Collapses the block at the cursor.", {
      shift: "forbidden",
      alt: "required",
    }),
    ed(
      "unfold",
      "Unfold",
      "]",
      "rrf",
      "Expands the folded block at the cursor.",
      { shift: "forbidden", alt: "required" },
    ),
  ]);

const findToggle = (id: string, label: string, key: string) =>
  keymapChord(`find.${id}`, label, "Editor", key, "ffr", {
    description: `Switches ${label} while the find bar has focus.`,
    apple: { ctrlOrMeta: "required", shift: "forbidden", alt: "required" },
  });

export const FIND_BAR_BINDINGS: readonly DescribedKeymapBinding[] =
  Object.freeze([
    findToggle("toggleCase", "Match case", "c"),
    findToggle("toggleWholeWord", "Match whole word", "w"),
    findToggle("toggleRegex", "Use regular expression", "r"),
    keymapChord("find.replaceAll", "Replace all", "Editor", "enter", "rfr", {
      description:
        "Replaces every match in one step, which one undo reverses. Enter in the replace box replaces the current match.",
      apple: { shift: "forbidden", alt: "forbidden" },
    }),
  ]);
