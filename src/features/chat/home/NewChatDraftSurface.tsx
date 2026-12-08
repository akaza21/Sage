import {
  usePendingFirstSend,
  useDraftOwnsChat,
  dispatchDiscardNewChatDraft,
  dispatchReloadNewChatDraft,
  dispatchSelectDraftHarness,
  dispatchSelectDraftModel,
  dispatchSendNewChatDraft,
  dispatchUpdateNewChatDraft,
  useDraftFocusRequest,
  useHarnessDiscoveryError,
  useHarnessDiscoveryFailureReason,
} from "../state/lazySelectors";
import { useEffect, useRef, useState } from "react";
import {
  draftHarness,
  effectiveDraftChoice,
  UNCONFIRMED_CHAT_ERROR,
} from "../state/newChatDraftNavigation";
import { type DraftImage } from "../state/newChatDraftSlice";
import { WorkbenchNewChatButton } from "../../../shared/state/workbenchSlots";
import { ChatHome } from "./ChatHome";
import { useComposerFocusHotkey } from "../composer/composerChrome";
import { composerProblem } from "../composer/ComposerStatusNotices";
import { ChatComposerRegion } from "../composer/ChatComposerRegion";
import { preferredAvailableHarness } from "../../../domain/harness";
import { harnessBlockReason } from "../harness-controls/harnessBlockReason";
import { HarnessBlockNotice } from "../harness-controls/HarnessBlockNotice";
import {
  useHarnesses as useChatHarnesses,
  useHarnessDiscoveryPhase as useChatHarnessDiscoveryPhase,
  useHarnessModels as useChatHarnessModels,
  useNewChatDraft,
  useOpenProjectRoots,
  useProjectList,
  useProjectTransitioning,
  useSelectedHarnessId as useChatSelectedHarnessId,
} from "../../../app/workbenchReads";

const unchangedSession = () => Promise.resolve();
// Images taken just before Send join the draft before it is sent: Send waits
// for every drop still in flight, and with none acts at once.
let intake: Promise<unknown> | undefined;

function useDraftImagePreviews(images: readonly DraftImage[] | undefined) {
  const urlsRef = useRef<Map<string, string>>(new Map());
  const [previews, setPreviews] = useState<Readonly<Record<string, string>>>(
    {},
  );
  useEffect(() => {
    const urls = urlsRef.current;
    const active = new Map(
      (images ?? []).map((image) => [image.artifactId, image.file]),
    );
    let changed = false;
    for (const [id, url] of urls) {
      if (!active.has(id)) {
        if (typeof URL.revokeObjectURL === "function") URL.revokeObjectURL(url);
        urls.delete(id);
        changed = true;
      }
    }
    for (const [id, file] of active) {
      if (!urls.has(id) && typeof URL.createObjectURL === "function") {
        urls.set(id, URL.createObjectURL(file));
        changed = true;
      }
    }
    if (changed) setPreviews(Object.fromEntries(urls));
  }, [images]);
  useEffect(() => {
    const urls = urlsRef.current;
    return () => {
      if (typeof URL.revokeObjectURL === "function") {
        for (const url of urls.values()) URL.revokeObjectURL(url);
      }
      urls.clear();
    };
  }, []);
  return previews;
}

export function NewChatDraftSurface({
  navigationCollapsed = false,
}: {
  navigationCollapsed?: boolean;
}) {
  const draft = useNewChatDraft();
  const focusRequest = useDraftFocusRequest();
  const projects = useProjectList();
  const harnesses = useChatHarnesses();
  const selectedHarnessId = useChatSelectedHarnessId();
  const models = useChatHarnessModels();
  const discoveryPhase = useChatHarnessDiscoveryPhase();
  // Set only while discovery has failed, which leaves no model to send with.
  const discoveryError = useHarnessDiscoveryError();
  const failureReason = useHarnessDiscoveryFailureReason();
  const projectHasFolder = Boolean(useOpenProjectRoots()?.length);
  const transitioning = useProjectTransitioning();
  const pendingFirstSend = usePendingFirstSend();
  const reload = dispatchReloadNewChatDraft;
  const discard = dispatchDiscardNewChatDraft;
  const update = dispatchUpdateNewChatDraft;
  const chooseHarness = dispatchSelectDraftHarness;
  const chooseModel = dispatchSelectDraftModel;
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const surfaceRef = useRef<HTMLElement>(null);
  const imagePreviews = useDraftImagePreviews(draft?.images);
  const submitting = draft?.submission.status === "submitting";
  const ownsChat = useDraftOwnsChat();
  const unconfirmed =
    draft?.submission.status === "unconfirmed" ||
    (draft?.submission.status === "submitting" &&
      draft.submission.creation.status === "unconfirmed");
  useComposerFocusHotkey(composerRef, !submitting && !transitioning);
  const harness = harnesses.find((harness) => harness.id === draft?.harnessId);
  useEffect(() => {
    (composerRef.current?.disabled
      ? surfaceRef.current
      : (composerRef.current ?? surfaceRef.current)
    )?.focus();
  }, [focusRequest]);
  useEffect(() => {
    const available = draftHarness(
      { harnesses, selectedHarnessId, harnessDiscoveryPhase: discoveryPhase },
      draft?.harnessId ?? null,
    );
    if (
      draft &&
      draft.submission.status === "released" &&
      !transitioning &&
      available &&
      draft.harnessId !== available.id
    ) {
      void chooseHarness(available.id);
      return;
    }
    if (
      draft &&
      !transitioning &&
      selectedHarnessId !== draft.harnessId &&
      draft.harnessId
    ) {
      void chooseHarness(draft.harnessId);
    }
  }, [
    chooseHarness,
    discoveryPhase,
    draft,
    harnesses,
    selectedHarnessId,
    transitioning,
  ]);
  if (!draft) return null;
  const targetId =
    draft.targetProjectId === undefined
      ? draft.projectId
      : draft.targetProjectId;
  // Only its name is shown.
  const shownProject = projects.find((item) => item.id === targetId);
  // A remembered harness still being checked takes typing; sending waits.
  const available =
    !!harness &&
    preferredAvailableHarness(harnesses, draft.harnessId) === harness;
  const choice = effectiveDraftChoice(draft, {
    harnesses,
    selectedHarnessId,
    harnessDiscoveryPhase: discoveryPhase,
    models,
  });
  // Why the chosen harness cannot take the prompt, with its ways out. Its
  // discovery facts count only while it is the one discovery describes.
  const block =
    !available || selectedHarnessId === draft.harnessId
      ? harnessBlockReason({
          harness,
          phase: available ? discoveryPhase : "ready",
          error: discoveryError,
          failureReason,
          projectHasFolder,
        })
      : null;
  const errorNotice =
    draft.error || unconfirmed ? (
      <>
        {draft.error ?? UNCONFIRMED_CHAT_ERROR}
        {unconfirmed ? (
          <button
            type="button"
            className="button button--compact"
            disabled={transitioning || !!pendingFirstSend}
            onClick={() => void reload()}
          >
            Reload chats
          </button>
        ) : null}
      </>
    ) : block ? (
      <HarnessBlockNotice
        block={block}
        surfaceRef={surfaceRef}
        disabled={transitioning}
      />
    ) : null;
  return (
    <div
      className={`agent-chat-center surface surface--card${navigationCollapsed ? "" : " agent-chat-center--bare"}`}
      role="tabpanel"
      data-new-chat-draft
    >
      {navigationCollapsed ? (
        <div className="agent-chat-center__header">
          <div className="agent-task-header">
            <WorkbenchNewChatButton />
          </div>
        </div>
      ) : null}
      <section
        ref={surfaceRef}
        tabIndex={-1}
        className="chat-surface chat-surface--agent"
        aria-label="New chat draft"
      >
        <div className="message-list message-list--home">
          <div className="message-list__content">
            <ChatHome
              projectName={shownProject?.name}
              harnessName={harness?.name}
              modelId={draft.modelId}
              onSelectStarter={(prompt) => {
                update({ text: prompt });
                composerRef.current?.focus();
              }}
            />
            {ownsChat && !submitting ? (
              <div>
                <button
                  type="button"
                  className="button button--compact"
                  aria-describedby="new-chat-discard-note"
                  disabled={transitioning}
                  onClick={discard}
                >
                  Discard prompt
                </button>
                <span
                  id="new-chat-discard-note"
                  className="select-control__reason"
                >
                  The chat it created stays in your chats.
                </span>
              </div>
            ) : null}
          </div>
        </div>
        <ChatComposerRegion
          composerRef={composerRef}
          fieldId="new-chat-prompt"
          dictationScope="new-chat-draft"
          descriptionId="new-chat-description"
          disabledReasonId="new-chat-disabled"
          text={draft.text}
          attachedContext={draft.images ?? []}
          imagePreviews={imagePreviews}
          // Images go to a chat's native session, so only with a binding.
          imageInputAvailable={!!harness?.bindingId}
          onAddImages={
            harness?.bindingId
              ? (files) => {
                  // Each drop joins after the one before it, in drop order.
                  const next: Promise<unknown> = Promise.all([
                    intake,
                    import("../commands/ComposerSectionMenu"),
                  ])
                    .then(([, images]) =>
                      images.addDraftImages(draft.id, files),
                    )
                    .finally(() => {
                      if (intake === next) intake = undefined;
                    });
                  intake = next;
                }
              : undefined
          }
          enabled={!submitting && available}
          sendBlocked={!choice || unconfirmed || !draft.text.trim()}
          actionBusy={submitting}
          activeTurn={false}
          projectTransitioning={transitioning}
          chatError={composerProblem("create-chat", "new-chat", errorNotice)}
          accessTarget={{ bindingId: harness?.bindingId }}
          draftPickers={{
            access: (choice ?? draft).access,
            effort: (choice ?? draft).effort,
            onAccessChange: (access) => update({ access }),
            onEffortChange: (effort) =>
              update({ effort: effort === "default" ? null : effort }),
          }}
          availableBinding={!!harness?.bindingId}
          canPrompt={available}
          discoveryPhase={discoveryPhase}
          selectedHarnessId={draft.harnessId}
          selectedModelId={(choice ?? draft).modelId}
          sessionConfig={null}
          modePending={false}
          focused
          onSetSessionMode={unchangedSession}
          onSetSessionConfigOption={unchangedSession}
          onSelectHarness={chooseHarness}
          onSelectModel={chooseModel}
          missingBindingNotice={!available}
          disabledReason={
            // The notice above already shows a discovery error with Retry.
            !available
              ? (block?.text ?? "Choose an available harness before sending.")
              : draft.error || unconfirmed
                ? discoveryError
                : null
          }
          project={shownProject}
          newChat
          onSubmit={(event) => {
            event.preventDefault();
            const send = dispatchSendNewChatDraft;
            void (intake?.finally(send) ?? send());
          }}
          onTextChange={(text) => update({ text })}
          onRemoveContext={(context) =>
            update({
              images: draft.images?.filter((image) => image !== context),
            })
          }
        />
      </section>
    </div>
  );
}
