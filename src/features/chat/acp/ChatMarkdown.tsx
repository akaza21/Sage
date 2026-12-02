import {
  useEffect,
  useMemo,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";

import {
  admitHttpWebUrl,
  renderMarkdownPreview,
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
import { FileText, Folder, Globe2 } from "../../../ui/leanIcons";
import { useWorkbenchStore } from "../../../app/store";
import { openPaneBrowser } from "../../../workbench/AgentArtifactPaneControls";
import {
  findMatchingChatArtifact,
  inlineCandidatesFor,
  openChatArtifactView,
} from "../../../workbench/chatArtifactLinks";
import { useChatArtifacts } from "../../../workbench/chatArtifactsStore";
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
  const chatArtifacts = useChatArtifacts(fileReferenceOwner?.chatId);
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
        Promise.all(
          document.fileLinks.map((l) =>
            l.destination.startsWith("artifact:")
              ? Promise.resolve(null)
              : resolveFile(l.destination),
          ),
        ),
        Promise.all(
          inlineCandidates.map(async (raw) => {
            try {
              const normalized =
                raw.includes("\\") && !/^[A-Za-z]:\\/.test(raw)
                  ? raw.replaceAll("\\", "/")
                  : raw;
              const hit = normalized.endsWith("/")
                ? null
                : await resolveFile(normalized);
              if (hit) return [raw, { kind: "file" as const, ...hit }] as const;
              const rel = normalized.replace(/\/+$/, "");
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
  const chatId = fileReferenceOwner?.chatId;
  const renderLink = (index: number) => {
    const rawLink = document.fileLinks[index];
    const linkAction = (label: string, onClick: () => void) => (
      <button
        type="button"
        className="acp-resource-action"
        aria-label={label}
        onClick={onClick}
      >
        {rawLink.label}
      </button>
    );
    if (rawLink?.destination.startsWith("artifact:") && chatId) {
      const target = findMatchingChatArtifact(
        chatArtifacts,
        rawLink.destination,
      );
      if (target)
        return linkAction(`Open artifact ${target.title}`, () =>
          openChatArtifactView(chatId, target),
        );
    }
    const link = fileLinks[index];
    return link
      ? linkAction(`Open ${link.resource.relativePath}`, () =>
          openFileRef(link.resource, link.lineNumber),
        )
      : rawLink.label;
  };
  const renderWebLink = (href: string, children: ReactNode): ReactNode => {
    const url = admitHttpWebUrl(href);
    return url ? (
      <button
        type="button"
        className="markdown-web-link markdown-web-link--interactive"
        title={url}
        onClick={() => openPaneBrowser(url, chatId)}
      >
        {children}
      </button>
    ) : (
      <span className="markdown-web-link" title={href}>
        {children}
      </span>
    );
  };
  const renderInlineCode = (raw: string) => {
    const inlineChip = (
      kind: "artifact" | "file" | "folder" | "web",
      label: string,
      onClick: () => void,
      title?: string,
    ) => {
      const Icon =
        kind === "folder" ? Folder : kind === "web" ? Globe2 : FileText;
      return (
        <button
          type="button"
          className={`acp-inline-ref acp-inline-ref--${kind}`}
          aria-label={label}
          title={title}
          onClick={onClick}
        >
          <Icon size={12} aria-hidden="true" />
          <code>{raw}</code>
        </button>
      );
    };
    const webUrl = admitHttpWebUrl(raw);
    if (webUrl) {
      return inlineChip(
        "web",
        `Open ${webUrl} in browser`,
        () => openPaneBrowser(webUrl, chatId),
        webUrl,
      );
    }
    const ref = inlineRefs?.get(raw);
    if (!ref && chatId) {
      const artifactMatch = findMatchingChatArtifact(chatArtifacts, raw);
      if (artifactMatch)
        return inlineChip(
          "artifact",
          `Open artifact ${artifactMatch.title}`,
          () => openChatArtifactView(chatId, artifactMatch),
        );
    }
    if (!ref) return null;
    const isFolder = ref.kind === "folder";
    return inlineChip(
      ref.kind,
      `Open ${isFolder ? "folder " : ""}${ref.resource.relativePath}`,
      () =>
        isFolder
          ? fileReferenceOwner &&
            openAgentFolderInEditor(fileReferenceOwner, ref.resource)
          : openFileRef(ref.resource, ref.lineNumber),
    );
  };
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
        renderWebLink={renderWebLink}
        renderInlineCode={renderInlineCode}
        renderCode={(block) => {
          const isMermaid = block.language.toLowerCase() === "mermaid";
          const streamingMermaid = isMermaid && streaming && !block.fenceClosed;
          return isMermaid && !streamingMermaid ? (
            <MermaidFigureBoundary source={block.text} card />
          ) : (
            <ChatCodeBlock
              language={block.language}
              source={block.text}
              streaming={streamingMermaid}
            />
          );
        }}
      />
      {document.sourceLimitExceeded || document.truncated ? (
        <p>Chat preview truncated</p>
      ) : null}
    </div>
  );
}
