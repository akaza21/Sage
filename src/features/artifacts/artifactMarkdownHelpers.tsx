import { useCallback, useEffect, useState, type ReactNode } from "react";
import { useWorkbenchStore } from "../../app/store";
import type { ResourceRef } from "../../domain/workbench";
import { acpDesktop } from "../../services/acpDesktop";
import { AlertTriangle, Info, ShieldCheck, Sparkles } from "../../ui/leanIcons";
import { openPaneBrowser } from "../../workbench/AgentArtifactPaneControls";
import { openAgentPaneView } from "../../workbench/agentPaneViewOpen";
import { useChatArtifacts } from "../../workbench/chatArtifactsStore";
import {
  admitHttpWebUrl,
  type MarkdownPreviewDocument,
} from "../files/markdownPreview";
import type { AlertKind } from "./artifactAnchor";

export const ALERT_ICONS: Record<AlertKind, typeof Info> = {
  note: Info,
  tip: Sparkles,
  important: ShieldCheck,
  warning: AlertTriangle,
  caution: AlertTriangle,
};

export function renderArtifactWebLink(
  href: string,
  children: ReactNode,
): ReactNode {
  const url = admitHttpWebUrl(href);
  return url ? (
    <button
      type="button"
      className="markdown-web-link markdown-web-link--interactive"
      title={url}
      onClick={() => openPaneBrowser(url)}
    >
      {children}
    </button>
  ) : (
    <span className="markdown-web-link" title={href}>
      {children}
    </span>
  );
}

/** Resolves workspace file and `artifact:` inline links inside Markdown artifacts. */
export function useArtifactMarkdownLinks(
  projectId: string,
  chatId: string,
  parsedDoc: MarkdownPreviewDocument,
) {
  const chatArtifacts = useChatArtifacts(chatId);
  const [resolvedLinks, setResolvedLinks] = useState<{
    document: MarkdownPreviewDocument;
    projectId: string;
    links: ({ resource: ResourceRef; lineNumber: number | null } | null)[];
  } | null>(null);

  useEffect(() => {
    let active = true;
    if (!projectId || parsedDoc.fileLinks.length === 0) return;
    void Promise.all(
      parsedDoc.fileLinks.map((link) =>
        link.destination.startsWith("artifact:")
          ? Promise.resolve(null)
          : acpDesktop
              .resolveChatFileReference(projectId, link.destination)
              .catch(() => null),
      ),
    ).then((links) => {
      if (active) setResolvedLinks({ document: parsedDoc, projectId, links });
    });
    return () => {
      active = false;
    };
  }, [projectId, parsedDoc]);

  const handleOpenLink = useCallback(
    (index: number) => {
      const link = parsedDoc.fileLinks[index];
      if (!link) return;
      if (link.destination.startsWith("artifact:")) {
        const targetId = link.destination.slice("artifact:".length).trim();
        const match = chatArtifacts.find(
          (item) => item.id === targetId || item.title === targetId,
        );
        if (match) {
          openAgentPaneView(
            { chatId, kind: "artifact", title: match.title, source: match.id },
            match.id,
          );
        }
        return;
      }
      const hit =
        resolvedLinks?.document === parsedDoc &&
        resolvedLinks.projectId === projectId
          ? resolvedLinks.links[index]
          : null;
      if (!hit) return;
      const store = useWorkbenchStore.getState();
      void store.openFile(hit.resource).then(() => {
        if (hit.lineNumber === null) return;
        const latest = useWorkbenchStore.getState();
        void latest.openFileLocation({
          projectId,
          transitionEpoch: latest.nativeTransitionEpoch,
          resource: hit.resource,
          lineNumber: hit.lineNumber,
          columnNumber: 1,
          selection: { kind: "caret" },
        });
      });
    },
    [chatArtifacts, chatId, parsedDoc, projectId, resolvedLinks],
  );

  return useCallback(
    (index: number) => {
      const link = parsedDoc.fileLinks[index];
      if (!link) return null;
      const resolved =
        resolvedLinks?.document === parsedDoc &&
        resolvedLinks.projectId === projectId
          ? resolvedLinks.links[index]
          : null;
      if (!resolved && !link.destination.startsWith("artifact:")) {
        return link.label;
      }
      return (
        <button
          type="button"
          className="artifact-inline-link"
          onClick={() => handleOpenLink(index)}
        >
          {link.label}
        </button>
      );
    },
    [handleOpenLink, parsedDoc, projectId, resolvedLinks],
  );
}
