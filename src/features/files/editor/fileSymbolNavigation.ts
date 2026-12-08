import { readActiveEditor } from "../../../app/workbenchReads";
import {
  localSymbolNavigation,
  type OutlineNavigationSelection,
} from "../../../domain/outlineNavigation";
import { sameResource } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/resource";
import { parseWorkbenchSyntaxOutline } from "../../../shared/state/workbenchSlots";
import type { EditorAdapterHandle } from "./EditorAdapter";
import { contentText, sameContent } from "./editorContent";
import type { ActiveEditorState } from "./fileEditorController";

export type { OutlineNavigationSelection };

export async function navigateFileSymbol(
  input: EditorAdapterHandle | null,
  resource: ResourceRef | undefined,
  editor: ActiveEditorState | null,
  selection: OutlineNavigationSelection | undefined,
): Promise<string | null> {
  if (!input || !resource || !selection || editor?.phase !== "ready") {
    return "Local symbol navigation is unavailable.";
  }
  const { content } = editor;
  const text = contentText(content);
  const target = localSymbolNavigation(
    text,
    selection,
    await parseWorkbenchSyntaxOutline(resource.relativePath, text),
  );
  const current = readActiveEditor();
  if (
    current?.phase !== "ready" ||
    !sameResource(current.resource, resource) ||
    !sameContent(current.content, content)
  ) {
    return null;
  }
  if (!target) return "No declaration in this file for that name.";
  input.focus();
  input.setSelection(target.start, target.end);
  return "Moved to local symbol.";
}
