import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { useEditorSettingsStore } from "../../shared/state/editorSettingsStore";
import { utf8ByteLength } from "../../domain/text";
import { subscribeWorkspaceNotifySearch } from "../../shared/state/workspaceNotifyBus";
import {
  sameSearchSettings,
  searchSettingFields,
} from "./workspaceSearchLimits";
import type {
  WorkspaceSearchGateway,
  WorkspaceSearchResponse,
} from "./workspaceSearchDomain";
import { loadWorkspaceSearchChecks } from "./api/workspaceSearchDesktop";
import { WORKSPACE_SEARCH_LIMITS } from "./workspaceSearchLimits";

type WorkspaceSearchPhase = "idle" | "searching" | "results" | "error";

export interface WorkspaceSearchState {
  phase: WorkspaceSearchPhase;
  query: string;
  caseSensitive: boolean;
  wholeWord: boolean;
  useRegex: boolean;
  includePatternText: string;
  excludePatternText: string;
  response: WorkspaceSearchResponse | null;
  pages: WorkspaceSearchResponse[];
  error: string | null;
}

interface UseWorkspaceSearchOptions {
  projectId: string | null;
  transitionEpoch: number;
  indexGeneration: number;
  gateway: WorkspaceSearchGateway;
  restoredState?: WorkspaceSearchState;
  onStateSnapshot?: (state: WorkspaceSearchState) => void;
}

const LIVE_SEARCH_DEBOUNCE_MS = 250;

const initialState = (): WorkspaceSearchState => ({
  phase: "idle",
  query: "",
  caseSensitive: false,
  wholeWord: false,
  useRegex: false,
  includePatternText: "",
  excludePatternText: "",
  response: null,
  pages: [],
  error: null,
});

/** A brace that opens no whole `{…}` group is an ordinary character. */
function splitFilterField(value: string): string[] {
  const pieces = value.match(/(?:[^,{]|\{[^{}]*\}|\{)+/g) ?? [];
  return pieces.map((piece) => piece.trim()).filter(Boolean);
}

/** Returns `null` on overflow so the caller refuses the whole field instead of sending part of it. */
function expandBraces(
  piece: string,
  limit: number,
  maxBytes: number,
): string[] | null {
  const groups = /\{([^{}]*)\}/g;
  let results = [""];
  let end = 0;
  for (let group = groups.exec(piece); group; group = groups.exec(piece)) {
    const head = piece.slice(end, group.index);
    const next = new Set<string>();
    for (const prefix of results) {
      for (const choice of group[1].split(",")) {
        // UTF-16 length never exceeds the UTF-8 byte length.
        const text = prefix + head + choice;
        if (text.length > maxBytes || next.add(text).size > limit) return null;
      }
    }
    results = [...next];
    end = groups.lastIndex;
  }
  return results.map((prefix) => prefix + piece.slice(end));
}

/**
 * Reads one include or exclude glob piece in Sage's whole-path
 * dialect: a name with no `/` matches at any depth (and, without wildcards,
 * everything below it too), a trailing `/` means the folder's contents and a
 * leading `./` anchors to the root. A piece that names a path is unchanged.
 */
function expandFilterPiece(piece: string): string[] {
  const normalized = piece.replaceAll("\\", "/");
  const pattern = normalized.replace(/^(?:\.\/)+/, "");
  const anchored = pattern !== normalized;
  const folder = pattern.replace(/\/+$/, "");
  if (folder !== pattern) return folder ? [`${folder}/**`] : [];
  if (!pattern) return [];
  if (pattern === "**") return [pattern];
  if (pattern.includes("/")) {
    return /[*?]/.test(pattern) ? [pattern] : [pattern, `${pattern}/**`];
  }
  const prefixed = anchored ? pattern : `**/${pattern}`;
  return /[*?]/.test(pattern) ? [prefixed] : [prefixed, `${prefixed}/**`];
}

/** Null when the patterns exceed the limits. */
function filterPatterns(value: string): string[] | null {
  const { filterPatterns: limit, filterBytes } = WORKSPACE_SEARCH_LIMITS;
  const patterns = new Set<string>();
  for (const piece of splitFilterField(value)) {
    const choices = expandBraces(piece, limit, filterBytes);
    if (!choices) return null;
    for (const choice of choices) {
      for (const pattern of expandFilterPiece(choice.trim())) {
        if (patterns.add(pattern).size > limit) return null;
      }
    }
  }
  return [...patterns];
}

function searchFilters(includeText: string, excludeText: string) {
  const includePatterns = filterPatterns(includeText);
  const excludePatterns = filterPatterns(excludeText);
  if (
    !includePatterns ||
    !excludePatterns ||
    utf8ByteLength([...includePatterns, ...excludePatterns].join("")) >
      WORKSPACE_SEARCH_LIMITS.filterBytes
  ) {
    throw new Error("workspace Search path filters are invalid");
  }
  return { includePatterns, excludePatterns };
}

type CriterionKey = Exclude<
  keyof WorkspaceSearchState,
  "phase" | "response" | "pages" | "error"
>;

const clearedResults = {
  phase: "idle",
  response: null,
  pages: [],
  error: null,
} satisfies Partial<WorkspaceSearchState>;

export function useWorkspaceSearch({
  projectId,
  transitionEpoch,
  indexGeneration,
  gateway,
  restoredState,
  onStateSnapshot,
}: UseWorkspaceSearchOptions) {
  const [state, setState] = useState<WorkspaceSearchState>(
    () => restoredState ?? initialState(),
  );
  const useIgnoreFiles = useEditorSettingsStore(
    (store) => store.settings["search.useIgnoreFiles"],
  );
  const filesExclude = useEditorSettingsStore(
    (store) => store.settings["files.exclude"],
  );
  const active = useRef<AbortController | null>(null);
  const generation = useRef(0);
  const debounceTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingLiveSearch = useRef(false);
  const contextKey = `${projectId ?? ""}\0${transitionEpoch}\0${indexGeneration}`;
  const lastContextKey = useRef(contextKey);

  const clearDebounce = useCallback(() => {
    if (debounceTimer.current !== null) {
      clearTimeout(debounceTimer.current);
      debounceTimer.current = null;
    }
  }, []);

  // Retire the previous context before the input can accept events. A passive
  // reset can erase typing on a freshly revealed lazy surface.
  useLayoutEffect(() => {
    if (lastContextKey.current !== contextKey) {
      lastContextKey.current = contextKey;
      clearDebounce();
      pendingLiveSearch.current = false;
      generation.current += 1;
      active.current?.abort();
      active.current = null;
      setState(initialState());
    }
    return () => {
      clearDebounce();
      active.current?.abort();
    };
  }, [clearDebounce, contextKey]);

  const retireCriteria = useCallback(() => {
    clearDebounce();
    generation.current += 1;
    active.current?.abort();
    active.current = null;
  }, [clearDebounce]);

  useEffect(
    () =>
      useEditorSettingsStore.subscribe((store, previous) => {
        if (sameSearchSettings(store.settings, previous.settings)) return;
        retireCriteria();
        pendingLiveSearch.current = false;
        setState((current) => ({ ...current, ...clearedResults }));
      }),
    [retireCriteria],
  );

  const setCriterion = useCallback(
    <K extends CriterionKey>(key: K, value: WorkspaceSearchState[K]) => {
      retireCriteria();
      pendingLiveSearch.current = true;
      setState((current) => ({ ...current, ...clearedResults, [key]: value }));
    },
    [retireCriteria],
  );
  const setters = useMemo(
    () => ({
      setQuery: (query: string) => setCriterion("query", query),
      setCaseSensitive: (on: boolean) => setCriterion("caseSensitive", on),
      setWholeWord: (on: boolean) => setCriterion("wholeWord", on),
      setUseRegex: (on: boolean) => setCriterion("useRegex", on),
      setIncludePatternText: (text: string) =>
        setCriterion("includePatternText", text),
      setExcludePatternText: (text: string) =>
        setCriterion("excludePatternText", text),
    }),
    [setCriterion],
  );

  const cancel = useCallback(() => {
    clearDebounce();
    pendingLiveSearch.current = false;
    generation.current += 1;
    active.current?.abort();
    active.current = null;
    setState((current) => ({ ...current, ...clearedResults }));
  }, [clearDebounce]);

  const runSearch = useCallback(
    async (more: boolean, background = false) => {
      clearDebounce();
      pendingLiveSearch.current = false;
      const query = state.query.trim();
      const token = more ? state.pages.at(-1)?.continuationToken : null;
      if (more) {
        if (
          !projectId ||
          !query ||
          !token ||
          state.pages.length >= WORKSPACE_SEARCH_LIMITS.continuationPages
        ) {
          return;
        }
      } else if (!projectId || !query) {
        setState((current) => ({
          ...current,
          phase: "error",
          response: null,
          error: projectId
            ? "Enter text to search for."
            : "Open a project before searching.",
        }));
        return;
      }

      active.current?.abort();
      const controller = new AbortController();
      active.current = controller;
      const requestGeneration = generation.current + 1;
      generation.current = requestGeneration;
      const fresh = more ? {} : { query, response: null };
      if (!background) {
        setState((current) => ({
          ...current,
          ...fresh,
          phase: "searching",
          error: null,
        }));
      }

      const checksLoad = loadWorkspaceSearchChecks();
      // A failed load surfaces where it is awaited, not as an unhandled one.
      void checksLoad.catch(() => undefined);
      try {
        const response = await gateway.search(
          {
            projectId,
            expectedTransitionEpoch: transitionEpoch,
            indexGeneration,
            continuationToken: token ?? null,
            query,
            caseSensitive: state.caseSensitive,
            wholeWord: state.wholeWord,
            ...(state.useRegex ? { useRegex: true } : {}),
            ...searchFilters(
              state.includePatternText,
              state.excludePatternText,
            ),
            ...searchSettingFields(useIgnoreFiles, filesExclude),
          },
          controller.signal,
        );
        const checks = await checksLoad;
        if (
          controller.signal.aborted ||
          generation.current !== requestGeneration
        ) {
          return;
        }
        const validated = checks.parseWorkspaceSearchResponse(response);
        if (
          validated.projectId !== projectId ||
          validated.transitionEpoch !== transitionEpoch ||
          validated.indexGeneration !== indexGeneration ||
          validated.query !== query
        ) {
          throw new Error("invalid workspace Search response");
        }
        active.current = null;
        setState((current) => ({
          ...current,
          phase: "results",
          response: validated,
          pages: more
            ? [...current.pages, validated].slice(
                0,
                WORKSPACE_SEARCH_LIMITS.continuationPages,
              )
            : [validated],
          error: null,
        }));
      } catch (error: unknown) {
        if (
          controller.signal.aborted ||
          generation.current !== requestGeneration
        ) {
          return;
        }
        active.current = null;
        setState((current) => ({
          ...current,
          ...fresh,
          phase: "error",
          error: errorMessage(error),
        }));
      }
    },
    [
      clearDebounce,
      gateway,
      indexGeneration,
      projectId,
      state.caseSensitive,
      state.wholeWord,
      state.useRegex,
      state.includePatternText,
      state.excludePatternText,
      useIgnoreFiles,
      filesExclude,
      state.pages,
      state.query,
      transitionEpoch,
    ],
  );
  const submit = useCallback(() => runSearch(false), [runSearch]);
  const continueSearch = useCallback(() => runSearch(true), [runSearch]);

  useEffect(() => {
    loadWorkspaceSearchChecks().catch(() => undefined);
  }, []);

  const submitRef = useRef(submit);
  submitRef.current = submit;
  const stateRef = useRef(state);
  stateRef.current = state;

  useEffect(() => {
    onStateSnapshot?.(state);
  }, [onStateSnapshot, state]);

  useEffect(() => {
    if (!pendingLiveSearch.current || !projectId || !state.query.trim()) return;
    clearDebounce();
    debounceTimer.current = setTimeout(() => {
      debounceTimer.current = null;
      if (pendingLiveSearch.current && stateRef.current.query.trim()) {
        void submitRef.current();
      }
    }, LIVE_SEARCH_DEBOUNCE_MS);
    return clearDebounce;
  }, [
    clearDebounce,
    projectId,
    state.caseSensitive,
    state.excludePatternText,
    state.includePatternText,
    state.query,
    state.useRegex,
    state.wholeWord,
  ]);

  const runSearchRef = useRef(runSearch);
  runSearchRef.current = runSearch;

  useEffect(() => {
    return subscribeWorkspaceNotifySearch((notice) => {
      if (
        notice.projectId !== projectId ||
        notice.projectGeneration !== indexGeneration ||
        notice.transitionEpoch !== transitionEpoch ||
        stateRef.current.phase !== "results" ||
        stateRef.current.pages.length > 1 ||
        (notice.kind === "ignored" &&
          useEditorSettingsStore.getState().settings["search.useIgnoreFiles"])
      ) {
        return;
      }
      void runSearchRef.current(false, true);
    });
  }, [indexGeneration, projectId, transitionEpoch]);

  return {
    state,
    ...setters,
    submit,
    continueSearch,
    cancel,
    refresh: submit,
  };
}
import { errorMessage } from "../../domain/errors";
