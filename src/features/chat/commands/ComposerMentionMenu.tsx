import { useEffect, useMemo, useState, type RefObject } from "react";
import { truncateUtf8 } from "../../../domain/text";
import {
  nextWorkbenchQuickOpenStamp as nextQuickOpenStamp,
  queryWorkbenchQuickOpen as queryQuickOpen,
  readWorkbenchRecentFiles as recentFiles,
  type QuickOpenSlotMatch as QuickOpenMatch,
} from "../../../shared/state/workbenchSlots";
import type {
  SuggestionKeyEvent,
  TextFieldSuggestion,
  TextFieldSuggestionsState,
} from "../../../ui/textFieldSuggestionNavigation";
import {
  mentionRootQualifier,
  mentionToken,
  type MentionRoot,
} from "./composerMention";
import { ComposerSuggestionMenu } from "./ComposerSuggestionMenu";
import {
  useNativeTransitionEpoch,
  useOpenProjectId,
  useOpenProjectRoots,
} from "../../../app/workbenchReads";

const EMPTY_ROOTS: MentionRoot[] = [];

const MENTION_RESULT_LIMIT = 20;
/** The path index takes at most this many query bytes. */
const MENTION_QUERY_BYTES = 1024;
const REFRESH_RETRY_MS = 150;
const MAX_REFRESH_RETRIES = 40;

type Load =
  | { kind: "loading"; key: string }
  | {
      kind: "ready";
      key: string;
      results: QuickOpenMatch[];
      truncated: boolean;
    }
  | { kind: "error"; key: string; message: string };

function useMentionMatches(query: string): Load | null {
  const projectId = useOpenProjectId();
  const epoch = useNativeTransitionEpoch();
  const [session] = useState(() => nextQuickOpenStamp());
  const asked = truncateUtf8(query.trim(), MENTION_QUERY_BYTES);
  const key = projectId ? JSON.stringify([projectId, epoch, asked]) : "";
  const [load, setLoad] = useState<Load | null>(null);
  useEffect(() => {
    if (!projectId) return;
    let current = true;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const ask = (attempt: number, supersededOnce: boolean) => {
      queryQuickOpen({
        projectId,
        expectedTransitionEpoch: epoch,
        query: asked,
        limit: MENTION_RESULT_LIMIT,
        generation: nextQuickOpenStamp(),
        session,
        recent: recentFiles(projectId),
        browse: true,
      }).then(
        (response) => {
          if (!current) return;
          if (response.state !== "ready") {
            // Something newer stopped it, such as Quick Open: ask once more.
            if (!supersededOnce) ask(attempt, true);
            else
              setLoad({
                kind: "error",
                key,
                message: "The file search was interrupted. Type to retry.",
              });
            return;
          }
          setLoad({
            kind: "ready",
            key,
            results: response.results,
            truncated: response.truncated,
          });
          if (response.refreshing && attempt < MAX_REFRESH_RETRIES)
            retry = setTimeout(() => ask(attempt + 1, false), REFRESH_RETRY_MS);
        },
        (reason: unknown) => {
          if (current)
            setLoad({
              kind: "error",
              key,
              message:
                reason instanceof Error ? reason.message : String(reason),
            });
        },
      );
    };
    ask(0, false);
    return () => {
      current = false;
      clearTimeout(retry);
    };
  }, [asked, epoch, key, projectId, session]);
  if (!projectId) return null;
  return load ?? { kind: "loading", key };
}

function suggestion(
  match: QuickOpenMatch,
  roots: readonly MentionRoot[],
): TextFieldSuggestion | null {
  const qualifier = mentionRootQualifier(roots, match.rootId);
  const token = mentionToken(match.relativePath, qualifier);
  if (!token) return null;
  const root = qualifier && roots.find((r) => r.id === match.rootId)?.name;
  const shown = root ? `${root}/${match.relativePath}` : match.relativePath;
  const slash = shown.lastIndexOf("/");
  return {
    id: token,
    label: shown.slice(slash + 1),
    description: slash > 0 ? shown.slice(0, slash) : undefined,
    accessibleLabel: shown,
  };
}

function menuState(load: Load | null, query: string, matches: number) {
  const state: TextFieldSuggestionsState = !load
    ? { kind: "empty", title: "Open a project to mention its files." }
    : load.kind === "error"
      ? { kind: "error", title: "Files are unavailable.", detail: load.message }
      : load.kind === "loading"
        ? { kind: "loading", title: "Finding files…" }
        : matches === 0
          ? { kind: "empty", title: `No files match “${query}”.` }
          : { kind: "ready" };
  return state;
}

export function ComposerMentionMenu({
  anchorRef,
  keyHandlerRef,
  listboxId,
  onActiveOptionChange,
  onDismiss,
  onPick,
  onStatusChange,
  query,
}: {
  anchorRef: RefObject<HTMLElement | null>;
  keyHandlerRef: RefObject<((event: SuggestionKeyEvent) => boolean) | null>;
  listboxId: string;
  onActiveOptionChange: (optionId: string | null) => void;
  onDismiss: () => void;
  onPick: (token: string) => void;
  onStatusChange: (status: string) => void;
  query: string;
}) {
  const load = useMentionMatches(query);
  const results = useMemo(
    () => (load?.kind === "ready" ? load.results : []),
    [load],
  );
  const roots = useOpenProjectRoots() ?? EMPTY_ROOTS;
  const items = useMemo(
    () =>
      results.flatMap((match) => {
        const item = suggestion(match, roots);
        return item ? [item] : [];
      }),
    [results, roots],
  );
  const pick = (item: TextFieldSuggestion) => onPick(item.id);
  const state = menuState(load, query, items.length);
  const status =
    state.kind === "ready"
      ? `${items.length} ${items.length === 1 ? "file" : "files"}`
      : state.title;
  return (
    <ComposerSuggestionMenu
      anchorRef={anchorRef}
      ariaLabel="Mention a file"
      className="composer-mention-menu"
      items={items}
      keyHandlerRef={keyHandlerRef}
      listboxId={listboxId}
      loading={load?.kind === "loading"}
      onActiveOptionChange={onActiveOptionChange}
      onDismiss={onDismiss}
      onPick={pick}
      onStatusChange={onStatusChange}
      state={state}
      status={status}
      footer={
        load?.kind === "ready" && load.truncated
          ? "The project has more files than the index holds."
          : undefined
      }
    />
  );
}
