import {
  Box,
  Braces,
  ChevronRight,
  FileText,
  Folder,
  ListTree,
  SquareFunction,
} from "../../ui/leanIcons";
import { Target } from "../../ui/leanIconNodesLazy";
import { useMemo, useState, type CSSProperties } from "react";
import type { OutlineSymbol, OutlineSymbolKind } from "./syntaxOutline";
import { outlineKindLabel } from "./useSyntaxOutline";

const KIND_ICONS: Readonly<Record<OutlineSymbolKind, typeof Box>> = {
  function: SquareFunction,
  class: Box,
  type: Braces,
  variable: Target,
  module: Folder,
  heading: FileText,
  property: ListTree,
  rule: Braces,
};

interface OutlineTreeProps {
  symbols: readonly OutlineSymbol[];
  location: string;
  onOpen: (symbol: OutlineSymbol) => void;
}

export function OutlineTree({ symbols, location, onOpen }: OutlineTreeProps) {
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const keys = useMemo(() => outlineRowKeys(symbols), [symbols]);
  const rows = useMemo(
    () => visibleOutlineRows(symbols, keys, collapsed),
    [symbols, keys, collapsed],
  );
  const setRowCollapsed = ({ key, parent }: OutlineRow, next: boolean) => {
    if (!parent) return;
    setCollapsed((current) => {
      // Keep only rows the File still declares, so the set never outgrows
      // the current Outline however many edits came before.
      const live = new Set(keys);
      const updated = new Set([...current].filter((entry) => live.has(entry)));
      updated[next ? "add" : "delete"](key);
      return updated;
    });
  };

  return (
    <ul className="outline-surface__list" role="tree" aria-label="Symbols">
      {rows.map((row) => {
        const { symbol } = row;
        const kind = outlineKindLabel(symbol.kind);
        const Icon = KIND_ICONS[symbol.kind];
        return (
          <li
            key={row.key}
            className="outline-row"
            role="none"
            style={{ "--outline-depth": symbol.depth } as CSSProperties}
          >
            {row.parent ? (
              // The row itself is the keyboard target; this is for the pointer.
              <span
                className={`outline-row__twisty${
                  row.collapsed ? "" : " outline-row__twisty--expanded"
                }`}
                aria-hidden="true"
                onClick={() => setRowCollapsed(row, !row.collapsed)}
              >
                <ChevronRight />
              </span>
            ) : null}
            <button
              className="outline-card"
              type="button"
              role="treeitem"
              aria-level={symbol.depth + 1}
              aria-expanded={row.parent ? !row.collapsed : undefined}
              aria-label={`${kind}: ${symbol.name}. ${location}, line ${symbol.line}, column ${symbol.column}`}
              title={`${symbol.name} — ${location}:${symbol.line}:${symbol.column}`}
              onClick={() => onOpen(symbol)}
              onKeyDown={(event) => {
                const collapse = { ArrowLeft: true, ArrowRight: false }[
                  event.key
                ];
                if (collapse === undefined || !row.parent) return;
                event.preventDefault();
                setRowCollapsed(row, collapse);
              }}
            >
              <span className="outline-card__kind" aria-hidden="true">
                <Icon />
              </span>
              <span className="outline-card__name">{symbol.name}</span>
              <span className="sr-only">{kind}</span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

interface OutlineRow {
  key: string;
  symbol: OutlineSymbol;
  parent: boolean;
  collapsed: boolean;
}

/** Unlike an offset, a path of kinds and names survives edits above the symbol. */
function outlineRowKeys(symbols: readonly OutlineSymbol[]): string[] {
  const ancestors: string[] = [];
  const counts = new Map<string, number>();
  return symbols.map(({ depth, kind, name }) => {
    ancestors.length = depth;
    const base = `${ancestors[depth - 1] ?? ""}\n${kind}:${name}`;
    const ordinal = counts.get(base) ?? 0;
    counts.set(base, ordinal + 1);
    const key = `${base}#${ordinal}`;
    ancestors[depth] = key;
    return key;
  });
}

function visibleOutlineRows(
  symbols: readonly OutlineSymbol[],
  keys: readonly string[],
  collapsed: ReadonlySet<string>,
): OutlineRow[] {
  const rows: OutlineRow[] = [];
  let hiddenBelow = Number.POSITIVE_INFINITY;
  symbols.forEach((symbol, index) => {
    if (symbol.depth > hiddenBelow) return;
    hiddenBelow = Number.POSITIVE_INFINITY;
    const key = keys[index] ?? "";
    const parent = (symbols[index + 1]?.depth ?? -1) > symbol.depth;
    const isCollapsed = parent && collapsed.has(key);
    if (isCollapsed) hiddenBelow = symbol.depth;
    rows.push({ key, symbol, parent, collapsed: isCollapsed });
  });
  return rows;
}

export function outlineSummaryTitle(count: number, truncated = false): string {
  if (count <= 0) {
    return "No symbols";
  }
  if (truncated) {
    return `First ${count} Symbols`;
  }
  return count === 1 ? "1 Symbol" : `${count} Symbols`;
}
