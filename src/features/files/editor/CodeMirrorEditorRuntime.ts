import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { syntaxHighlighting } from "@codemirror/language";
import {
  EditorSelection,
  EditorState,
  Transaction,
  type Text,
} from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import {
  DEFAULT_EDITOR_APPEARANCE,
  sameValues,
  type EditorAppearance,
  type EditorEditing,
} from "../../../domain/editorAppearance";
import { editorLanguageForPath, loadEditorLanguage } from "./editorLanguage";
import { styleNonce } from "../../../ports/nativePasswordsPort";
import {
  appearanceExtensions,
  baseFor,
  editableExtensions,
  isLargeFileContent,
  sameEditableConfiguration,
  sameText,
} from "./codeMirrorExtensions";
import {
  acquireEditorStateCache,
  clampedSelection,
  editorCompartments,
  gitGutterCompartment,
  matchingCachedState,
  matchingViewport,
  reconfigureRestoredView,
  releaseEditorStateCache,
  restoreViewScroll,
  type CachedEditorDocumentBase,
} from "./editorStateCache";

const [cCallbacks, cEditable, cAppearance, cEditing, cThemeMode, cLanguage] =
  editorCompartments;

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

export function createCodeMirrorEditorRuntime(
  options: RuntimeOptions,
): CodeMirrorEditorRuntime {
  const themeExt = () =>
    EditorView.theme(
      {},
      { dark: document.documentElement.dataset.theme !== "light" },
    );
  const appExt = (p: typeof current) =>
    appearanceExtensions(p.appearance, largeFile, editingModule);
  const edExt = (p: typeof current) =>
    editingExtensionsFor(p.editing, largeFile);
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
  const stateCache = acquireEditorStateCache();
  const runtimeCallbacks = () => [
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
      if (current.onCaretOffset && (update.selectionSet || update.docChanged)) {
        current.onCaretOffset(
          update.state.selection.main.head,
          update.state.doc,
        );
      }
    }),
  ];
  const createState = (doc: EditorContent) =>
    EditorState.create({
      doc,
      extensions: [
        // The base theme and every theme mount as a <style> under the page CSP.
        EditorView.cspNonce.of(styleNonce()),
        history(),
        // Ahead of the base keymap, so the editing chords take precedence.
        cEditing.of(edExt(current)),
        keymap.of([...historyKeymap, ...defaultKeymap]),
        syntaxHighlighting(documentSyntaxHighlightStyle, { fallback: true }),
        documentSelectionTheme,
        cEditable.of(editableExtensions(current)),
        cLanguage.of([]),
        cAppearance.of(appExt(current)),
        cThemeMode.of(themeExt()),
        gitGutterCompartment.of([]),
        utf8LengthField,
        cCallbacks.of(runtimeCallbacks()),
      ],
    });
  const buildState = (next: typeof current) => {
    const viewport =
      next.stateKey !== undefined
        ? matchingViewport(stateCache.getViewport(next.stateKey), next)
        : undefined;
    let state = createState(next.content);
    const sel = viewport && clampedSelection(viewport, state);
    if (sel) state = state.update({ selection: sel }).state;
    return [state, viewport] as const;
  };
  const initialCached = matchingCachedState(stateCache, current);
  const [initialState, initialViewport] = initialCached
    ? ([initialCached.state, undefined] as const)
    : buildState(current);
  const view = new EditorView({
    parent: options.parent,
    state: initialState,
  });
  const restoreScrollOffset = (
    offset: { scrollTop: number; scrollLeft: number },
    key: string,
  ) =>
    restoreViewScroll(
      view,
      offset,
      () => !destroyed && current.stateKey === key,
    );
  const restoreCached = (
    cached: NonNullable<ReturnType<typeof matchingCachedState>>,
    next: typeof current,
  ) => {
    lastLocalContent = cached.state.doc;
    base = cached.base;
    reconfigureRestoredView(
      view,
      runtimeCallbacks(),
      editableExtensions(next),
      appExt(next),
      edExt(next),
      themeExt(),
    );
    restoreScrollOffset(cached, next.stateKey!);
  };

  function selectLanguage(path: string, skipLanguage = largeFile) {
    const generation = ++languageGeneration;
    const setLang = (ext: ReturnType<typeof editableExtensions>) => {
      if (!destroyed && generation === languageGeneration)
        view.dispatch({ effects: cLanguage.reconfigure(ext) });
    };
    view.dispatch({ effects: cLanguage.reconfigure([]) });
    if (!skipLanguage)
      void loadEditorLanguage(editorLanguageForPath(path)).then(setLang, () =>
        setLang([]),
      );
  }

  const needsEditing = () =>
    Boolean(current.editing || (!largeFile && current.appearance.indentGuides));

  function applyEditing() {
    if (!editingModule && needsEditing()) {
      void loadEditing().then(
        () => {
          if (!destroyed)
            view.dispatch({
              effects: [
                cEditing.reconfigure(edExt(current)),
                cAppearance.reconfigure(appExt(current)),
              ],
            });
        },
        () => undefined,
      );
      return;
    }
    view.dispatch({ effects: cEditing.reconfigure(edExt(current)) });
  }

  const resolveBase = (content: EditorContent, doc: Text) =>
    typeof content === "string"
      ? baseFor(content, doc)
      : (basesOfEmitted.get(content) ?? null);
  const emitCaret = () =>
    current.onCaretOffset?.(view.state.selection.main.head, view.state.doc);
  if (initialCached) {
    restoreCached(initialCached, current);
  } else {
    if (needsEditing()) applyEditing();
    selectLanguage(options.path);
    base = resolveBase(options.content, view.state.doc);
    if (initialViewport && current.stateKey !== undefined) {
      restoreScrollOffset(initialViewport, current.stateKey);
    }
  }
  const onThemeChange = () => {
    if (!destroyed)
      view.dispatch({ effects: cThemeMode.reconfigure(themeExt()) });
  };
  window.addEventListener("sage:theme-change", onThemeChange);
  emitCaret();

  const saveState = (target: typeof current) => {
    if (target.stateKey !== undefined)
      stateCache.set(target.stateKey, {
        state: view.state,
        scrollTop: view.scrollDOM.scrollTop,
        scrollLeft: view.scrollDOM.scrollLeft,
        documentIdentity: target.documentIdentity,
        path: target.path,
        base,
      });
  };

  return {
    destroy: () => {
      destroyed = true;
      languageGeneration += 1;
      saveState(current);
      releaseEditorStateCache();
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
        saveState(previous);
        languageGeneration += 1;
        const cached = matchingCachedState(stateCache, next);
        if (cached) {
          view.setState(cached.state);
          restoreCached(cached, next);
          emitCaret();
          return;
        }
        const [nextState, viewport] = buildState(next);
        view.setState(nextState);
        if (viewport) restoreScrollOffset(viewport, next.stateKey);
        else view.scrollDOM.scrollTop = view.scrollDOM.scrollLeft = 0;
        lastLocalContent = next.content;
        base = resolveBase(next.content, view.state.doc);
        if (needsEditing()) applyEditing();
        selectLanguage(next.path, largeFile);
        emitCaret();
        return;
      }
      const effects = [];
      if (!sameEditableConfiguration(previous, next))
        effects.push(cEditable.reconfigure(editableExtensions(next)));
      if (!sameValues(previous.appearance, next.appearance) || largeFileChanged)
        effects.push(cAppearance.reconfigure(appExt(next)));
      if (effects.length > 0) view.dispatch({ effects });
      if (
        !sameValues(previous.editing, next.editing) ||
        largeFileChanged ||
        (!editingModule && needsEditing())
      )
        applyEditing();
      const identityChanged =
        next.documentIdentity !== undefined &&
        previous.documentIdentity !== undefined
          ? next.documentIdentity !== previous.documentIdentity
          : !sameText(view.state.doc, props.content);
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
      if (controlledDocumentChanged && typeof props.content === "string")
        base = baseFor(props.content, view.state.doc);
      if (props.path !== previous.path || largeFileChanged)
        selectLanguage(props.path, largeFile);
    },
  };
}
