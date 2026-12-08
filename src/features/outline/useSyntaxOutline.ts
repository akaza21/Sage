import {
  readWorkbenchNavigationSnapshot as readOutlineTarget,
  subscribeWorkbenchStore as subscribeOutlineTarget,
} from "../../app/workbenchReads";
import { editorLanguageForPath } from "../files";
import { useEffect, useState } from "react";

import { type ResourceRef } from "../../domain/resourceIdentity";
import { contentText, type EditorContent } from "../files";
import type { OutlineSymbolKind, SyntaxOutline } from "./syntaxOutline";

const OUTLINE_SETTLE_MS = 200;

export type ActiveOutline =
  | { resource: ResourceRef; status: "ready"; outline: SyntaxOutline }
  | { resource: ResourceRef; status: "reading" | "unsupported" | "too-large" };

/** Read through a subscription, not a selector, so keystrokes do not re-render the Outline. */
export function useSyntaxOutline(): ActiveOutline | null {
  const [active, setActive] = useState<ActiveOutline | null>(null);

  useEffect(() => {
    let request = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let seenKey = "";
    let seenContent: EditorContent | null = null;

    const schedule = () => {
      const state = readOutlineTarget();
      const editor =
        state.activeEditor?.phase === "ready" ? state.activeEditor : null;
      const diffTab = !editor
        ? state.tabs.find(
            (t) => t.id === state.activeTabId && t.kind === "diff",
          )
        : null;
      const resource = editor?.resource ?? diffTab?.resource ?? null;
      if (!resource) {
        if (seenKey) {
          seenKey = "";
          seenContent = null;
          request += 1;
          clearTimeout(timer);
          setActive(null);
        }
        return;
      }
      const nextKey = `${editor ? "f" : diffTab!.id}:${resource.rootId}:${resource.relativePath}`;
      const nextContent = editor?.content ?? null;
      if (seenKey === nextKey && seenContent === nextContent) return;
      const changed = seenKey !== nextKey;
      seenKey = nextKey;
      seenContent = nextContent;
      const current = ++request;
      clearTimeout(timer);
      const avail = outlineAvailability(
        resource.relativePath,
        nextContent?.length ?? 0,
      );
      if (avail !== "available") return setActive({ resource, status: avail });
      setActive((prev) =>
        !changed && prev?.status === "ready"
          ? prev
          : { resource, status: "reading" },
      );
      timer = setTimeout(
        () => {
          void import("./syntaxOutline")
            .then(({ loadResourceOutline }) =>
              loadResourceOutline(
                resource,
                nextContent === null ? null : contentText(nextContent),
                () => current === request,
              ),
            )
            .then(
              (result) =>
                current === request && setActive({ resource, ...result }),
              () =>
                current === request &&
                setActive({ resource, status: "unsupported" }),
            );
        },
        changed ? 0 : OUTLINE_SETTLE_MS,
      );
    };

    schedule();
    const unsubscribe = subscribeOutlineTarget(schedule);
    return () => {
      request += 1;
      clearTimeout(timer);
      unsubscribe();
    };
  }, []);

  return active;
}

const MAX_OUTLINE_SOURCE_CHARS = 1024 * 1024;

type OutlineAvailability = "available" | "unsupported" | "too-large";

function outlineAvailability(
  path: string,
  length: number,
): OutlineAvailability {
  const language = editorLanguageForPath(path);
  if (language === "plain" || language === "html") return "unsupported";
  return length > MAX_OUTLINE_SOURCE_CHARS ? "too-large" : "available";
}

type OutlineCardKind =
  | "Function"
  | "Class"
  | "Type"
  | "Variable"
  | "Module"
  | "Heading"
  | "Property"
  | "Rule";

export function outlineKindLabel(kind: OutlineSymbolKind): OutlineCardKind {
  return (kind[0].toUpperCase() + kind.slice(1)) as OutlineCardKind;
}
