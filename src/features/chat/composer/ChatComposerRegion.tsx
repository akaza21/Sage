import { useRef, useState } from "react";
import type { ChatComposerRegionProps } from "./chatComposerRegionProps";
import { isTranscriptQuote } from "../../../domain/transcriptQuote";
import "../../../styles/queued-messages.css";
import { ChatHarnessControls } from "../harness-controls/ChatHarnessControls";
import {
  composerPromptPlaceholder,
  composerShortcutLabel,
  composerWorkspaceName,
  handleComposerKeyDown,
  useComposerDictation,
  usesMetaModifier,
} from "./composerChrome";
import {
  ComposerStatusNotices,
  composerProblem,
} from "./ComposerStatusNotices";
import { ComposerTurnControl } from "./ComposerTurnControl";
import { composerAvailability } from "../harness-controls/ComposerAvailabilityNotice";
import { SIGN_IN_PHASES } from "./composerDisabledReason";
import { useComposerFiles } from "../home/ChatHome";
import { AttachmentsPart, GoalPart, QueuedRows } from "../lazyParts";
import { LocationPart, NoticePart, SlashPart } from "./composerLazyParts";
import { TranscriptPart } from "../transcript/transcriptLazy";
import { useBoundGoalDetails } from "../conversation/useBoundGoalDetails";
import { useComposerImageInput } from "./useComposerImageInput";
import { ComposerPasteSlot } from "./ComposerPastePart";
import { useComposerPaste } from "../transcript/transcriptSummary";

export function ChatComposerRegion(props: ChatComposerRegionProps) {
  const {
    hidden,
    composerRef,
    fieldId,
    dictationScope,
    commandChatId,
    sessionId,
    project,
    newChat,
    descriptionId,
    disabledReasonId,
    text,
    attachedContext,
    imageUploading = false,
    enabled,
    sendBlocked,
    actionBusy,
    activeTurn,
    queueAvailable,
    projectTransitioning,
    workbenchError,
    chatError,
    chatAuth,
    availableBinding,
    canPrompt,
    discoveryPhase,
    sessionHarnessId,
    selectedHarnessId,
    sessionPromptUnavailable,
    missingBindingNotice,
    disabledReason,
    onSubmit,
    onTextChange,
    imageInputAvailable = false,
    imageInputDisabledReason,
    onAddImages,
    onCancelTurn,
    onStop,
    approvalSlot,
    onEditSummaryMount,
    usage,
    onCompact,
    pasteSession,
    imagePreviews,
    queuedPrompts,
    steerAvailable,
    onRetryLoad,
    goal,
    goalCapabilities,
    onRemoveContext,
    onDeleteQueuedPrompt,
    onRetryQueuedPrompt,
    onSteerQueuedPrompt,
    ...harnessControls
  } = props;
  const sessionFeatures = !harnessControls.draftPickers;
  const composerDisabled = !enabled || projectTransitioning;
  const actionDisabled = actionBusy || projectTransitioning;
  const goalDetails = useBoundGoalDetails(
    availableBinding && sessionHarnessId === selectedHarnessId,
  );
  const otherContext = attachedContext.filter((c) => !isTranscriptQuote(c));
  const imageInput = useComposerImageInput({
    contexts: attachedContext,
    available: imageInputAvailable,
    unavailableReason: imageInputDisabledReason,
    disabled: composerDisabled,
    uploading: imageUploading,
    onAddImages,
  });
  const paste = useComposerPaste(
    availableBinding,
    activeTurn,
    disabledReasonId,
    onTextChange,
  );
  const dispatchBlocked =
    composerDisabled ||
    sendBlocked ||
    actionBusy ||
    (activeTurn && !queueAvailable) ||
    imageUploading ||
    imageInput.sendBlocked ||
    paste.blocksSend;
  const queueing = activeTurn && queueAvailable && !composerDisabled;
  const files = useComposerFiles({
    text,
    chatId: dictationScope,
    fieldRef: composerRef,
    fieldId,
    attachAnchorId: `${fieldId}-options`,
    imageAction: imageInput.action,
    onPickFiles: paste.pickFiles,
    hidden: hidden || !sessionFeatures,
    disabled: composerDisabled,
    attachable: availableBinding,
  });
  const dictation = useComposerDictation(
    text,
    onTextChange,
    dictationScope,
    hidden || composerDisabled || (activeTurn && !queueAvailable),
    composerRef,
  );
  const [describedReason, notices] = composerAvailability({
    reason: disabledReason,
    id: disabledReasonId,
    scope: dictationScope,
    onRetry: onRetryLoad,
    compact:
      // A visible error explains the session's own refusal; a local reason
      // (size, queue, access) stays visible.
      (!!chatError && sessionPromptUnavailable) ||
      missingBindingNotice ||
      (!availableBinding && !canPrompt) ||
      discoveryPhase === "checking" ||
      SIGN_IN_PHASES.includes(discoveryPhase),
  });
  const slashReady = useRef(false);
  const [slashArmed, setSlashArmed] = useState(false);
  return (
    <div className="chat-dock-frame">
      {/* Queued messages and an approval are cards above the composer, never
          in its place: the composer stays usable while they wait. */}
      <div className="chat-dock-cards">
        <QueuedRows
          composerRef={composerRef}
          prompts={queuedPrompts}
          steerAvailable={steerAvailable}
          awaitingApproval={!!approvalSlot}
          disabled={actionDisabled}
          onDelete={onDeleteQueuedPrompt}
          onRetry={onRetryQueuedPrompt}
          onSteer={onSteerQueuedPrompt}
          onEdit={(q: string) =>
            onTextChange(text.trim() ? `${text}\n${q}` : q)
          }
        />
        {approvalSlot}
      </div>
      <div className="chat-dock-shell">
        <div
          className="chat-dock surface surface--dock"
          data-working={(activeTurn && !hidden) || undefined}
        >
          {newChat && !hidden && (
            <LocationPart
              part="ComposerLocationStrip"
              projectName={composerWorkspaceName(project) ?? "Choose project"}
              disabled={actionDisabled || !!sessionId}
              activeTurn={activeTurn}
            />
          )}
          <div className="chat-edit-summary-zone" ref={onEditSummaryMount} />
          <form
            className="composer"
            role="form"
            hidden={hidden}
            aria-busy={projectTransitioning || imageUploading}
            onDragOver={imageInput.onDragOver}
            onDrop={imageInput.onDrop}
            onPaste={imageInput.onPaste}
            onSubmit={(event) => {
              if (dispatchBlocked) return event.preventDefault();
              dictation.discard();
              onSubmit(event, paste.revision);
              composerRef.current?.focus();
            }}
          >
            <div className="composer__slots">
              {/* Usage limits lead, outside the sign-in surface's swap so
                their dismissals survive a refusal; then the one notice stack.
                Hidden, it drops status problems as before. */}
              {chatAuth?.page?.sessionNotices && (
                <NoticePart part="UsageLimitBanner" page={chatAuth.page} />
              )}
              <ComposerStatusNotices
                {...notices}
                {...(!hidden && {
                  workbenchError,
                  chatError,
                  chatAuth,
                  imageStatus: composerProblem(
                    "image-input",
                    dictationScope,
                    imageInput.status,
                    "attachment",
                    "info",
                  ),
                })}
              />
              {otherContext.length < attachedContext.length && (
                <TranscriptPart
                  part="ComposerAnnotations"
                  contexts={attachedContext}
                  disabled={actionDisabled}
                  onRemove={onRemoveContext}
                  chatId={dictationScope}
                />
              )}
            </div>
            <div className="composer__body">
              {(goal?.kind === "goal" ||
                (goalCapabilities &&
                  (!goalCapabilities.observes ||
                    (goal?.kind === "noGoal" && goalCapabilities.set)))) && (
                <GoalPart
                  part="BoundChatGoalControl"
                  key={dictationScope}
                  // Every chat passes its goal; only the new-chat draft has none.
                  state={goal!}
                  chatId={dictationScope}
                  details={goalDetails}
                  capabilities={goalCapabilities}
                />
              )}
              <span className="sr-only" id={descriptionId}>
                {queueing ? "Queue" : "Send"} a message to the selected harness
                and model
              </span>
              {!composerDisabled && (
                <span className="sr-only" id={`${descriptionId}-shortcut`}>
                  {composerShortcutLabel(usesMetaModifier())} focuses the
                  composer.{" "}
                  {queueing
                    ? "Enter queues a message while this turn runs."
                    : "Enter sends."}{" "}
                  Shift+Enter adds a new line.
                </span>
              )}
              <div className="composer__input-area">
                {Boolean(chatAuth?.page?.sessionSurface) && (
                  <NoticePart part="ComposerChromeGate" {...props} />
                )}
                {dictation.Mirror && dictation.activeSpan && (
                  <dictation.Mirror
                    inputRef={composerRef}
                    text={text}
                    span={dictation.activeSpan}
                  />
                )}
                <textarea
                  ref={composerRef}
                  id={fieldId}
                  aria-label="Message agent"
                  // A combobox for the `/` command menu (ARIA 1.2); its menu
                  // controller owns aria-expanded once loaded.
                  role="combobox"
                  aria-expanded={false}
                  spellCheck={false}
                  autoCorrect="off"
                  autoCapitalize="off"
                  aria-describedby={`${descriptionId}${composerDisabled ? "" : ` ${descriptionId}-shortcut`}${disabledReason ? ` ${disabledReasonId}` : ""}${paste.describedBy}`}
                  value={text}
                  rows={2}
                  data-dictation-interim={
                    dictation.activeSpan ? "true" : undefined
                  }
                  placeholder={composerPromptPlaceholder(
                    canPrompt,
                    sessionPromptUnavailable,
                  )}
                  disabled={composerDisabled}
                  {...(sessionFeatures
                    ? paste.field
                    : { onChange: (e) => onTextChange(e.target.value) })}
                  onFocus={() => setSlashArmed(true)}
                  onBlur={() => dictation.stop()}
                  onKeyDown={(event) =>
                    handleComposerKeyDown(
                      event,
                      slashArmed && !slashReady.current,
                      text,
                      dictation.listening,
                      dictation.stop,
                      enabled,
                    )
                  }
                />
                {slashArmed && (
                  <SlashPart
                    part="ComposerSlashController"
                    fieldRef={composerRef}
                    readyRef={slashReady}
                    boundChatId={commandChatId}
                    draft={!sessionFeatures}
                    disabled={hidden || composerDisabled}
                    fieldId={fieldId}
                    text={text}
                    onTextChange={onTextChange}
                  />
                )}
              </div>
              <ComposerPasteSlot
                paste={paste}
                chatId={dictationScope}
                // The new-chat draft stages files in its own slot, a chat by id.
                draft={!sessionFeatures}
                session={pasteSession}
                text={text}
                disabled={actionDisabled}
              />
              {describedReason}
              {otherContext.length > 0 && (
                <div className="composer__attachment-row">
                  <AttachmentsPart
                    part="ComposerAttachments"
                    contexts={otherContext}
                    imagePreviews={imagePreviews}
                    disabled={actionDisabled}
                    onRemove={onRemoveContext}
                  />
                </div>
              )}
              {files.parts}
            </div>
            <div className="composer__toolbar">
              {!hidden && (
                <ChatHarnessControls
                  {...harnessControls}
                  discoveryPhase={discoveryPhase}
                  modelsPending={
                    discoveryPhase === "checking" || discoveryPhase === "idle"
                  }
                  availableBinding={availableBinding}
                  canPrompt={canPrompt}
                  sessionHarnessId={sessionHarnessId}
                  selectedHarnessId={selectedHarnessId}
                  modelLabelScope={JSON.stringify([dictationScope, sessionId])}
                  inheritScope={dictationScope}
                  projectName={composerWorkspaceName(project)}
                  projectReadOnly={!!sessionId}
                  turnBusy={actionBusy || activeTurn}
                  contextUsage={usage}
                  onModeRemoved={() => composerRef.current?.focus()}
                  addActions={{
                    boundChatId: commandChatId,
                    onAttachFiles: files.attach,
                    imageAction: imageInput.action,
                    attachRefusalChatId: files.refusalChatId,
                    ...goalDetails.actions,
                    onCompact,
                  }}
                  optionsTriggerId={`${fieldId}-options`}
                />
              )}
              {!hidden && chatAuth?.page?.sessionNotices && (
                <NoticePart part="McpStatusChip" page={chatAuth.page} />
              )}
              <ComposerTurnControl
                activeTurn={activeTurn}
                hasContent={Boolean(
                  text.trim() || attachedContext.length || paste.revision,
                )}
                disabledReason={disabledReason}
                disabledReasonId={disabledReasonId}
                dictation={dictation}
                onCancelTurn={
                  actionDisabled && !onStop ? null : (onStop ?? onCancelTurn)
                }
                sendDisabled={dispatchBlocked}
              />
            </div>
          </form>
        </div>
      </div>
    </div>
  );
}
