import type { ToolPresentation } from "../../../../domain/acp";
import { lucideIcon } from "../../../../ui/leanIconCore";
import {
  ArrowRightLeft,
  FileText,
  Search,
  Command,
  TerminalSquare,
  Trash2,
} from "../../../../ui/leanIcons";
import { Bot, Brain, Globe, Image } from "../../../../ui/leanIconNodesLazy";

const FilePen = /* @__PURE__ */ lucideIcon("file-pen", [
  "M12.659 22H18a2 2 0 0 0 2-2V8a2.4 2.4 0 0 0-.706-1.706l-3.588-3.588A2.4 2.4 0 0 0 14 2H6a2 2 0 0 0-2 2v9.34",
  "M14 2v5a1 1 0 0 0 1 1h5",
  "M10.378 12.622a1 1 0 0 1 3 3.003L8.36 20.637a2 2 0 0 1-.854.506l-2.867.837a.5.5 0 0 1-.62-.62l.836-2.869a2 2 0 0 1 .506-.853z",
]);
const FileSymlink = /* @__PURE__ */ lucideIcon("file-symlink", [
  "M4 11V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.706.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h7",
  "M14 2v5a1 1 0 0 0 1 1h5",
  "m10 18 3-3-3-3",
]);
const Wrench = /* @__PURE__ */ lucideIcon("wrench", [
  "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.106-3.105c.32-.322.863-.22.983.218a6 6 0 0 1-8.259 7.057l-7.91 7.91a1 1 0 0 1-2.999-3l7.91-7.91a6 6 0 0 1 7.057-8.259c.438.12.54.662.219.984z",
]);

type ToolKind = ToolPresentation["kind"];

const toolKindIcons: Partial<Record<ToolKind | "extension", typeof FileText>> =
  {
    read: FileText,
    edit: FilePen,
    delete: Trash2,
    move: FileSymlink,
    search: Search,
    execute: TerminalSquare,
    fetch: Globe,
    webSearch: Command,
    imageView: Image,
    think: Brain,
    switchMode: ArrowRightLeft,
    mcp: Command,
    subagent: Bot,
  };

export function ToolKindIcon({ kind }: { kind: ToolKind | "extension" }) {
  const Icon = toolKindIcons[kind] ?? Wrench;
  return <Icon aria-hidden="true" size={14} data-tool-kind-icon={kind} />;
}
