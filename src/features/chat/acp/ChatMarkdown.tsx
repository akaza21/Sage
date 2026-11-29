import { useEffect, useMemo, useState, type CSSProperties } from "react";

import {
  renderMarkdownPreview,
  type InlineFormat,
  type MarkdownPreviewDocument,
} from "../../files/markdownPreview";
import {
  renderMarkdownStream,
  type MarkdownStream,
} from "../../files/markdownStream";
import { markdownListMarkerWidth } from "../../files/markdownTextLocations";
import { MarkdownBlocks } from "../../files/MarkdownBlocks";
import { resourceKey } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/workbench";
import type { AgentArtifactOwner } from "../../../domain/agentArtifact";
import { acpDesktop } from "../../../services/acpDesktop";
import {
  agentArtifactOwnerIsCurrent,
  openAgentArtifact,
  openAgentFolderInEditor,
} from "../../../app/openAgentArtifact";
import { FileText, Folder } from "../../../ui/leanIcons";
import { useWorkbenchStore } from "../../../app/store";
import { MermaidFigureBoundary } from "./MermaidFigureBoundary";
import { ChatCodeBlock } from "./ChatCodeBlock";
import type { StreamRuns } from "./streamTail";
import type nextStreamRuns from "./streamTail";

// Loaded lazily to stay out of the first Chat; text streams undecorated until
// it is ready (s5/f0309).
let tracker: typeof nextStreamRuns | null = null;
let loading: Promise<void> | null = null;

export const streamRunTracker = () => tracker;

export function loadStreamRuns(): Promise<void> {
  loading ??= import("./streamTail").then(
    (module) => {
      tracker = module.default;
    },
    () => {
      // A failed import is retried by the next streamed answer.
      loading = null;
    },
  );
  return loading;
}

void loadStreamRuns();

// Existing blocks are settled on remount so they do not flash.
function settleMountedStream(element: HTMLDivElement | null) {
  for (const animation of element?.getAnimations?.({ subtree: true }) ?? [])
    if ((animation as CSSAnimation).animationName === "acp-stream-in")
      animation.finish();
}

const BAD_INLINE_CH = /[\s\\?#<>*`"'=()[\]]/;

function inlineCandidatesFor(formats: MarkdownPreviewDocument["formats"]) {
  const out: string[] = [];
  const visit = (spans: InlineFormat[]) => {
    for (const s of spans) {
      if (out.length >= 32) return;
      if (typeof s === "string" || "link" in s) continue;
      if (
        s.tag === "code" &&
        s.children.length === 1 &&
        typeof s.children[0] === "string"
      ) {
        const t = s.children[0];
        if (
          t.length <= 256 &&
          !out.includes(t) &&
          !BAD_INLINE_CH.test(t) &&
          !t.startsWith("/") &&
          !t.includes("..") &&
          !t.includes("://") &&
          !t.includes("node_modules") &&
          !t.startsWith(".git") &&
          (t.includes("/") || /\.[A-Za-z\d]{1,8}(?::\d+)*$/.test(t))
        )
          out.push(t);
      } else {
        visit(s.children);
      }
    }
  };
  for (const entry of formats) visit(entry.spans);
  return out;
}

export function ChatMarkdown({
  text,
  streaming = false,
  fileReferenceOwner,
}: {
  text: string;
  streaming?: boolean;
  fileReferenceOwner?: AgentArtifactOwner;
}) {
  const [parsed, setParsed] = useState<MarkdownStream & { input: string }>(
    () => ({
      input: text,
      ...(streaming
        ? renderMarkdownStream(text)
        : { source: text, document: renderMarkdownPreview(text) }),
    }),
  );
  let current = parsed;
  if (parsed.input !== text) {
    current = {
      input: text,
      ...(streaming
        ? renderMarkdownStream(text, parsed)
        : { source: text, document: renderMarkdownPreview(text) }),
    };
    setParsed(current);
  }
  const document = current.document;
  // Appended spans are retained so older fades finish while new words trail.
  const [stream, setStream] = useState<{
    text: string;
    document: typeof document;
    runs?: StreamRuns | null;
  }>(() => ({ text, document }));
  const trackRuns = streaming ? streamRunTracker() : null;
  if (stream.text !== text)
    setStream({
      text,
      document,
      runs: trackRuns?.(stream.runs, stream.document, document),
    });
  const streamRuns = streaming && stream.text === text ? stream.runs : null;
  useEffect(() => {
    if (streaming) void loadStreamRuns();
  }, [streaming]);
  const listMarkerWidth = useMemo(
    () => markdownListMarkerWidth(document.blocks),
    [document],
  );
  const ownerKey = fileReferenceOwner
    ? JSON.stringify([
        fileReferenceOwner.projectId,
        fileReferenceOwner.chatId,
        fileReferenceOwner.sessionId,
      ])
    : null;
  const projectId = fileReferenceOwner?.projectId;
  const inlineCandidates = useMemo(
    () => inlineCandidatesFor(document.formats),
    [document],
  );
  const [resolvedLinks, setResolvedLinks] = useState<{
    document: typeof document;
    ownerKey: string;
    links: ({
      resource: ResourceRef;
      lineNumber: number | null;
    } | null)[];
    inlineRefs: ReadonlyMap<
      string,
      | { kind: "file"; resource: ResourceRef; lineNumber: number | null }
      | { kind: "folder"; resource: ResourceRef }
    >;
  } | null>(null);
  useEffect(() => {
    let current = true;
    if (ownerKey && projectId) {
      const resolveFile = (dest: string) =>
        acpDesktop.resolveChatFileReference(projectId, dest).catch(() => null);
      void Promise.all([
        Promise.all(document.fileLinks.map((l) => resolveFile(l.destination))),
        Promise.all(
          inlineCandidates.map(async (raw) => {
            try {
              const hit = raw.endsWith("/") ? null : await resolveFile(raw);
              if (hit) return [raw, { kind: "file" as const, ...hit }] as const;
              const rel = raw.replace(/\/+$/, "");
              const wb = useWorkbenchStore.getState();
              const root =
                wb.project?.id === projectId ? wb.project.roots[0] : null;
              if (
                root &&
                rel &&
                !rel.includes(":") &&
                (raw.endsWith("/") ||
                  (rel.includes("/") &&
                    !rel.slice(rel.lastIndexOf("/") + 1).includes(".")))
              ) {
                const slash = rel.lastIndexOf("/");
                const parent: ResourceRef = {
                  rootId: root.id,
                  relativePath: slash >= 0 ? rel.slice(0, slash) : "",
                };
                const key = resourceKey(parent);
                if (wb.directoryListings[key]?.phase !== "ready")
                  await wb.loadDirectory(parent);
                const list =
                  useWorkbenchStore.getState().directoryListings[key];
                if (
                  list?.phase === "ready" &&
                  list.value.entries.some(
                    (e) =>
                      e.kind === "directory" && e.name === rel.slice(slash + 1),
                  )
                )
                  return [
                    raw,
                    {
                      kind: "folder" as const,
                      resource: { rootId: root.id, relativePath: rel },
                    },
                  ] as const;
              }
            } catch {
              // Keep plain code when verification fails.
            }
            return [raw, null] as const;
          }),
        ),
      ]).then(([links, inlineEntries]) => {
        if (current)
          setResolvedLinks({
            document,
            ownerKey,
            links,
            inlineRefs: new Map(
              inlineEntries.filter(
                (
                  e,
                ): e is [
                  string,
                  (
                    | {
                        kind: "file";
                        resource: ResourceRef;
                        lineNumber: number | null;
                      }
                    | { kind: "folder"; resource: ResourceRef }
                  ),
                ] => e[1] !== null,
              ),
            ),
          });
      });
    }
    return () => {
      current = false;
    };
  }, [document, inlineCandidates, ownerKey, projectId]);
  const fileLinks =
    resolvedLinks?.document === document && resolvedLinks.ownerKey === ownerKey
      ? resolvedLinks.links
      : [];
  const inlineRefs =
    resolvedLinks?.document === document && resolvedLinks.ownerKey === ownerKey
      ? resolvedLinks.inlineRefs
      : null;
  const openFileRef = (resource: ResourceRef, lineNumber: number | null) => {
    if (!fileReferenceOwner) return;
    void (async () => {
      const opened = await openAgentArtifact({
        owner: fileReferenceOwner,
        target: "file",
        resource,
      });
      if (!opened || lineNumber === null) return;
      const workbench = useWorkbenchStore.getState();
      if (
        !agentArtifactOwnerIsCurrent(
          fileReferenceOwner,
          workbench.projectGeneration,
        )
      )
        return;
      await workbench.openFileLocation({
        projectId: fileReferenceOwner.projectId,
        transitionEpoch: workbench.nativeTransitionEpoch,
        resource,
        lineNumber,
        columnNumber: 1,
        selection: { kind: "caret" },
      });
    })();
  };
  const renderLink = (index: number) => {
    const link = fileLinks[index];
    if (!link) return document.fileLinks[index].label;
    return (
      <button
        type="button"
        className="acp-resource-action"
        aria-label={`Open ${link.resource.relativePath}`}
        onClick={() => openFileRef(link.resource, link.lineNumber)}
      >
        {document.fileLinks[index].label}
      </button>
    );
  };
  const renderInlineCode = inlineRefs?.size
    ? (raw: string) => {
        const ref = inlineRefs.get(raw);
        if (!ref) return null;
        const isFolder = ref.kind === "folder";
        const Icon = isFolder ? Folder : FileText;
        return (
          <button
            type="button"
            className={`acp-inline-ref acp-inline-ref--${ref.kind}`}
            aria-label={
              isFolder
                ? `Open folder ${ref.resource.relativePath}`
                : `Open ${ref.resource.relativePath}`
            }
            onClick={() =>
              isFolder
                ? fileReferenceOwner &&
                  openAgentFolderInEditor(fileReferenceOwner, ref.resource)
                : openFileRef(ref.resource, ref.lineNumber)
            }
          >
            <Icon size={12} aria-hidden="true" />
            <code>{raw}</code>
          </button>
        );
      }
    : undefined;
  return (
    <div
      ref={settleMountedStream}
      className="acp-markdown"
      style={
        { "--chat-list-marker-width": `${listMarkerWidth}ch` } as CSSProperties
      }
    >
      <MarkdownBlocks
        document={document}
        streamRuns={streamRuns}
        renderLink={renderLink}
        renderInlineCode={renderInlineCode}
        renderCode={(block) =>
          block.language.toLowerCase() === "mermaid" &&
          !(streaming && !block.fenceClosed) ? (
            <MermaidFigureBoundary source={block.text} card />
          ) : (
            <ChatCodeBlock
              language={block.language}
              source={block.text}
              streaming={
                streaming &&
                !block.fenceClosed &&
                block.language.toLowerCase() === "mermaid"
              }
            />
          )
        }
      />
      {document.sourceLimitExceeded || document.truncated ? (
        <p>Chat preview truncated</p>
      ) : null}
    </div>
  );
}
