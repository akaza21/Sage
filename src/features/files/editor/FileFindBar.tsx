import { isolateHistory } from "@codemirror/commands";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type KeyboardEvent,
  type RefObject,
} from "react";

import {
  ChevronDown,
  ChevronRight,
  X,
  CaseSensitive,
  Regex,
  Replace,
} from "../../../ui/leanIcons";
import {
  ChevronUp,
  ReplaceAll,
  WholeWord,
} from "../../../ui/leanIconNodesLazy";
import { usesMetaModifier } from "../../../ui/shortcutLabel";
import type { EditorAdapterHandle } from "./EditorAdapter";
import { clearMatches, showMatches } from "./findMarks";
import {
  MAX_EDITABLE_CONTENT_BYTES,
  MAX_EDITABLE_CONTENT_MIB,
  MAX_FIND_QUERY_LENGTH,
  contentText,
  type EditorContent,
} from "./editorContent";
import {
  createFindWorkerClient,
  findMatches,
  type FindMatches,
  type FindOptions,
} from "./inFileFind";

export interface FindOpenRequest {
  replace: boolean;
  seed: string | null;
}

export interface FindControl {
  move: (direction: 1 | -1) => void;
}

interface FileFindBarProps {
  request: FindOpenRequest;
  inputRef: RefObject<HTMLInputElement | null>;
  controlRef: RefObject<FindControl | null>;
  editorRef: RefObject<EditorAdapterHandle | null>;
  content: EditorContent;
  canReplace: boolean;
  onClose: () => void;
}

const remembered = {
  query: "",
  replacement: "",
  options: { caseSensitive: false, wholeWord: false, regex: false },
};

const ERRORS = {
  invalid: "Invalid pattern",
  inlineFlag: "Use Match case, not an inline flag",
  empty: "Pattern matches empty text",
  timeout: "Pattern stopped after 250 ms",
  unavailable: "Pattern search is unavailable",
};

const TOGGLES = [
  ["Match case", CaseSensitive, "caseSensitive", "KeyC"],
  ["Match whole word", WholeWord, "wholeWord", "KeyW"],
  ["Use regular expression", Regex, "regex", "KeyR"],
] as const;

// Past the ceiling a File is refused before any scan.
const large = (text: string) =>
  text.length > 64 * 1024 && text.length <= MAX_EDITABLE_CONTENT_BYTES;
type Found = { key: readonly unknown[]; matches: FindMatches };

const spawnWorker = () =>
  new Worker(new URL("./inFileFindWorker.ts", import.meta.url), {
    type: "module",
  });

export function FileFindBar({
  request,
  inputRef,
  controlRef,
  editorRef,
  content,
  canReplace,
  onClose,
}: FileFindBarProps) {
  const [query, setQuery] = useState(request.seed ?? remembered.query);
  const [replacement, setReplacement] = useState(remembered.replacement);
  const [options, setOptions] = useState<FindOptions>(remembered.options);
  const [replaceOpen, setReplaceOpen] = useState(request.replace);
  const [shownRequest, setShownRequest] = useState(request);
  const [anchor, setAnchor] = useState(
    () => editorRef.current?.selection().start ?? 0,
  );
  // Counts moves, so a move back to the same match still selects it.
  const [moves, setMoves] = useState(0);
  const [found, setFound] = useState<Found | null>(null);
  const replaceRef = useRef<HTMLInputElement>(null);
  const [client, replacer] = useMemo(
    () => [
      createFindWorkerClient(spawnWorker),
      createFindWorkerClient(spawnWorker),
    ],
    [],
  );
  if (request !== shownRequest) {
    setShownRequest(request);
    if (request.seed !== null) setQuery(request.seed);
    if (request.replace) setReplaceOpen(true);
  }

  // Debounce document edits to keep scans off the typing path; existing marks
  // map through edits while the search waits. Query and option changes search
  // immediately.
  const [searched, setSearched] = useState({ content, query, options });
  if (searched.query !== query || searched.options !== options)
    setSearched({ content, query, options });
  const fresh = searched.content === content;
  const replaced = useRef(false);
  useEffect(() => {
    if (fresh) return;
    const refresh = () => setSearched((s) => ({ ...s, content }));
    if (replaced.current) {
      replaced.current = false;
      return refresh();
    }
    const timer = setTimeout(refresh, 100);
    return () => clearTimeout(timer);
  }, [content, fresh]);
  const text = useMemo(() => contentText(searched.content), [searched.content]);
  const inWorker = query !== "" && (options.regex || large(text));
  const literal = useMemo(
    () => (inWorker ? null : findMatches({ content: text, query, options })),
    [inWorker, options, query, text],
  );
  const last =
    found && found.key[1] === query && found.key[2] === options ? found : null;
  const matches = literal ?? (last?.key[0] === text ? last.matches : null);
  const shown = matches ?? last?.matches ?? null;
  const ranges = useMemo(() => shown?.ranges ?? [], [shown]);
  const count = ranges.length / 2;
  let index = 0;
  while (index < count && ranges[index * 2]! < anchor) index++;
  index = count === 0 ? -1 : index % count;

  useEffect(() => {
    Object.assign(remembered, { query, replacement, options });
  });
  useEffect(() => {
    if (!inWorker) return;
    let live = true;
    const request = { content: text, query, options };
    void client.run(request).then((result) => {
      if (live && result)
        setFound({ key: [text, query, options], matches: result });
    });
    return () => void (live = false);
  }, [client, inWorker, options, query, text]);
  const focus = (el: HTMLInputElement | null) => {
    el?.focus();
    el?.select();
  };
  useEffect(() => {
    const box = replaceRef.current;
    focus(
      shownRequest.replace && query && box && !box.disabled
        ? box
        : inputRef.current,
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps -- refocuses find or replace input only when the open request changes
  }, [inputRef, shownRequest]);

  // Keyed on the search, not the content, so typing in the editor with the bar
  // open keeps the caret.
  const selectKey = `${anchor}\0${moves}\0${query}\0${Object.values(options).join()}`;
  const selectedRef = useRef<[string, number, number]>(["", -1, -1]);
  useEffect(() => {
    const editor = editorRef.current;
    if (!editor || !matches || !fresh) return;
    showMatches(editor.view(), ranges, index);
    const [prevKey, prevStart, prevEnd] = selectedRef.current;
    if (prevKey === selectKey) return;
    const { start, end } = editor.selection();
    const from = index < 0 ? -1 : ranges[index * 2]!;
    const to = index < 0 ? -1 : ranges[index * 2 + 1]!;
    selectedRef.current = [selectKey, from, to];
    if (index >= 0) editor.setSelection(from, to);
    else if (start === prevStart && end === prevEnd)
      editor.setSelection(start, start);
  }, [editorRef, fresh, index, matches, ranges, selectKey]);
  useEffect(
    () => () => {
      client.dispose();
      replacer.dispose();
      showMatches(editorRef.current?.view(), [], -1);
    },
    [client, editorRef, replacer],
  );

  const pendingMove = useRef<1 | -1 | null>(null);
  const move = (direction: 1 | -1) => {
    pendingMove.current = matches && fresh ? null : direction;
    if (!fresh) setSearched((s) => ({ ...s, content }));
    if (pendingMove.current || count === 0) return;
    const { start, end } = editorRef.current?.selection() ?? {
      start: 0,
      end: 0,
    };
    let next = direction === 1 ? 0 : count - 1;
    for (let at = 0; at < count; at++) {
      const from = ranges[at * 2]!;
      if (direction === 1 ? from >= end : from < start) {
        next = at;
        if (direction === 1) break;
      }
    }
    setAnchor(ranges[next * 2]!);
    setMoves((value) => value + 1);
  };
  useEffect(() => {
    controlRef.current = { move };
    // A move asked for while a pattern search ran applies to its result.
    if (matches && fresh && pendingMove.current) move(pendingMove.current);
  });

  async function replace(all: boolean) {
    const view = editorRef.current?.view();
    if (!canReplace || !view) return;
    const { doc, readOnly, selection } = view.state;
    if (readOnly) return;
    const content = doc.toString();
    const request = { content, query, options, replacement, limit: Infinity };
    const result =
      options.regex || large(content)
        ? await replacer.run(request)
        : findMatches(request);
    if (!result || view.state.doc !== doc) return;
    if (result.error)
      return setFound({ key: [text, query, options], matches: result });
    const hits = result.ranges;
    const { from, to } = selection.main;
    let first = 0;
    let end = hits.length / 2;
    if (!all) {
      while (first < end && hits[first * 2] !== from) first++;
      if (first === end || hits[first * 2 + 1] !== to) return move(1);
      end = first + 1;
    }
    const changes = [];
    for (let match = first; match < end; match += 1) {
      changes.push({
        from: hits[match * 2]!,
        to: hits[match * 2 + 1]!,
        insert: result.inserts?.[match] ?? replacement,
      });
    }
    if (changes.length === 0) return;
    // One transaction, so Replace all is a single undo step.
    view.dispatch({
      changes,
      effects: all ? clearMatches() : [],
      annotations: isolateHistory.of("full"),
      userEvent: `input.replace${all ? ".all" : ""}`,
    });
    replaced.current = true;
    if (!all) setAnchor(changes[0]!.from + changes[0]!.insert.length);
  }

  const toggle = (option: keyof FindOptions) =>
    setOptions((value) => ({ ...value, [option]: !value[option] }));
  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const { altKey, metaKey, ctrlKey, shiftKey, key, target } = event;
    const find = inputRef.current;
    const [from, to] = shiftKey
      ? [replaceRef.current, find]
      : [find, replaceRef.current];
    if (
      key === "Tab" &&
      !(altKey || metaKey || ctrlKey) &&
      target === from &&
      to &&
      !to.disabled
    ) {
      event.preventDefault();
      return focus(to);
    }
    if (key === "Enter" && (target === from || target === to)) {
      event.preventDefault();
      if (target === find) move(shiftKey ? -1 : 1);
      else
        void replace(
          !shiftKey &&
            (usesMetaModifier() ? metaKey && !altKey : ctrlKey && altKey),
        );
      return;
    }
    const option = TOGGLES.find((entry) => entry[3] === event.code)?.[2];
    if (!option || !altKey || ctrlKey || shiftKey) return;
    if (metaKey !== usesMetaModifier()) return;
    event.preventDefault();
    toggle(option);
  }

  const truncated = shown?.truncated === true;
  const noMatches = count === 0;
  const noReplace = !canReplace || noMatches;
  const status = !query
    ? "No query"
    : !shown
      ? "Searching…"
      : shown.error
        ? ERRORS[shown.error]
        : shown.contentLimitExceeded
          ? `File exceeds the ${MAX_EDITABLE_CONTENT_MIB} MiB Find limit`
          : noMatches
            ? "No matches"
            : `${index + 1} of ${count}${truncated ? "+" : ""} ${count === 1 && !truncated ? "match" : "matches"}`;
  const button = (
    label: string,
    Icon: ComponentType<{ size: number; "aria-hidden": "true" }>,
    onClick: () => void,
    extra: { disabled?: boolean; pressed?: boolean } = {},
  ) => (
    <button
      key={label}
      className="icon-button editor-find__button"
      type="button"
      aria-label={label}
      aria-pressed={extra.pressed}
      disabled={extra.disabled}
      onClick={onClick}
    >
      <Icon size={14} aria-hidden="true" />
    </button>
  );

  const Expand = replaceOpen ? ChevronDown : ChevronRight;
  return (
    <div
      className={`editor-find editor-find--overlay${replaceOpen ? " editor-find--replacing" : ""}`}
      role="search"
      aria-label="Find in file"
      onKeyDown={onKeyDown}
    >
      <button
        className="icon-button editor-find__button editor-find__expand"
        type="button"
        aria-label="Toggle Replace"
        aria-expanded={replaceOpen}
        onClick={() => setReplaceOpen((open) => !open)}
      >
        <Expand size={14} aria-hidden="true" />
      </button>
      <div className="editor-find__field">
        <label className="editor-find__query">
          <input
            ref={inputRef}
            type="text"
            aria-label="Find text"
            placeholder="Find"
            maxLength={MAX_FIND_QUERY_LENGTH}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>
        {TOGGLES.map(([label, Icon, option]) =>
          button(label, Icon, () => toggle(option), {
            pressed: options[option],
          }),
        )}
      </div>
      <span className="editor-find__status" role="status">
        {status}
      </span>
      {button("Previous match", ChevronUp, () => move(-1), {
        disabled: noMatches,
      })}
      {button("Next match", ChevronDown, () => move(1), {
        disabled: noMatches,
      })}
      {button("Close find", X, onClose)}
      {replaceOpen ? (
        <div className="editor-find__replace">
          <div className="editor-find__field">
            <label className="editor-find__query">
              <input
                ref={replaceRef}
                type="text"
                aria-label="Replace text"
                placeholder="Replace"
                disabled={!canReplace}
                value={replacement}
                onChange={(event) => setReplacement(event.target.value)}
              />
            </label>
          </div>
          <div className="editor-find__actions">
            {button("Replace", Replace, () => void replace(false), {
              disabled: noReplace,
            })}
            {button("Replace all", ReplaceAll, () => void replace(true), {
              disabled: noReplace,
            })}
          </div>
        </div>
      ) : null}
    </div>
  );
}
