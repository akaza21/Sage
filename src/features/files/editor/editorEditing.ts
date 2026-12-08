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

import { useEditorSettingsStore } from "../../../shared/state/editorSettingsStore";
import { usesMetaModifier } from "../../../ui/shortcutLabel";
import type { EditorEditing } from "../../../domain/editorAppearance";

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

const macBlockComment: KeyBinding = {
  any: (view, e) => {
    const chord =
      e.code === "KeyA" &&
      e.shiftKey &&
      e.altKey &&
      !e.metaKey &&
      !e.ctrlKey &&
      usesMetaModifier();
    if (chord) toggleBlockComment(view);
    return chord;
  },
};

const toggleWordWrapKey: KeyBinding = {
  any: (_view, e) => {
    if (e.code !== "KeyZ" || !e.altKey || e.shiftKey || e.metaKey || e.ctrlKey)
      return false;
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

const hasEffect = (update: ViewUpdate, type: StateEffectType<null>) =>
  update.transactions.some((t) => t.effects.some((e) => e.is(type)));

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
  const ranges = view.visibleRanges;
  if (ranges.length === 0) return RangeSet.empty;
  const builder = new RangeSetBuilder<GutterMarker>();
  let r = 0;
  for (const line of view.viewportLineBlocks) {
    while (r < ranges.length && ranges[r]!.to < line.from) r += 1;
    if (r >= ranges.length) break;
    if (line.to < ranges[r]!.from) continue;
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

const foldsEdited = (update: ViewUpdate) =>
  foldedRanges(update.startState).size !== foldedRanges(update.state).size ||
  update.transactions.some((t) =>
    t.effects.some((e) => e.is(foldEffect) || e.is(unfoldEffect)),
  );

const treeMoved = (update: ViewUpdate) =>
  syntaxTree(update.startState) !== syntaxTree(update.state) ||
  update.startState.facet(language) !== update.state.facet(language);

const foldGutter = (): Extension => [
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

const occurrenceSlot = new Compartment();
const OCCURRENCES = highlightSelectionMatches({
  highlightWordAroundCursor: true,
});
const occurrences: Extension = [
  occurrenceSlot.of(OCCURRENCES),
  EditorState.transactionExtender.of((t) =>
    t.docChanged && occurrenceSlot.get(t.startState) === OCCURRENCES
      ? { effects: occurrenceSlot.reconfigure([]) }
      : null,
  ),
  ViewPlugin.define((view) => {
    const p = pause(view, OCCURRENCE_DELAY_MS, () =>
      occurrenceSlot.reconfigure(OCCURRENCES),
    );
    return {
      update: (u: ViewUpdate) => {
        if (u.docChanged) p.schedule();
      },
      destroy: () => p.cancel(),
    };
  }),
];

const cursorDrawing = new Compartment();
const DRAWN_CURSORS = drawSelection();
const drawCursorsWhenSeveral = EditorState.transactionExtender.of((t) => {
  const several = t.newSelection.ranges.length > 1;
  const drawn = cursorDrawing.get(t.startState) === DRAWN_CURSORS;
  return several === drawn
    ? null
    : { effects: cursorDrawing.reconfigure(several ? DRAWN_CURSORS : []) };
});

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
    const doc = v.state.doc;
    let seen = -1;
    for (const { from, to } of v.visibleRanges) {
      for (let pos = from; pos <= to;) {
        const line = doc.lineAt(pos);
        pos = line.to + 1;
        if (line.from <= seen) continue;
        seen = line.from;
        const t = line.text;
        let ws = 0;
        while (ws < t.length && (t[ws] === " " || t[ws] === "\t")) ws++;
        if (ws === 0 || ws === t.length) continue;
        for (let j = 0, col = 0, end = Math.min(ws, 160); j < end; j++) {
          if (col % step === 0)
            b.add(line.from + j, line.from + j + 1, guideMark);
          col += t[j] === "\t" ? step - (col % step) : 1;
        }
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
