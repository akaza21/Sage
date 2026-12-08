import type { StoreApi } from "zustand";
import { agentChatFocus } from "../../../shared/state/agentChatOwner";
import { sessionAccessModeCandidates } from "../../../domain/sessionAccessMode";
import {
  preferredAvailableHarness,
  type HarnessDefinition,
} from "../../../domain/harness";
import { signInEvidenceBlocks } from "../../../services/acpHarnessDesktop";
import { preferredModelId } from "../../../domain/harness";
import type { NewChatDraft } from "../../../app/storeTypes";
import type { WorkbenchState } from "../../../app/storeTypes";
type Set = StoreApi<WorkbenchState>["setState"];
type Get = StoreApi<WorkbenchState>["getState"];
export async function openNewChatDraft(
  set: Set,
  get: Get,
  projectId?: string | null,
  explicit = true,
) {
  let state = get();
  if (state.projectTransitioning) return;
  if (!state.project) {
    // Initialization supplies an owner, while projectId keeps the requested
    // destination (including the omitted, no-project destination).
    await state.ensureLocalProject();
    state = get();
    if (!state.project || state.projectTransitioning) return;
  }
  // An omitted target reopens the draft. A different target replaces an
  // empty draft. Only the user's explicit open moves unsent text or a created
  // chat to it; automatic continuity keeps the target the user chose.
  // In-flight or unconfirmed creation stays frozen until its outcome is known.
  const draft = state.newChatDraft;
  const holdsWork =
    !!draft &&
    (draft.text ||
      draft.images?.length ||
      draft.fileRevision ||
      draft.submission.status !== "released");
  const retainedDraft =
    draft &&
    (projectId === undefined ||
      (draft.targetProjectId === undefined
        ? draft.projectId
        : draft.targetProjectId) === projectId ||
      draft.submission.status === "submitting" ||
      draft.submission.status === "unconfirmed" ||
      (holdsWork && !explicit))
      ? draft
      : draft && holdsWork
        ? { ...draft, targetProjectId: projectId }
        : null;
  const draftFocusRequest = state.draftFocusRequest;
  const preferred = retainedDraft
    ? draftHarness(state, retainedDraft.harnessId)
    : newChatDefaultHarness(state, (projectId ?? null) === null);
  const resolvedDraft =
    retainedDraft?.submission.status === "released" &&
    retainedDraft.harnessId !== (preferred?.id ?? null)
      ? {
          ...retainedDraft,
          harnessId: preferred?.id ?? null,
          modelId: null,
          access: null,
          effort: null,
        }
      : retainedDraft;
  if (
    state.agentCenter === "draft" &&
    retainedDraft &&
    resolvedDraft === draft
  ) {
    set({ draftFocusRequest });
    return;
  }
  const intent =
    state.captureChatOwnership() ??
    state.captureChatOwnership(agentChatFocus() ?? undefined);
  if (intent && !state.chatUiById[intent.chatId]?.harnessId) {
    state.setChatHarnessSelection(intent, {
      harnessId: state.selectedHarnessId,
      modelId: state.selectedModelId,
    });
  }
  set({
    agentCenter: "draft",
    pendingFirstSend: null,
    draftFocusRequest,
    newChatDraft: resolvedDraft ?? {
      id: {},
      projectId: state.project?.id ?? null,
      targetProjectId: projectId ?? null,
      text: "",
      harnessId: preferred?.id ?? null,
      modelId:
        preferred?.id === state.selectedHarnessId
          ? state.selectedModelId
          : null,
      access: null,
      effort: null,
      fileToken: newFileToken(),
      submission: { status: "released" },
      error: null,
    },
  });
  const opened = get().newChatDraft;
  if (opened?.harnessId && opened.harnessId !== get().selectedHarnessId)
    return selectDraftHarness(set, get, opened.harnessId);
}
type HarnessChoiceState = Pick<
  WorkbenchState,
  "harnesses" | "selectedHarnessId" | "harnessDiscoveryPhase"
>;
/** Harnesses Sage already knows cannot send: signed out, or refused. */
const knownSignedOut =
  (state: HarnessChoiceState) => (harness: HarnessDefinition) =>
    signInEvidenceBlocks(harness.bindingId) ||
    (harness.id === state.selectedHarnessId &&
      state.harnessDiscoveryPhase === "signInRequired");

/** A new chat's harness: the last-used one when it can start and is not
 * known to be signed out, else the first available signed-in harness. A
 * chat without a Project passes over a harness that needs a Project root
 * the same way, while another can start. */
export const newChatDefaultHarness = (
  state: HarnessChoiceState,
  withoutProject = false,
) => {
  const signedOut = knownSignedOut(state);
  return preferredAvailableHarness(
    state.harnesses,
    state.selectedHarnessId,
    (harness) =>
      signedOut(harness) || (withoutProject && !!harness.requiresProjectRoot),
  );
};

/** A draft keeps the user's choice while it can start; a replacement is
 * picked as a new chat's default is. */
export function draftHarness(
  state: HarnessChoiceState,
  harnessId: string | null,
) {
  const kept = preferredAvailableHarness(state.harnesses, harnessId);
  return kept && kept.id === harnessId
    ? kept
    : preferredAvailableHarness(
        state.harnesses,
        harnessId,
        knownSignedOut(state),
      );
}

/** A new draft's own, empty native file slot. Its staged files are byte
 * snapshots, so they stay with the draft when it is retargeted. */
const newFileToken = () => crypto.randomUUID();

/**
 * The choices a draft sends with under the current catalog, or null while
 * its harness cannot send. The stored choices stay the user's preference, so
 * a catalog that briefly lacks them does not discard them.
 */
export function effectiveDraftChoice(
  draft: NewChatDraft,
  state: Pick<
    WorkbenchState,
    "harnesses" | "selectedHarnessId" | "harnessDiscoveryPhase" | "models"
  >,
) {
  const harness = state.harnesses.find(
    (harness) => harness.id === draft.harnessId,
  );
  if (
    !harness ||
    (harness.transport === "acp" && !harness.bindingId) ||
    harness.installState !== "available" ||
    state.selectedHarnessId !== harness.id ||
    state.harnessDiscoveryPhase !== "ready"
  )
    return null;
  const modelId = preferredModelId(state.models, draft.modelId);
  const levels = state.models.find(
    (model) => model.id === modelId,
  )?.effortLevels;
  return {
    harnessId: harness.id,
    bindingId: harness.bindingId,
    modelId,
    effort:
      draft.effort && levels?.includes(draft.effort) ? draft.effort : null,
    access: sessionAccessModeCandidates(harness.accessModes, true).some(
      (mode) => mode.id === draft.access,
    )
      ? draft.access
      : null,
  };
}
export const UNCONFIRMED_CHAT_ERROR =
  "Chat creation is unconfirmed. Reload chats before trying again.";

export const isFolderlessProject = (
  state: WorkbenchState,
  projectId: string,
) =>
  projectId === state.project?.id
    ? state.project.roots.length === 0
    : state.projects.find((project) => project.id === projectId)?.rootCount ===
      0;

export async function selectDraftHarness(
  set: Set,
  get: Get,
  harnessId: string,
) {
  const state = get();
  const draft = state.newChatDraft;
  if (
    !draft ||
    draft.submission.status === "submitting" ||
    state.projectTransitioning
  )
    return;
  const changed = draft.harnessId !== harnessId;
  if (changed)
    set({
      newChatDraft: {
        ...draft,
        harnessId,
        modelId: null,
        access: null,
        effort: null,
        error: null,
      },
    });
  await state.loadHarnessModelsForProjection(
    harnessId,
    changed ? null : draft.modelId,
    state.projectGeneration,
    draft.projectId ?? "",
  );
}
