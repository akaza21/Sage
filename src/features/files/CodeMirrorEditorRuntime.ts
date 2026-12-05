import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { indentUnit, syntaxHighlighting } from "@codemirror/language";
import {
  Compartment,
  EditorSelection,
  EditorState,
  Transaction,
  type Extension,
  type Text,
} from "@codemirror/state";
import {
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightWhitespace,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import {
  DEFAULT_EDITOR_APPEARANCE,
  sameValues,
  type EditorAppearance,
  type EditorEditing,
} from "./editorAppearance";
import { editorLanguageForPath, loadEditorLanguage } from "./editorLanguage";
import { isLargeFileContent } from "./largeFileMode";
import { styleNonce } from "../../ports/styleNonce";

import {
  EditorStateCache,
  type CachedEditorDocumentBase,
} from "./editorStateCache";

interface RuntimeProps {
  ariaLabel: string;
  /** Stable tab/resource key for caching EditorState across tab switches. */
  stateKey?: string;
  /**
   * Includes the resource, revision and fingerprint, so cosmetic updates never
   * read the CodeMirror document.
   */
  documentIdentity?: string;
  path: string;
  content: EditorContent;
  disabled: boolean;
  maxContentLength: number;
  appearance?: EditorAppearance;
  editing?: EditorEditing | null;
  onChange: (content: Text, base: EditorContentBase | null) => void;
  onCaretOffset?: (offset: number, document: Text) => void;
  onLimitExceeded?: () => void;
}

interface RuntimeOptions extends RuntimeProps {
  parent: HTMLElement;
}

export interface CodeMirrorEditorRuntime {
  destroy: () => void;
  focus: () => void;
  selection: () => { start: number; end: number };
  setSelection: (start: number, end: number) => void;
  update: (props: RuntimeProps) => void;
  view: EditorView;
}

import type { EditorContent, EditorContentBase } from "./editorContent";
import type * as EditingFeatures from "./editorEditing";
import { utf8LengthField, withinUtf8Limit } from "./utf8Tracking";
import {
  documentSelectionTheme,
  documentSyntaxHighlightStyle,
  highlightCodeSource,
  MAX_CODE_HIGHLIGHT_TOKENS,
  type CodeSpan,
} from "./editorDocumentTheme";

export { highlightCodeSource, MAX_CODE_HIGHLIGHT_TOKENS, type CodeSpan };

type DocumentBase = CachedEditorDocumentBase;

/**
 * Lets an editor remounted on a document from the store still answer
 * "unchanged" from shared structure.
 */
const basesOfEmitted = new WeakMap<Text, DocumentBase>();

function baseFor(content: string, document: Text): DocumentBase | null {
  // CodeMirror reads a lone "\r" as a line break, so its document would not
  // round-trip to `content`; the controller then compares text instead.
  return content.includes("\r") ? null : { content, document };
}

/**
 * `sameContent`, restated: a value import of `editorContent` would make the
 * File surface load CodeMirror eagerly.
 */
function sameText(left: EditorContent, right: EditorContent) {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  return typeof left !== "string" && typeof right !== "string"
    ? left.eq(right)
    : String(left) === String(right);
}

const FONTS: Record<string, string> = {
  cascadiaCode: '"Cascadia Code"',
  consolas: "Consolas",
  jetbrainsMono: '"JetBrains Mono"',
  firaCode: '"Fira Code"',
};

function appearanceExtensions(
  appearance: EditorAppearance,
  largeFile = false,
): Extension {
  const font = FONTS[appearance.fontFamily];
  return [
    EditorState.tabSize.of(appearance.tabSize),
    indentUnit.of(
      appearance.insertSpaces ? " ".repeat(appearance.tabSize) : "\t",
    ),
    appearance.wordWrap ? EditorView.lineWrapping : [],
    appearance.highlightActiveLine ? highlightActiveLine() : [],
    appearance.lineNumbers
      ? [
          lineNumbers(),
          appearance.highlightActiveLine ? highlightActiveLineGutter() : [],
        ]
      : [],
    !largeFile && appearance.indentGuides && editingModule
      ? editingModule.indentGuides(appearance.tabSize)
      : [],
    !largeFile && appearance.showWhitespace ? highlightWhitespace() : [],
    EditorView.theme({
      "&.cm-editor .cm-scroller": {
        fontSize: `${appearance.fontSize}px`,
        ...(font && { fontFamily: `${font},var(--font-family-mono)` }),
        lineHeight: appearance.lineHeight,
      },
    }),
  ];
}

function editableExtensions(props: RuntimeProps): Extension {
  return [
    // Read-only, not uneditable: the content stays focusable for keyboard users
    // and while a save briefly locks the editor.
    EditorState.readOnly.of(props.disabled),
    EditorView.contentAttributes.of({
      "aria-label": props.ariaLabel,
      "aria-multiline": "true",
      "aria-readonly": props.disabled ? "true" : "false",
      "data-max-content-bytes": String(props.maxContentLength),
      spellcheck: "false",
    }),
  ];
}

type EditingModule = typeof EditingFeatures;

let editingModule: EditingModule | null = null;
let editingLoad: Promise<EditingModule> | null = null;

function editingExtensionsFor(
  editing: EditorEditing | null | undefined,
  largeFile = false,
) {
  return editing && editingModule
    ? editingModule.editingExtensions(editing, largeFile)
    : [];
}

function loadEditing(): Promise<EditingModule> {
  editingLoad ??= import("./editorEditing").then(
    (loaded) => (editingModule = loaded),
    (error: unknown) => {
      editingLoad = null;
      throw error;
    },
  );
  return editingLoad;
}

function sameEditableConfiguration(
  left: RuntimeProps,
  right: RuntimeProps,
): boolean {
  return (
    left.ariaLabel === right.ariaLabel &&
    left.disabled === right.disabled &&
    left.maxContentLength === right.maxContentLength
  );
}

export function createCodeMirrorEditorRuntime(
  options: RuntimeOptions,
): CodeMirrorEditorRuntime {
  const editableCompartment = new Compartment();
  const languageCompartment = new Compartment();
  const appearanceCompartment = new Compartment();
  const editingCompartment = new Compartment();
  const themeModeCompartment = new Compartment();
  const isDarkTheme = () => document.documentElement.dataset.theme !== "light";
  const themeModeExtension = (dark: boolean) => EditorView.theme({}, { dark });
  let current: RuntimeProps & { appearance: EditorAppearance } = {
    ...options,
    appearance: options.appearance ?? DEFAULT_EDITOR_APPEARANCE,
  };
  let applyingControlledContent = false;
  // A local transaction already serializes its exact content through onChange.
  // Its store echo must not become a controlled replacement (which clears undo).
  let lastLocalContent: EditorContent = options.content;
  // Edits share this document's unchanged structure, so `eq` against it costs
  // only the edit.
  let base: DocumentBase | null = null;
  let largeFile = isLargeFileContent(options.content);
  let languageGeneration = 0;
  let destroyed = false;
  const stateCache = new EditorStateCache();
  const createState = (doc: EditorContent) =>
    EditorState.create({
      doc,
      extensions: [
        // The base theme and every theme mount as a <style> under the page CSP.
        EditorView.cspNonce.of(styleNonce()),
        history(),
        // Ahead of the base keymap, so the editing chords take precedence.
        editingCompartment.of(editingExtensionsFor(current.editing, largeFile)),
        keymap.of([...historyKeymap, ...defaultKeymap]),
        syntaxHighlighting(documentSyntaxHighlightStyle, { fallback: true }),
        documentSelectionTheme,
        editableCompartment.of(editableExtensions(current)),
        languageCompartment.of([]),
        appearanceCompartment.of(
          appearanceExtensions(current.appearance, largeFile),
        ),
        themeModeCompartment.of(themeModeExtension(isDarkTheme())),
        utf8LengthField,
        EditorState.transactionFilter.of((transaction) => {
          if (withinUtf8Limit(transaction, current.maxContentLength)) {
            return transaction;
          }
          const report = current.onLimitExceeded;
          if (report) queueMicrotask(report);
          return [];
        }),
        EditorView.updateListener.of((update) => {
          if (update.docChanged && !applyingControlledContent) {
            const document = update.state.doc;
            lastLocalContent = document;
            if (base) basesOfEmitted.set(document, base);
            current.onChange(
              document,
              base && {
                content: base.content,
                unchanged: document.eq(base.document),
              },
            );
          }
          if (
            current.onCaretOffset &&
            (update.selectionSet || update.docChanged)
          ) {
            current.onCaretOffset(
              update.state.selection.main.head,
              update.state.doc,
            );
          }
        }),
      ],
    });
  const view = new EditorView({
    parent: options.parent,
    state: createState(options.content),
  });

  function selectLanguage(path: string, skipLanguage = largeFile) {
    const generation = ++languageGeneration;
    view.dispatch({ effects: languageCompartment.reconfigure([]) });
    if (skipLanguage) return;
    void loadEditorLanguage(editorLanguageForPath(path))
      .then((extension) => {
        if (!destroyed && generation === languageGeneration) {
          view.dispatch({
            effects: languageCompartment.reconfigure(extension),
          });
        }
      })
      .catch(() => {
        if (!destroyed && generation === languageGeneration) {
          view.dispatch({ effects: languageCompartment.reconfigure([]) });
        }
      });
  }

  const needsEditing = () =>
    Boolean(current.editing || (!largeFile && current.appearance.indentGuides));

  function applyEditing() {
    if (!editingModule && needsEditing()) {
      void loadEditing()
        .then(() => {
          if (destroyed) return;
          view.dispatch({
            effects: [
              editingCompartment.reconfigure(
                editingExtensionsFor(current.editing, largeFile),
              ),
              appearanceCompartment.reconfigure(
                appearanceExtensions(current.appearance, largeFile),
              ),
            ],
          });
        })
        .catch(() => undefined);
      return;
    }
    view.dispatch({
      effects: editingCompartment.reconfigure(
        editingExtensionsFor(current.editing, largeFile),
      ),
    });
  }

  if (needsEditing()) applyEditing();
  selectLanguage(options.path);
  const onThemeChange = () => {
    if (destroyed) return;
    view.dispatch({
      effects: themeModeCompartment.reconfigure(
        themeModeExtension(isDarkTheme()),
      ),
    });
  };
  window.addEventListener("sage:theme-change", onThemeChange);
  base =
    typeof options.content === "string"
      ? baseFor(options.content, view.state.doc)
      : (basesOfEmitted.get(options.content) ?? null);
  current.onCaretOffset?.(view.state.selection.main.head, view.state.doc);

  return {
    destroy: () => {
      destroyed = true;
      languageGeneration += 1;
      stateCache.clear();
      window.removeEventListener("sage:theme-change", onThemeChange);
      view.destroy();
    },
    focus: () => view.focus(),
    view,
    selection: () => ({
      start: view.state.selection.main.from,
      end: view.state.selection.main.to,
    }),
    setSelection: (start, end) => {
      const anchor = Math.max(0, Math.min(start, view.state.doc.length));
      const head = Math.max(anchor, Math.min(end, view.state.doc.length));
      view.dispatch({
        selection: { anchor, head },
        effects: EditorView.scrollIntoView(
          EditorSelection.range(anchor, head),
          { y: "center" },
        ),
      });
    },
    update: (props) => {
      const previous = current;
      const next = {
        ...props,
        appearance: props.appearance ?? DEFAULT_EDITOR_APPEARANCE,
      };
      current = next;
      const nextLargeFile = isLargeFileContent(props.content);
      const largeFileChanged = nextLargeFile !== largeFile;
      largeFile = nextLargeFile;
      if (
        previous.stateKey !== undefined &&
        next.stateKey !== undefined &&
        previous.stateKey !== next.stateKey
      ) {
        stateCache.set(previous.stateKey, {
          state: view.state,
          scrollTop: view.scrollDOM.scrollTop,
          scrollLeft: view.scrollDOM.scrollLeft,
          documentIdentity: previous.documentIdentity,
          path: previous.path,
          base,
        });
        languageGeneration += 1;
        const cached = stateCache.get(next.stateKey);
        const cacheMatches =
          cached !== undefined &&
          cached.path === next.path &&
          (next.documentIdentity !== undefined &&
          cached.documentIdentity !== undefined
            ? cached.documentIdentity === next.documentIdentity
            : sameText(cached.state.doc, next.content));
        if (cacheMatches && cached) {
          view.setState(cached.state);
          lastLocalContent = cached.state.doc;
          base = cached.base;
          view.dispatch({
            effects: [
              editableCompartment.reconfigure(editableExtensions(next)),
              appearanceCompartment.reconfigure(
                appearanceExtensions(next.appearance, largeFile),
              ),
              editingCompartment.reconfigure(
                editingExtensionsFor(next.editing, largeFile),
              ),
              themeModeCompartment.reconfigure(
                themeModeExtension(isDarkTheme()),
              ),
            ],
          });
          view.scrollDOM.scrollTop = cached.scrollTop;
          view.scrollDOM.scrollLeft = cached.scrollLeft;
          const targetKey = next.stateKey;
          requestAnimationFrame(() => {
            if (!destroyed && current.stateKey === targetKey) {
              view.scrollDOM.scrollTop = cached.scrollTop;
              view.scrollDOM.scrollLeft = cached.scrollLeft;
            }
          });
          current.onCaretOffset?.(
            view.state.selection.main.head,
            view.state.doc,
          );
          return;
        }
        view.setState(createState(next.content));
        view.scrollDOM.scrollTop = 0;
        view.scrollDOM.scrollLeft = 0;
        lastLocalContent = next.content;
        base =
          typeof next.content === "string"
            ? baseFor(next.content, view.state.doc)
            : (basesOfEmitted.get(next.content) ?? null);
        if (needsEditing()) applyEditing();
        selectLanguage(next.path, largeFile);
        current.onCaretOffset?.(view.state.selection.main.head, view.state.doc);
        return;
      }
      const effects = [];
      if (!sameEditableConfiguration(previous, next)) {
        effects.push(editableCompartment.reconfigure(editableExtensions(next)));
      }
      if (
        !sameValues(previous.appearance, next.appearance) ||
        largeFileChanged
      ) {
        effects.push(
          appearanceCompartment.reconfigure(
            appearanceExtensions(next.appearance, largeFile),
          ),
        );
      }
      if (effects.length > 0) {
        view.dispatch({ effects });
      }
      if (
        !sameValues(previous.editing, next.editing) ||
        largeFileChanged ||
        (!editingModule && needsEditing())
      ) {
        applyEditing();
      }
      // A changed identity is deliberately stronger than a local revision, so
      // reload/save/undo reconciliation and same-text resource changes remain
      // authoritative.
      const identityChanged =
        next.documentIdentity !== undefined &&
        previous.documentIdentity !== undefined
          ? next.documentIdentity !== previous.documentIdentity
          : !sameText(view.state.doc, props.content);
      // Identity normally avoids touching content, but it cannot mask an
      // authoritative content disagreement from an external reload.
      const controlledDocumentChanged =
        identityChanged || props.content !== previous.content;
      if (
        controlledDocumentChanged &&
        !sameText(props.content, lastLocalContent)
      ) {
        applyingControlledContent = true;
        try {
          view.dispatch({
            changes: {
              from: 0,
              to: view.state.doc.length,
              insert: props.content,
            },
            annotations: Transaction.addToHistory.of(false),
          });
        } finally {
          applyingControlledContent = false;
        }
        lastLocalContent = props.content;
      }
      if (controlledDocumentChanged && typeof props.content === "string") {
        base = baseFor(props.content, view.state.doc);
      }
      if (props.path !== previous.path || largeFileChanged) {
        selectLanguage(props.path, largeFile);
      }
    },
  };
}
