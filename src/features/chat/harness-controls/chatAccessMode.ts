import {
  sessionAccessModeAvailability,
  sessionAccessModeCandidates,
  type SessionAccessMode,
  type SessionAccessModeCapability,
} from "../../../domain/sessionAccessMode";

// `advertised` is null until a session reports ACP `session.modes`; bindings
// without `sessionModeId` (such as Codex's sandbox policy) enforce modes
// natively on every live session and do not emit `session.modes`.
export function chatAccessCandidates(
  capabilities: readonly SessionAccessModeCapability[] | undefined,
  advertised: readonly string[] | null,
) {
  const usesSessionModes =
    capabilities?.some(
      (capability) => capability.sessionModeId !== undefined,
    ) ?? false;
  return sessionAccessModeCandidates(
    capabilities,
    usesSessionModes ? advertised !== null : true,
  ).filter(
    (capability) =>
      capability.sessionModeId === undefined ||
      advertised === null ||
      advertised.includes(capability.sessionModeId),
  );
}

export function chatAccessEffective(
  stored: SessionAccessMode | undefined,
  candidates: readonly SessionAccessModeCapability[],
  chat: SessionAccessMode | null | undefined,
): SessionAccessMode | null {
  return (
    candidates.find((candidate) => candidate.id === chat)?.id ??
    sessionAccessModeAvailability(stored, candidates).effective
  );
}
