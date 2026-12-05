/**
 * Esc then Tab still leaves the editor: CodeMirror frees Tab for 2 s after Escape.
 * CodeMirror's own fold gutter and match highlighter redo their work on every
 * change, doubling a keystroke's cost in a large File.
 */
import { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import {
  addCursorAbove,
  addCursorBelow,
  copyLineDown,
  copyLineUp,
  deleteLine,
  indentLess,
  indentMore,
  insertTab,
  moveLineDown,
  moveLineUp,
  toggleBlockComment,
  toggleComment,
} from "@codemirror/commands";
import {
  bracketMatching,
  codeFolding,
  foldable,
  foldCode,
  foldedRanges,
  foldEffect,
  indentOnInput,
  language,
  syntaxTree,
  unfoldCode,
  unfoldEffect,
} from "@codemirror/language";
import {
  highlightSelectionMatches,
  selectNextOccurrence,
  selectSelectionMatches,
} from "@codemirror/search";
import {
  Compartment,
  EditorState,
  Prec,
  RangeSetBuilder,
  StateEffect,
  RangeSet,
  type Extension,
  type StateEffectType,
} from "@codemirror/state";
import {
  crosshairCursor,
  Decoration,
  drawSelection,
  dropCursor,
  EditorView,
  gutter,
  GutterMarker,
  highlightSpecialChars,
  keymap,
  rectangularSelection,
  scrollPastEnd,
  ViewPlugin,
  type DecorationSet,
  type KeyBinding,
  type ViewUpdate,
} from "@codemirror/view";

import { useEditorSettingsStore } from "../../app/editorSettingsStore";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import type { EditorEditing } from "./editorAppearance";

/** Inserts indentation at collapsed carets and indents lines when text is selected. */
function indentOrInsertTab(view: EditorView): boolean {
  if (view.state.readOnly) return false;
  const hasSelection = view.state.selection.ranges.some(
    (range) => !range.empty,
  );
  return hasSelection ? indentMore(view) : insertTab(view);
}

const editingKey = (
  id: string,
  key: string,
  run: KeyBinding["run"],
  extra?: Partial<KeyBinding>,
): KeyBinding & { id: string; key: string } => ({
  id,
  key,
  run,
  preventDefault: true,
  ...extra,
});

/** A test keeps these chords equal to `EDITOR_EDITING_BINDINGS`. */
export const EDITING_KEYS: readonly (KeyBinding & {
  id: string;
  key: string;
})[] = [
  editingKey("editor.indent", "Tab", indentOrInsertTab, { shift: indentLess }),
  editingKey("editor.selectNextOccurrence", "Mod-d", selectNextOccurrence),
  editingKey(
    "editor.selectAllOccurrences",
    "Mod-Shift-l",
    selectSelectionMatches,
  ),
  editingKey("editor.addCursorAbove", "Mod-Alt-ArrowUp", addCursorAbove),
  editingKey("editor.addCursorBelow", "Mod-Alt-ArrowDown", addCursorBelow),
  editingKey("editor.moveLineUp", "Alt-ArrowUp", moveLineUp),
  editingKey("editor.moveLineDown", "Alt-ArrowDown", moveLineDown),
  editingKey("editor.copyLineUp", "Shift-Alt-ArrowUp", copyLineUp),
  editingKey("editor.copyLineDown", "Shift-Alt-ArrowDown", copyLineDown),
  editingKey("editor.deleteLine", "Mod-Shift-k", deleteLine),
  editingKey("editor.toggleLineComment", "Mod-/", toggleComment),
  editingKey("editor.toggleBlockComment", "Shift-Alt-a", toggleBlockComment),
  editingKey("editor.fold", "Mod-Shift-[", foldCode, { mac: "Mod-Alt-[" }),
  editingKey("editor.unfold", "Mod-Shift-]", unfoldCode, { mac: "Mod-Alt-]" }),
];

/**
 * On macOS Shift+Option+A types "Å", and CodeMirror matches Option chords by
 * the typed character, so the block comment chord goes by the physical key.
 */
const macBlockComment: KeyBinding = {
  any: (view, event) => {
    const chord =
      event.code === "KeyA" &&
      event.shiftKey &&
      event.altKey &&
      !event.metaKey &&
      !event.ctrlKey &&
      usesMetaModifier();
    // Handled even without block comment syntax, so "Å" is never typed.
    if (chord) toggleBlockComment(view);
    return chord;
  },
};

const toggleWordWrapKey: KeyBinding = {
  any: (_view, event) => {
    const match =
      event.code === "KeyZ" &&
      event.altKey &&
      !event.shiftKey &&
      !event.metaKey &&
      !event.ctrlKey;
    if (!match) return false;
    const store = useEditorSettingsStore.getState();
    store.setSettings({
      "editor.wordWrap": !store.settings["editor.wordWrap"],
    });
    return true;
  },
};

/** Debounce delay before recomputing folding ranges after typing pauses. */
export const FOLD_ARROW_DELAY_MS = 200;
/** Debounce delay before highlighting matching symbol occurrences. */
export const OCCURRENCE_DELAY_MS = 250;

const refreshFoldArrows = StateEffect.define<null>();

function hasEffect(update: ViewUpdate, type: StateEffectType<null>) {
  return update.transactions.some((transaction) =>
    transaction.effects.some((effect) => effect.is(type)),
  );
}

function pause(
  view: EditorView,
  delay: number,
  effect: () => StateEffect<unknown>,
) {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const cancel = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };
  return {
    pending: () => timer !== null,
    cancel,
    schedule() {
      cancel();
      timer = setTimeout(() => {
        timer = null;
        view.dispatch({ effects: effect() });
      }, delay);
    },
  };
}

class FoldArrow extends GutterMarker {
  constructor(readonly open: boolean) {
    super();
  }

  eq(other: GutterMarker) {
    return other instanceof FoldArrow && other.open === this.open;
  }

  toDOM() {
    const marker = document.createElement("span");
    marker.className = "cm-foldMarker";
    marker.dataset.open = String(this.open);
    return marker;
  }
}

const CAN_FOLD = new FoldArrow(true);
const CAN_UNFOLD = new FoldArrow(false);

function foldOnLine(state: EditorState, from: number, to: number) {
  let found: { from: number; to: number } | null = null;
  foldedRanges(state).between(from, to, (start, end) => {
    if (!found || found.from > start) found = { from: start, to: end };
  });
  return found as { from: number; to: number } | null;
}

function buildArrows(view: EditorView) {
  const builder = new RangeSetBuilder<GutterMarker>();
  for (const line of view.viewportLineBlocks) {
    const arrow = foldOnLine(view.state, line.from, line.to)
      ? CAN_UNFOLD
      : foldable(view.state, line.from, line.to)
        ? CAN_FOLD
        : null;
    if (arrow) builder.add(line.from, line.from, arrow);
  }
  return builder.finish();
}

const foldArrows = ViewPlugin.fromClass(
  class {
    arrows: RangeSet<GutterMarker>;
    private readonly pause: ReturnType<typeof pause>;

    constructor(view: EditorView) {
      this.arrows = buildArrows(view);
      this.pause = pause(view, FOLD_ARROW_DELAY_MS, () =>
        refreshFoldArrows.of(null),
      );
    }

    update(update: ViewUpdate) {
      if (update.docChanged && !foldsEdited(update)) {
        this.arrows = this.arrows.map(update.changes);
        this.pause.schedule();
      } else if (
        update.docChanged ||
        hasEffect(update, refreshFoldArrows) ||
        update.viewportChanged ||
        foldedRanges(update.startState) !== foldedRanges(update.state)
      ) {
        this.arrows = buildArrows(update.view);
      } else if (!this.pause.pending() && treeMoved(update)) {
        this.pause.schedule();
      }
    }

    destroy() {
      this.pause.cancel();
    }
  },
);

function foldsEdited(update: ViewUpdate) {
  return (
    foldedRanges(update.startState).size !== foldedRanges(update.state).size ||
    update.transactions.some((transaction) =>
      transaction.effects.some(
        (effect) => effect.is(foldEffect) || effect.is(unfoldEffect),
      ),
    )
  );
}

function treeMoved(update: ViewUpdate) {
  return (
    syntaxTree(update.startState) !== syntaxTree(update.state) ||
    update.startState.facet(language) !== update.state.facet(language)
  );
}

function foldGutter(): Extension {
  return [
    foldArrows,
    // Low precedence places fold arrows after the line numbers.
    Prec.low(
      gutter({
        class: "cm-foldGutter",
        markers: (view) => view.plugin(foldArrows)?.arrows ?? RangeSet.empty,
        initialSpacer: () => CAN_UNFOLD,
        domEventHandlers: {
          click: (view, line) => {
            const folded = foldOnLine(view.state, line.from, line.to);
            if (folded) {
              view.dispatch({ effects: unfoldEffect.of(folded) });
              return true;
            }
            const range = foldable(view.state, line.from, line.to);
            if (!range) return false;
            view.dispatch({ effects: foldEffect.of(range) });
            return true;
          },
        },
      }),
    ),
    codeFolding(),
  ];
}

/**
 * CodeMirror's match highlighter rescans the visible text on every change, so
 * the first keystroke switches it off and it returns once typing pauses.
 */
const occurrenceSlot = new Compartment();
const OCCURRENCES = highlightSelectionMatches({
  highlightWordAroundCursor: true,
});
const occurrences: Extension = [
  occurrenceSlot.of(OCCURRENCES),
  EditorState.transactionExtender.of((transaction) =>
    transaction.docChanged &&
    occurrenceSlot.get(transaction.startState) === OCCURRENCES
      ? { effects: occurrenceSlot.reconfigure([]) }
      : null,
  ),
  ViewPlugin.fromClass(
    class {
      private readonly pause: ReturnType<typeof pause>;

      constructor(view: EditorView) {
        this.pause = pause(view, OCCURRENCE_DELAY_MS, () =>
          occurrenceSlot.reconfigure(OCCURRENCES),
        );
      }

      update(update: ViewUpdate) {
        if (update.docChanged) this.pause.schedule();
      }

      destroy() {
        this.pause.cancel();
      }
    },
  ),
];

/**
 * CodeMirror's drawn cursors cost about 3 ms a keystroke in a 1 MiB File, so
 * a single cursor stays the browser's own caret and the drawn layer joins
 * only while there are several cursors to show.
 */
const cursorDrawing = new Compartment();
const DRAWN_CURSORS = drawSelection();
const drawCursorsWhenSeveral = EditorState.transactionExtender.of(
  (transaction) => {
    const several = transaction.newSelection.ranges.length > 1;
    const drawn = cursorDrawing.get(transaction.startState) === DRAWN_CURSORS;
    if (several === drawn) return null;
    return {
      effects: cursorDrawing.reconfigure(several ? DRAWN_CURSORS : []),
    };
  },
);

export function editingExtensions(
  editing: EditorEditing,
  largeFile = false,
): Extension {
  const modifier = editing.multiCursorModifier;
  const foldingEnabled = !largeFile && editing.folding;
  return [
    EditorState.allowMultipleSelections.of(true),
    cursorDrawing.of([]),
    drawCursorsWhenSeveral,
    largeFile ? [] : indentOnInput(),
    rectangularSelection(),
    crosshairCursor(),
    dropCursor(),
    highlightSpecialChars(),
    scrollPastEnd(),
    EditorView.clickAddsSelectionRange.of((event) =>
      modifier === "alt"
        ? event.altKey
        : usesMetaModifier()
          ? event.metaKey
          : event.ctrlKey,
    ),
    !largeFile && editing.matchBrackets ? bracketMatching() : [],
    editing.autoClosingBrackets
      ? [closeBrackets(), keymap.of(closeBracketsKeymap)]
      : [],
    foldingEnabled ? foldGutter() : [],
    !largeFile && editing.occurrencesHighlight ? occurrences : [],
    keymap.of([
      macBlockComment,
      toggleWordWrapKey,
      ...EDITING_KEYS.filter(
        (binding) =>
          foldingEnabled ||
          (binding.id !== "editor.fold" && binding.id !== "editor.unfold"),
      ).map(({ id: _id, ...binding }) => binding),
    ]),
  ];
}

const guideMark = Decoration.mark({ class: "cm-indent-guide" });

export function indentGuides(tabSize: number): Extension {
  const step = Math.max(1, tabSize);
  const paint = (v: EditorView): DecorationSet => {
    const b = new RangeSetBuilder<Decoration>();
    let seen = -1;
    for (const block of v.viewportLineBlocks) {
      if (block.from <= seen) continue;
      seen = block.from;
      const m = v.state.doc.lineAt(block.from).text.match(/^[ \t]+(?=\S)/)?.[0];
      if (!m) continue;
      for (let j = 0, col = 0; j < m.length && j < 160; j++) {
        if (col % step === 0)
          b.add(block.from + j, block.from + j + 1, guideMark);
        col += m[j] === "\t" ? step - (col % step) : 1;
      }
    }
    return b.finish();
  };
  return ViewPlugin.define(
    (v) => ({
      decorations: paint(v),
      update(u: ViewUpdate) {
        if (u.docChanged || u.viewportChanged) this.decorations = paint(u.view);
      },
    }),
    { decorations: (p) => p.decorations },
  );
}
