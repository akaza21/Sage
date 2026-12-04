import type { OutlineSymbolKind } from "./syntaxOutline";

export type OutlineCardKind =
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

export function outlineSummaryTitle(count: number, truncated = false): string {
  if (count <= 0) {
    return "No symbols";
  }
  if (truncated) {
    return `First ${count} Symbols`;
  }
  return count === 1 ? "1 Symbol" : `${count} Symbols`;
}
