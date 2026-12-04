import type { AcpChatPage, CuratedBindingId } from "../../domain/acp";
import type { AttachedContext } from "../../domain/attachedContext";
import { utf8ByteLength } from "../../domain/text";
import {
  harnessUnavailableReason,
  type HarnessDefinition,
} from "../../domain/harness";
import type { HarnessDiscoveryPhase } from "../../app/harnessSlice";
import { currentSession } from "./acp/acpTurnState";

export type SurfaceHarness = Pick<
  HarnessDefinition,
  | "id"
  | "transport"
  | "bindingId"
  | "installState"
  | "source"
  | "name"
  | "signIn"
  | "accessModes"
>;

const DISCOVERY_STATUS: Partial<Record<HarnessDiscoveryPhase, string>> = {
  checking: "Checking",
  signInRequired: "Sign in required",
  consent: "Sign-in consent",
  waiting: "Waiting for sign in",
  error: "Unavailable",
};

export function resolveChatHarnessModel(
  harnesses: readonly SurfaceHarness[],
  selectedHarnessId: string | null,
  selectedModelId: string | null,
  page: AcpChatPage | null,
  discoveryPhase: HarnessDiscoveryPhase,
) {
  const selectedHarness = harnesses.find((h) => h.id === selectedHarnessId);
  const useNativeAcp = selectedHarness?.transport === "acp";
  const bindingId =
    useNativeAcp && selectedHarness?.bindingId
      ? (selectedHarness.bindingId as CuratedBindingId)
      : null;
  const session = page ? currentSession(page) : null;
  const nativeSession = session && !session.legacy ? session : undefined;
  const sessionHarnessId =
    nativeSession?.runtimeEpoch &&
    !["closed", "failed", "incompatible"].includes(nativeSession.state)
      ? (harnesses.find(
          (h) =>
            h.transport === "acp" && h.bindingId === nativeSession.bindingId,
        )?.id ?? null)
      : null;
  const selectedSession =
    nativeSession &&
    nativeSession.bindingId === bindingId &&
    nativeSession.modelId === selectedModelId
      ? nativeSession
      : null;
  const harnessAvailable = selectedHarness?.installState === "available";
  const availableBinding = !!(useNativeAcp && harnessAvailable && bindingId);
  const harnessStatus = !selectedHarness
    ? "No harness"
    : (DISCOVERY_STATUS[discoveryPhase] ??
      (selectedHarness.source === "development"
        ? "Test simulator"
        : !harnessAvailable
          ? selectedHarness.installState === "installing"
            ? "Installing"
            : "Unavailable"
          : selectedSession?.state === "active"
            ? "Live"
            : selectedSession
              ? `${selectedSession.state[0].toUpperCase()}${selectedSession.state.slice(1)}`
              : "Ready"));
  return {
    selectedHarness,
    useNativeAcp,
    bindingId,
    nativeSession,
    selectedSession,
    sessionHarnessId,
    harnessAvailable,
    availableBinding,
    harnessStatus,
  };
}

interface ComposerAvailability {
  actionBusy: boolean;
  activeTurn: boolean;
  availableBinding: boolean;
  chatLoadFailed: boolean;
  chatLoading?: boolean;
  harnessAvailable: boolean;
  harnessDiscoveryPhase: HarnessDiscoveryPhase;
  projectTransitioning: boolean;
  selectedHarness?: Pick<HarnessDefinition, "name"> | null;
  useNativeAcp: boolean;
}

/** Discovery phases that wait for the user to finish signing in. */
export const SIGN_IN_PHASES: readonly HarnessDiscoveryPhase[] = [
  "signInRequired",
  "consent",
  "waiting",
];

/** The session's own refusal, given when no reason below applies. */
export const SESSION_PROMPT_REFUSAL =
  "The selected harness cannot accept prompts in this session.";

const TRANSIENT_WAIT_REASONS = new Set<string>([
  "Wait for the project to finish loading.",
  "Wait for the current action to finish.",
  "Wait for the active turn to finish.",
  "Wait while Sage checks the selected harness.",
  "Saving queued message.",
  "Loading chat history.",
]);

/**
 * In-flight wait reasons remain accessible to assistive tech via `sr-only`
 * `aria-describedby` without flashing an inline banner inside the composer.
 */
export function isTransientWaitReason(reason: string | null): boolean {
  return reason !== null && TRANSIENT_WAIT_REASONS.has(reason);
}

/** Why the composer is refused before the session's own refusal applies. */
export function composerDisabledReason({
  actionBusy,
  activeTurn,
  availableBinding,
  chatLoadFailed,
  chatLoading,
  harnessAvailable,
  harnessDiscoveryPhase,
  projectTransitioning,
  selectedHarness,
  useNativeAcp,
}: ComposerAvailability): string | null {
  if (projectTransitioning) return "Wait for the project to finish loading.";
  if (actionBusy) return "Wait for the current action to finish.";
  if (activeTurn) return "Wait for the active turn to finish.";
  if (!selectedHarness) return "Choose an available harness before sending.";
  if (harnessDiscoveryPhase === "checking")
    return "Wait while Sage checks the selected harness.";
  if (SIGN_IN_PHASES.includes(harnessDiscoveryPhase))
    return "Finish signing in before sending.";
  if (!harnessAvailable) return `${selectedHarness.name} is unavailable.`;
  if (useNativeAcp && !availableBinding)
    return harnessUnavailableReason("adapterAbsent", selectedHarness.name);
  if (useNativeAcp && chatLoadFailed)
    return "This chat failed to load. Retry to send a prompt.";
  if (useNativeAcp && chatLoading) return "Loading chat history.";
  return null;
}

/** Rust prompt cap includes attached context. */
export const MAX_EFFECTIVE_PROMPT_BYTES = 100_000;
// Tolerate missing fields in older drafts.
const quoted = (value: string | undefined) =>
  utf8ByteLength(JSON.stringify(value ?? ""));
const plain = (value: string | undefined) => utf8ByteLength(value ?? "");

const measured = new WeakMap<
  readonly AttachedContext[],
  [string, string | null]
>();

export function sizeReason(
  text: string,
  contexts: readonly AttachedContext[],
): string | null {
  const known = measured.get(contexts);
  if (known?.[0] === text) return known[1];
  const bytes = effectivePromptBytes(text, contexts);
  const reason =
    bytes > MAX_EFFECTIVE_PROMPT_BYTES
      ? `This message and its attached context are too large to send (${Math.ceil(bytes / 1000)} of ${MAX_EFFECTIVE_PROMPT_BYTES / 1000} KB). Remove an annotation or shorten a comment.`
      : null;
  measured.set(contexts, [text, reason]);
  return reason;
}

/** UTF-8 upper bound of Rust's acp/attached_context.rs effective_prompt; reject oversize before dispatch. */
export function effectivePromptBytes(
  text: string,
  contexts: readonly AttachedContext[],
): number {
  let bytes = utf8ByteLength(text);
  let annotations = 0;
  for (const context of contexts) {
    if (context.kind === "transcriptQuote") {
      if (annotations++ === 0) bytes += 96;
      bytes += 96 + quoted(context.text) + quoted(context.comment);
    } else if (context.kind === "diffLineComment")
      bytes += 128 + plain(context.diffRef?.relativePath) + plain(context.note);
    else if (context.kind === "browserPage")
      bytes +=
        160 +
        quoted(context.url) +
        quoted(context.title) +
        quoted(context.text);
  }
  return bytes;
}
