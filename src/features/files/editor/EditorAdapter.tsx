import type { Text } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { Notice } from "../../../ui/Notice";
import {
  forwardRef,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

import {
  editorAppearanceFrom,
  editorEditingFrom,
  useEditorSettingsStore,
} from "../../../shared/state/editorSettingsStore";
import type { CodeMirrorEditorRuntime } from "./CodeMirrorEditorRuntime";
import type { EditorContent, EditorContentBase } from "./editorContent";

export interface EditorSelection {
  start: number;
  end: number;
}

export interface EditorAdapterHandle {
  focus: () => void;
  selection: () => EditorSelection;
  setSelection: (start: number, end: number) => void;
  view: () => EditorView | null;
}

interface EditorAdapterProps {
  ariaLabel: string;
  stateKey?: string;
  documentIdentity?: string;
  path: string;
  content: EditorContent;
  disabled: boolean;
  readOnly?: boolean;
  maxContentLength: number;
  onChange: (content: Text, base: EditorContentBase | null) => void;
  onCaretOffset?: (offset: number, document: Text) => void;
  onLimitExceeded?: () => void;
  /** The mounted view, then null on teardown; `text` is the initial source
   * string, not live text, or null when initialized from Text. */
  onView?: (view: EditorView | null, text: string | null) => void;
}

export const EditorAdapter = forwardRef<
  EditorAdapterHandle,
  EditorAdapterProps
>(function EditorAdapter(props, ref) {
  const mountRef = useRef<HTMLDivElement>(null);
  const runtimeRef = useRef<CodeMirrorEditorRuntime | null>(null);
  const lastViewStateKeyRef = useRef<string | undefined>(props.stateKey);
  const latestPropsRef = useRef(props);
  const pendingFocusRef = useRef(false);
  const pendingSelectionRef = useRef<EditorSelection | null>(null);
  const [loadState, setLoadState] = useState<"loading" | "ready" | "error">(
    "loading",
  );
  const settings = useEditorSettingsStore((state) => state.settings);
  latestPropsRef.current = props;

  const runtimeConfig = (
    nextSettings: typeof settings,
    cur: EditorAdapterProps,
  ) => ({
    ...cur,
    appearance: editorAppearanceFrom(nextSettings),
    editing: cur.readOnly ? null : editorEditingFrom(nextSettings),
  });

  const emitView = (
    runtime: CodeMirrorEditorRuntime,
    cur: EditorAdapterProps,
  ) => {
    lastViewStateKeyRef.current = cur.stateKey;
    cur.onView?.(
      runtime.view,
      typeof cur.content === "string" ? cur.content : null,
    );
  };

  useLayoutEffect(() => {
    const parent = mountRef.current;
    if (!parent) return;
    let active = true;
    void import("./CodeMirrorEditorRuntime")
      .then(({ createCodeMirrorEditorRuntime }) => {
        if (!active) return;
        const cur = latestPropsRef.current;
        const runtime = createCodeMirrorEditorRuntime({
          parent,
          ...runtimeConfig(useEditorSettingsStore.getState().settings, cur),
        });
        runtimeRef.current = runtime;
        emitView(runtime, cur);
        const selection = pendingSelectionRef.current;
        if (selection) {
          runtime.setSelection(selection.start, selection.end);
          pendingSelectionRef.current = null;
        }
        if (pendingFocusRef.current) runtime.focus();
        setLoadState("ready");
      })
      .catch(() => {
        if (active) setLoadState("error");
      });
    return () => {
      active = false;
      if (runtimeRef.current) latestPropsRef.current.onView?.(null, null);
      runtimeRef.current?.destroy();
      runtimeRef.current = null;
    };
  }, []);

  useLayoutEffect(() => {
    const runtime = runtimeRef.current;
    if (!runtime) return;
    const cur = latestPropsRef.current;
    runtime.update(runtimeConfig(settings, cur));
    if (cur.stateKey !== lastViewStateKeyRef.current) {
      pendingSelectionRef.current = null;
      emitView(runtime, cur);
    }
  });

  useImperativeHandle(
    ref,
    () => ({
      focus: () => {
        pendingFocusRef.current = true;
        runtimeRef.current?.focus();
      },
      selection: () =>
        lastViewStateKeyRef.current === latestPropsRef.current.stateKey
          ? (runtimeRef.current?.selection() ??
            pendingSelectionRef.current ?? { start: 0, end: 0 })
          : { start: 0, end: 0 },
      setSelection: (start, end) => {
        pendingSelectionRef.current = { start, end };
        runtimeRef.current?.setSelection(start, end);
      },
      view: () => runtimeRef.current?.view ?? null,
    }),
    [],
  );

  return (
    <div className="editor-input">
      <div
        ref={mountRef}
        className="editor-input__mount"
        hidden={loadState === "error"}
      />
      {loadState === "loading" ? (
        <div className="editor-loading" role="status">
          Loading editor…
        </div>
      ) : null}
      {loadState === "error" ? (
        <Notice
          identity={`editor-load:${props.documentIdentity}`}
          severity="blocking"
          message="Could not load the editor."
        />
      ) : null}
    </div>
  );
});
