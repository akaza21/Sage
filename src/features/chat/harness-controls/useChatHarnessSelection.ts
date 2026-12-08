import { useCallback, useId, useLayoutEffect, useRef, useState } from "react";
import { useStore } from "zustand";

import { useAcpStructuralPage } from "../acp/state/acpPageSelectors";

import type { HarnessDiscoveryPhase } from "../../harness";
import { preferredModelId } from "../../../domain/harness";
import {
  cachedHarnessModels,
  harnessModelIdentity,
  harnessModelCache,
} from "../../harness";
import {
  dispatchCaptureChatOwnership,
  dispatchSelectHarness,
  dispatchSelectModel,
  readWorkbenchNavigationSnapshot as readChatWorkbenchSnapshot,
  useHarnesses as useChatHarnesses,
  useHarnessDiscoveryPhase as useChatHarnessDiscoveryPhase,
  useSelectedHarnessId as useChatSelectedHarnessId,
} from "../../../app/workbenchReads";
import { dispatchSetChatHarnessSelection } from "../state/chatActionSelectors";
import {
  useChatOwnedHarnessId,
  useChatSelectedModelId,
  useModelsForSelectedHarness,
} from "../state/selectors";
import type { AcpChatPage } from "../../../domain/acp";
import type {
  AcpConfigOption,
  AcpSessionConfig,
} from "../../../domain/acp/acpSessionConfig";
import { useAcpChatProjection } from "../acp";
import { composerOptionLabel } from "../composer/composerChrome";
import {
  useInheritedComposerModel,
  useInheritedStore,
} from "./inheritedComposerModelState";

/**
 * The composer's one open popover. `disabled` closes them all; `busy` (a
 * running turn) closes all but the "+" menu, whose attachments a queued
 * follow-up still needs, and the model menu where the harness takes a pick
 * mid-turn (`modelWhileBusy`).
 */
export function useComposerPopovers(
  disabled = false,
  busy = false,
  modelWhileBusy = false,
) {
  type Kind = "options" | "access" | "harness" | "model" | "effort" | "project";
  const [selected, setActive] = useState<Kind | null>(null);
  const blocked = (kind: Kind) =>
    disabled ||
    (busy &&
      kind !== "options" &&
      !(modelWhileBusy && (kind === "model" || kind === "effort")));
  const active = selected && blocked(selected) ? null : selected;
  const optionsId = useId();
  const modelId = useId();
  const optionsTrigger = useRef<HTMLButtonElement>(null);
  const modelTrigger = useRef<HTMLButtonElement>(null);

  if (selected !== active) setActive(active);

  return {
    active,
    modelId,
    modelTrigger,
    optionsId,
    optionsTrigger,
    dismiss: () => setActive(null),
    setHarnessOpen: (open: boolean) => {
      if (!blocked("harness"))
        setActive((current) =>
          open ? "harness" : current === "harness" ? null : current,
        );
    },
    toggle: (kind: Kind) => {
      if (!blocked(kind))
        setActive((current) => (current === kind ? null : kind));
    },
  };
}

const noPageRead = () => null;

export function useChatHarnessSelection(chatId?: string): {
  page: AcpChatPage | null;
  selectedHarnessId: string | null;
  selectedModelId: string | null;
  discoveryPhase: HarnessDiscoveryPhase;
  chooseHarness: (
    harnessId: string,
    preferredModel?: string | null,
  ) => Promise<void>;
  chooseModel: (modelId: string) => void;
} {
  const harnesses = useChatHarnesses();
  const globallySelectedHarnessId = useChatSelectedHarnessId();
  const selectedModelId = useChatSelectedModelId(chatId);
  const inherited = useInheritedComposerModel(chatId ?? null);
  const ownedHarnessId = useChatOwnedHarnessId(chatId);
  const harnessDiscoveryPhase = useChatHarnessDiscoveryPhase();
  const captureChatOwnership = dispatchCaptureChatOwnership;
  const setChatHarnessSelection = dispatchSetChatHarnessSelection;
  const selectHarness = dispatchSelectHarness;
  const selectModel = dispatchSelectModel;
  const selectedHarnessId = ownedHarnessId ?? globallySelectedHarnessId;
  const globalModels = useModelsForSelectedHarness(selectedHarnessId);
  const harnessDefinition =
    harnesses.find((harness) => harness.id === selectedHarnessId) ?? null;
  const projectionEnabled =
    chatId !== undefined || harnessDefinition?.transport === "acp";
  const mockedPage = useAcpChatProjection<AcpChatPage | null>(
    projectionEnabled,
    chatId,
    "read",
    noPageRead,
  );
  const structuralPage = useAcpStructuralPage(chatId);
  const page = projectionEnabled ? (mockedPage ?? structuralPage) : null;
  const modelIdentity = harnessModelIdentity(harnessDefinition);
  const cachedModels = useStore(harnessModelCache, () =>
    cachedHarnessModels(modelIdentity),
  );
  const models = globalModels ?? cachedModels;
  const selectedSession =
    page?.sessions.find(
      (candidate) =>
        candidate.id === page.currentSessionId &&
        !candidate.legacy &&
        !["closed", "failed", "incompatible"].includes(candidate.state),
    ) ??
    (!page?.currentSessionId
      ? page?.sessions.filter((candidate) => !candidate.legacy).at(-1)
      : null);
  const sessionHarnessId = selectedSession
    ? (harnesses.find(
        (harness) =>
          harness.transport === "acp" &&
          harness.bindingId === selectedSession.bindingId,
      )?.id ?? null)
    : null;
  const sessionModelId = selectedSession?.modelId ?? null;
  const discoveryPhase =
    sessionHarnessId &&
    sessionHarnessId === selectedHarnessId &&
    sessionModelId === selectedModelId
      ? "ready"
      : chatId !== undefined && globalModels === null
        ? "ready"
        : harnessDiscoveryPhase;
  useLayoutEffect(() => {
    // Materialize pre-session defaults through the same owned chat selection
    // as a draft's explicit pick, so rendering and native start agree.
    if (
      !chatId ||
      !page ||
      (ownedHarnessId &&
        (selectedModelId !== null || sessionHarnessId === ownedHarnessId))
    )
      return;
    const useSession = !ownedHarnessId && sessionHarnessId;
    if (!useSession && discoveryPhase !== "ready") return;
    const harnessId = useSession || selectedHarnessId;
    const modelId = useSession
      ? sessionModelId
      : (inherited?.id ?? preferredModelId(models ?? [], null));
    if (!harnessId || (ownedHarnessId && modelId === null)) return;
    const ownership = captureChatOwnership(chatId);
    if (ownership) setChatHarnessSelection(ownership, { harnessId, modelId });
  }, [
    captureChatOwnership,
    chatId,
    ownedHarnessId,
    discoveryPhase,
    inherited?.id,
    models,
    page,
    selectedHarnessId,
    selectedModelId,
    sessionHarnessId,
    sessionModelId,
    setChatHarnessSelection,
  ]);
  const selectionRequest = useRef(0);
  const chooseHarness = useCallback(
    async (harnessId: string, preferredModel?: string | null) => {
      const request = ++selectionRequest.current;
      const ownership = captureChatOwnership(chatId);
      if (ownership) {
        if (harnessId !== selectedHarnessId) {
          useInheritedStore.setState(
            ({ [ownership.chatId]: _inherited, ...remaining }) => remaining,
            true,
          );
        }
        setChatHarnessSelection(ownership, {
          harnessId,
          modelId: preferredModel ?? null,
        });
      }
      await (preferredModel != null
        ? selectHarness(harnessId, false, preferredModel)
        : selectHarness(harnessId));
      const state = readChatWorkbenchSnapshot();
      if (
        ownership &&
        request === selectionRequest.current &&
        state.selectedHarnessId === harnessId
      )
        setChatHarnessSelection(ownership, {
          harnessId,
          modelId: preferredModel ?? state.selectedModelId,
        });
    },
    [
      captureChatOwnership,
      chatId,
      selectHarness,
      selectedHarnessId,
      setChatHarnessSelection,
    ],
  );
  const chooseModel = useCallback(
    (modelId: string) => {
      const ownership = captureChatOwnership(chatId);
      selectModel(modelId);
      if (ownership)
        setChatHarnessSelection(ownership, {
          harnessId: selectedHarnessId,
          modelId,
        });
    },
    [
      captureChatOwnership,
      chatId,
      selectModel,
      selectedHarnessId,
      setChatHarnessSelection,
    ],
  );
  return {
    page,
    selectedHarnessId,
    selectedModelId,
    discoveryPhase,
    chooseHarness,
    chooseModel,
  };
}

export function formatContextWindow(tokens: number | undefined): string | null {
  if (!tokens || !Number.isSafeInteger(tokens) || tokens <= 0) return null;
  if (tokens >= 1_000_000 && tokens % 1_000_000 === 0)
    return `${tokens / 1_000_000}M`;
  if (tokens >= 1_000 && tokens % 1_000 === 0) return `${tokens / 1_000}K`;
  return tokens.toLocaleString();
}

/**
 * A model or effort picked while a turn runs, where the harness takes one
 * (`modelChangeDuringTurn`). The host holds the pick and applies it when the
 * running turn ends; until then the pill keeps the old model and notes that
 * the pick is waiting. Disposable UI state: cleared when the turn ends.
 */
export function useMidTurnModelPick(turnBusy: boolean, capable: boolean) {
  const [waiting, setWaiting] = useState(false);
  if (waiting && !turnBusy) setWaiting(false);
  const unlocked = turnBusy && capable;
  return {
    unlocked,
    waiting: waiting && turnBusy,
    /** Wraps a config change so a pick made mid-turn is noted as waiting. */
    track:
      <Args extends unknown[]>(change: (...args: Args) => Promise<unknown>) =>
      (...args: Args) => {
        if (unlocked) setWaiting(true);
        return change(...args);
      },
  };
}

export function useConfirmedModelLabel(
  scope: string,
  modelOption: AcpConfigOption | undefined,
  models: readonly { id: string; name: string }[],
  sessionModel: AcpSessionConfig["confirmedModel"],
): string | null {
  const [confirmed, setConfirmed] = useState<{
    scope: string;
    modelId: string | null;
    label: string | null;
  } | null>(null);
  const previous = confirmed?.scope === scope ? confirmed : null;
  const modelId =
    modelOption?.type === "select"
      ? modelOption.currentValue
      : (sessionModel?.id ?? previous?.modelId ?? null);
  const label =
    composerOptionLabel(modelOption) ??
    sessionModel?.name ??
    models.find((model) => model.id === modelId)?.name ??
    (previous?.modelId === modelId ? previous.label : null) ??
    sessionModel?.id ??
    null;
  if (
    confirmed?.scope !== scope ||
    confirmed.modelId !== modelId ||
    confirmed.label !== label
  ) {
    setConfirmed({ scope, modelId, label });
  }
  return label;
}
