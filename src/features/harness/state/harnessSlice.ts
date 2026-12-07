import type { StateCreator } from "zustand";
import type {
  CuratedBindingId,
  ProjectGeneration,
  SageProjectId,
} from "../../../domain/acp";
import { MAX_ATTACHED_CHAT_OWNERSHIP_ENTRIES } from "../../../domain/chatOwnership";
import { errorMessage } from "../../../domain/errors";
import {
  harnessSettling,
  harnessUnavailableReason,
  preferredAvailableHarness,
  preferredModelId,
} from "../../../domain/harness";
import type { HarnessDefinition } from "../../../domain/workbench";
import { safeFailure } from "../../../services/acpDesktopCommand";
import { acpHarnessDesktop } from "../../../services/acpHarnessDesktop";
import { desktop } from "../../../services/desktop";
import { accountChange } from "../../../app/harnessAuth";
import {
  cachedHarnessModels,
  harnessModelIdentity,
  rememberHarnessModels,
} from "../../../app/harnessModelCache";
import {
  matchesProjectIntent,
  nextProjectGeneration,
} from "../../../app/project/projectIntent";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { HarnessSlice } from "./types";

const READY_EMPTY = {
  models: [],
  harnessDiscoveryPhase: "ready" as const,
  harnessDiscoveryError: null,
  harnessAccount: null,
};

export const createHarnessSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  HarnessSlice
> = (set, get) => {
  const current = (
    gen: number,
    projectId: string,
    reqGen: number,
    harnessId: string,
  ) =>
    matchesProjectIntent(get(), gen, projectId) &&
    get().harnessRequestGeneration === reqGen &&
    get().selectedHarnessId === harnessId;

  const list = async (
    harnessId: string,
    identity: string | null,
    gen: number,
    projectId: string,
    reqGen: number,
    previousModelId?: string | null,
  ) => {
    const models = await desktop.listHarnessModels(harnessId);
    rememberHarnessModels(identity, models);
    if (!current(gen, projectId, reqGen, harnessId)) return;
    const selected = get().selectedModelId;
    set({
      models,
      selectedModelId:
        previousModelId === undefined
          ? models.some((m) => m.id === selected)
            ? selected
            : null
          : preferredModelId(models, previousModelId),
      harnessDiscoveryPhase: "ready",
      harnessDiscoveryError: null,
      ...(previousModelId !== undefined && { error: null }),
    });
  };

  const load = async (
    harnessId: string,
    previousModelId: string | null,
    gen: number,
    projectId: string,
    refresh?: boolean,
  ) => {
    const reqGen = nextProjectGeneration(get().harnessRequestGeneration);
    const harness = get().harnesses.find((c) => c.id === harnessId);
    const usesAccountDiscovery =
      harness?.transport === "acp" && harness.accountModelDiscovery;
    const detecting = !!harness && harnessSettling(harness);
    if (harness && !detecting && harness.installState !== "available") {
      set({
        ...READY_EMPTY,
        selectedHarnessId: harnessId,
        selectedModelId: previousModelId,
        harnessRequestGeneration: reqGen,
      });
      return;
    }
    const identity = harnessModelIdentity(harness);
    const cached = cachedHarnessModels(identity);
    const directCache = cached && !usesAccountDiscovery;
    const shown =
      cached ?? (harnessId === get().selectedHarnessId ? get().models : []);
    set({
      selectedHarnessId: harnessId,
      harnessAccountReadStartedAt: null,
      ...((!refresh || cached) && {
        models: shown,
        selectedModelId: preferredModelId(shown, previousModelId),
      }),
      harnessRequestGeneration: reqGen,
      harnessDiscoveryPhase: directCache
        ? "ready"
        : detecting || usesAccountDiscovery
          ? "checking"
          : "idle",
      harnessDiscoveryError: null,
      harnessAccount: null,
    });
    if (detecting) return;
    if (directCache) {
      list(harnessId, identity, gen, projectId, reqGen).catch(() => undefined);
      return;
    }
    try {
      if (usesAccountDiscovery) {
        if (!harness.bindingId)
          throw new Error(
            harnessUnavailableReason("admissionIncomplete", harness.name),
          );
        const nativeGen = String(
          get().nativeTransitionEpoch,
        ) as ProjectGeneration;
        const response = await acpHarnessDesktop.discoverCodex({
          refresh,
          projectId: projectId as SageProjectId,
          projectGeneration: nativeGen,
          bindingId: harness.bindingId as CuratedBindingId,
        });
        const roots = get().project?.roots;
        const rootId = roots?.length === 1 ? roots[0].id : null;
        if (
          !current(gen, projectId, reqGen, harnessId) ||
          String(get().nativeTransitionEpoch) !== nativeGen ||
          response.rootId !== rootId ||
          response.projectId !== projectId ||
          response.projectGeneration !== nativeGen ||
          response.bindingId !== harness.bindingId
        )
          return;
        const models = response.models.slice();
        rememberHarnessModels(identity, models);
        set({
          harnessAccount: response.account,
          harnessAccountReadStartedAt: response.accountReadStartedAt,
          models,
          selectedModelId: preferredModelId(models, previousModelId),
          harnessDiscoveryPhase:
            response.account === "signedOut" ? "signInRequired" : "ready",
          harnessDiscoveryError: null,
          error: null,
        });
        return;
      }
      await list(harnessId, identity, gen, projectId, reqGen, previousModelId);
    } catch (error) {
      if (!current(gen, projectId, reqGen, harnessId)) return;
      const failure = safeFailure(error);
      set({
        harnessDiscoveryPhase: "error",
        harnessDiscoveryError: errorMessage(error),
        harnessDiscoveryFailureReason:
          failure.kind === "unavailable" ? failure.reason : null,
        harnessAccountReadStartedAt: failure.accountReadStartedAt ?? null,
      });
    }
  };

  const changeAccount = accountChange(set, get);

  return {
    harnesses: [],
    selectedHarnessId: null,
    models: [],
    selectedModelId: null,
    harnessRequestGeneration: 0,
    harnessDiscoveryPhase: "idle",
    harnessDiscoveryError: null,
    harnessDiscoveryFailureReason: null,
    harnessAccount: null,
    harnessAccountReadStartedAt: null,
    pendingHarnessSignIn: null,
    selectHarness: async (harnessId, refresh, preferredModel) => {
      const s = get();
      if (s.projectTransitioning || !s.project?.id) return;
      const previous =
        preferredModel !== undefined
          ? preferredModel
          : s.selectedHarnessId === harnessId
            ? s.selectedModelId
            : null;
      await load(
        harnessId,
        previous,
        s.projectGeneration,
        s.project.id,
        refresh,
      );
    },
    applyHarnessDiscovery: async (harnesses) => {
      const previous = get().harnesses.find(
        (c) => c.id === get().selectedHarnessId,
      );
      harnesses = [
        ...harnesses,
        ...get()
          .harnesses.filter((p) => !harnesses.some((n) => n.id === p.id))
          .slice(0, MAX_ATTACHED_CHAT_OWNERSHIP_ENTRIES)
          .map((p): HarnessDefinition => ({
            ...p,
            installState: "unavailable",
            accountModelDiscovery: false,
          })),
      ];
      set({ harnesses });
      const s = get();
      if (!s.project?.id || s.projectTransitioning) return;
      const next = preferredAvailableHarness(harnesses, s.selectedHarnessId);
      if (!next) {
        set({
          ...READY_EMPTY,
          selectedHarnessId: null,
          selectedModelId: null,
          harnessRequestGeneration: nextProjectGeneration(
            s.harnessRequestGeneration,
          ),
          harnessAccountReadStartedAt: null,
        });
        return;
      }
      const retained = next.id === s.selectedHarnessId;
      if (
        retained &&
        s.harnessDiscoveryPhase === "ready" &&
        harnessModelIdentity(previous) === harnessModelIdentity(next) &&
        previous?.accountModelDiscovery === next.accountModelDiscovery
      )
        return;
      await load(
        next.id,
        retained ? s.selectedModelId : null,
        s.projectGeneration,
        s.project.id,
      );
    },
    loadHarnessModelsForProjection: async (
      harnessId,
      selectedModelId,
      gen,
      projectId,
    ) => {
      if (matchesProjectIntent(get(), gen, projectId))
        await load(harnessId, selectedModelId, gen, projectId);
    },
    retryHarnessDiscovery: async () => {
      const harnessId = get().selectedHarnessId;
      if (harnessId) await get().selectHarness(harnessId, true);
    },
    cancelHarnessSignIn: async () => {
      const pending = get().pendingHarnessSignIn;
      if (pending) await acpHarnessDesktop.cancelCodexAuth(pending);
    },
    logoutHarness: async () => {
      if (get().harnessDiscoveryPhase === "ready")
        await changeAccount(
          acpHarnessDesktop.logoutCodexAuth,
          "signedOut",
          "checking",
        );
    },
    signInHarnessWith: async (call, pending = "checking") => {
      const phase = get().harnessDiscoveryPhase;
      if (phase !== "checking" && phase !== "waiting")
        await changeAccount(call, "signedIn", pending);
    },
    selectModel: (selectedModelId) => {
      if (
        get().harnessDiscoveryPhase === "ready" &&
        get().models.some((m) => m.id === selectedModelId)
      )
        set({ selectedModelId });
    },
  };
};
