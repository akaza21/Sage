export type MarkdownBlock =
  | { kind: "rule" }
  | { kind: "heading"; level: 1 | 2 | 3 | 4 | 5 | 6; text: string }
  | { kind: "paragraph"; text: string }
  | { kind: "quote"; children: readonly MarkdownBlock[] }
  | {
      kind: "list";
      items: readonly {
        children: readonly MarkdownBlock[];
        checked?: boolean;
      }[];
      ordered?: true;
      start?: number;
      loose?: true;
    }
  | { kind: "code"; text: string; language: string; fenceClosed: boolean }
  | {
      kind: "table";
      align: ("left" | "center" | "right" | undefined)[];
      rows: string[][];
    };

export type MarkdownPreviewBlock = MarkdownBlock;

export type InlineFormat =
  | string
  | { link: number; label: string }
  | {
      tag: "strong" | "em" | "code";
      children: InlineFormat[];
    }
  | { tag: "a"; href: string; children: InlineFormat[] };

export interface MarkdownPreviewDocument {
  blocks: readonly MarkdownPreviewBlock[];
  formats: { blockIndex: number; itemIndex?: number; spans: InlineFormat[] }[];
  fileLinks: readonly {
    label: string;
    destination: string;
    blockIndex: number;
    itemIndex?: number;
    offset: number;
  }[];
  truncated: boolean;
  sourceLimitExceeded: boolean;
}
