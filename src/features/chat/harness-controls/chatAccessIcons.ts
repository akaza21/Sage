import { Eye, Hand } from "../../../ui/leanIcons";
import { CircleAlert, Pencil, ShieldCheck } from "../../../ui/leanIcons";
import { Lightbulb } from "../../../ui/leanIconNodesLazy";
import type { SessionAccessMode } from "../../../domain/sessionAccessMode";

export const CHAT_ACCESS_ICONS = {
  readOnly: Eye,
  ask: Hand,
  workspaceWrite: Pencil,
  acceptEdits: Pencil,
  plan: Lightbulb,
  auto: ShieldCheck,
  fullAccess: CircleAlert,
} satisfies Record<SessionAccessMode, typeof Pencil>;
