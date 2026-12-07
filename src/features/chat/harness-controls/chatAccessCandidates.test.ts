import { expect, it } from "vitest";
import {
  sessionAccessModeCandidates,
  type SessionAccessModeCapability,
} from "../../../domain/sessionAccessMode";
import { chatAccessCandidates, chatAccessEffective } from "./chatAccessMode";

const claude: SessionAccessModeCapability[] = [
  {
    id: "ask",
    label: "Ask each time",
    description: "Review each permission request.",
    fallback: true,
    sessionModeId: "default",
  },
  {
    id: "acceptEdits",
    label: "Accept edits",
    description: "File edits run without asking.",
    sessionModeId: "acceptEdits",
  },
  {
    id: "plan",
    label: "Plan",
    description: "Claude plans without changing files.",
    sessionModeId: "plan",
  },
  {
    id: "auto",
    label: "Auto",
    description: "Claude runs what it judges safe.",
    sessionModeId: "auto",
  },
  {
    id: "fullAccess",
    label: "Full access",
    description: "Everything runs without asking.",
    sessionModeId: "bypassPermissions",
  },
];
const ids = (candidates: readonly SessionAccessModeCapability[]) =>
  candidates.map((candidate) => candidate.id);

it("offers only the modes the live session advertises", () => {
  const advertised = ["default", "acceptEdits", "auto"];
  expect(ids(chatAccessCandidates(claude, advertised))).toEqual([
    "ask",
    "acceptEdits",
    "auto",
  ]);
});

it("offers Full access only to a live session and Auto as a default too", () => {
  expect(ids(sessionAccessModeCandidates(claude))).toEqual([
    "ask",
    "acceptEdits",
    "plan",
    "auto",
  ]);
  expect(ids(chatAccessCandidates(claude, null))).toEqual([
    "ask",
    "acceptEdits",
    "plan",
    "auto",
  ]);
});

it("runs a chat in its own mode and every other chat at the default", () => {
  const candidates = chatAccessCandidates(claude, [
    "default",
    "acceptEdits",
    "plan",
    "bypassPermissions",
  ]);
  expect(chatAccessEffective("acceptEdits", candidates, "fullAccess")).toBe(
    "fullAccess",
  );
  expect(chatAccessEffective("acceptEdits", candidates, "plan")).toBe("plan");
  expect(chatAccessEffective("acceptEdits", candidates, null)).toBe(
    "acceptEdits",
  );
  expect(chatAccessEffective(undefined, candidates, undefined)).toBe("ask");
  expect(chatAccessEffective("plan", candidates, "auto")).toBe("plan");
});

it("offers Full access on live Codex sessions even when session.modes is absent", () => {
  const codex: SessionAccessModeCapability[] = [
    {
      id: "readOnly",
      label: "Read-only",
      description: "Read workspace files only.",
      fallback: true,
    },
    {
      id: "workspaceWrite",
      label: "Workspace edits",
      description: "Edits inside workspace.",
    },
    {
      id: "ask",
      label: "Ask each time",
      description: "Review approvals.",
    },
    {
      id: "fullAccess",
      label: "Full access",
      description: "Unrestricted edits and commands.",
    },
  ];
  expect(ids(chatAccessCandidates(codex, null))).toEqual([
    "readOnly",
    "workspaceWrite",
    "ask",
    "fullAccess",
  ]);
});
