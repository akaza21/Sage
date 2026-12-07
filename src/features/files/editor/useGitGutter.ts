import type { Text } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { useEffect, useState } from "react";

import { useEditorSettingsStore } from "../../../app/editor/editorSettingsStore";
import { useWorkbenchStore } from "../../../app/store";
import type { ResourceRef } from "../../../domain/workbench";
import type * as GitGutterModule from "../gitGutter";

export interface GitGutterEditor {
  view: EditorView;
  text: string | null;
  doc: Text;
}

/**
 * The staged text reloads after every Git refresh, since staging a second hunk
 * can leave the status unchanged.
 */
export function useGitGutter(
  editor: GitGutterEditor | null,
  resource: ResourceRef | null,
  enabled: boolean,
) {
  const setting = useEditorSettingsStore(
    (state) => state.settings["editor.gitGutter"],
  );
  const rootId = resource?.rootId;
  const repository = useWorkbenchStore(
    (state) =>
      state.repositories.roots.find((root) => root.rootId === rootId)?.state,
  );
  const active = enabled && setting && repository === "repository";
  const [gutter, setGutter] = useState<{
    handle: GitGutterModule.GitGutter;
    module: typeof GitGutterModule;
  } | null>(null);

  useEffect(() => {
    if (!editor || !active) return;
    let current = true;
    let handle: GitGutterModule.GitGutter | null = null;
    void import("../gitGutter")
      .then((module) => {
        if (!current) return;
        handle = module.attachSharedGitGutter(editor.view, () =>
          editor.text !== null &&
          editor.view.state.doc === editor.doc &&
          !editor.text.includes("\r")
            ? editor.text
            : null,
        );
        setGutter({ handle, module });
      })
      .catch(() => undefined);
    return () => {
      current = false;
      handle?.destroy();
      setGutter(null);
    };
  }, [editor, active]);

  useEffect(() => {
    if (!gutter || !resource) return;
    return gutter.module.watchGitGutterBase(gutter.handle, resource);
  }, [gutter, resource]);
}
