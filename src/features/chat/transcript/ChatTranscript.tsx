import {
  memo,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type RefObject,
} from "react";
import { useAcpPageSelect } from "../../../app/acp/acpPageSelectors";
import { type AcpChatPage } from "../../../domain/acp";
import { type ChatMessage } from "../../../domain/chat";
import type { ProjectRootSummary } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";
import { ArrowDown } from "../../../ui/leanIcons";
import { Notice } from "../../../ui/Notice";
import { isSideChatId } from "../../../shared/state/sideChatState";
import { ChatHome } from "../home/ChatHome";
import {
  ChatTranscriptFooter,
  ForkChatDialogHost,
} from "./ChatTranscriptFooter";
import {
  AcpChatProjection,
  latestRetryPrompt,
  type OpenResourceTarget,
} from "../acp";
import {
  AcpAnnouncementRegions,
  type Announcement,
} from "../acp/projection/AcpAnnouncementRegions";
import { AnswerCopyFeedback } from "./AnswerActions";
import "../home/chat-home.css";
import { composerWorkspaceName } from "../composer/composerChrome";
import { LegacyTranscriptPart, NoticePart } from "../lazyParts";
import { isNewProjectChat } from "../home/newProjectChat";
import { TranscriptInteractionsGate, TranscriptPart } from "./transcriptLazy";
import { ChatFollowEndControl } from "./ChatFollowEndControl";

function LiveAcpTranscript({
  chatId,
  page,
  ...props
}: ComponentProps<typeof AcpChatProjection> & { chatId?: string }) {
  const liveTurns = useAcpPageSelect(chatId, (current) =>
    current &&
    current.projectId === page.projectId &&
    current.chatId === page.chatId
      ? current.turns
      : null,
  );
  const liveRevision = useAcpPageSelect(chatId, (current) =>
    current &&
    current.projectId === page.projectId &&
    current.chatId === page.chatId
      ? current.projectionRevision
      : null,
  );
  const livePage =
    liveTurns && liveTurns !== page.turns
      ? {
          ...page,
          turns: liveTurns,
          projectionRevision: liveRevision ?? page.projectionRevision,
        }
      : page;
  return <AcpChatProjection {...props} page={livePage} />;
}

export const ChatTranscript = memo(function ChatTranscript({
  chatId,
  editSummaryContainer = null,
  transcriptRef,
  contentRef,
  endRef,
  onScroll,
  projectTransitioning,
  project = null,
  useNativeAcp,
  page,
  focused,
  projectRoots,
  retentionIncomplete,
  onOpenResource,
  onOpenInEditor,
  hasEarlier,
  historyLoading = false,
  pageExpected = false,
  loadingEarlier,
  historyError,
  firstPageError = null,
  onLoadEarlier,
  onReloadHistory = onLoadEarlier,
  historyScope,
  messages,
  developmentSimulator,
  onRetry,
  onReviewChanges,
  showJumpToLatest = false,
  onJumpToLatest,
  followEndOwnerKey,
  followEndRevision,
  followEndSendKey,
  followEndRunning,
  pendingPrompt = null,
  homeHarnessName,
  homeModelId,
  onSelectStarter,
}: {
  chatId?: string;
  editSummaryContainer?: HTMLDivElement | null;
  transcriptRef: RefObject<HTMLDivElement | null>;
  contentRef: RefObject<HTMLDivElement | null>;
  endRef: RefObject<HTMLDivElement | null>;
  onScroll?: () => void;
  projectTransitioning: boolean;
  project?: { id: string; name: string } | null;
  useNativeAcp: boolean;
  page: AcpChatPage | null;
  focused: boolean;
  projectRoots: readonly ProjectRootSummary[];
  retentionIncomplete: boolean;
  onOpenResource: (
    resource: ResourceRef,
    target: OpenResourceTarget,
    origin?: {
      projectId: AcpChatPage["projectId"];
      chatId: AcpChatPage["chatId"];
      sessionId: NonNullable<AcpChatPage["currentSessionId"]>;
    },
  ) => void;
  onOpenInEditor?: (
    resource: ResourceRef,
    target: OpenResourceTarget,
    origin?: {
      projectId: AcpChatPage["projectId"];
      chatId: AcpChatPage["chatId"];
      sessionId: NonNullable<AcpChatPage["currentSessionId"]>;
    },
  ) => void;
  hasEarlier: boolean;
  historyLoading?: boolean;
  pageExpected?: boolean;
  loadingEarlier: boolean;
  historyError: string | null;
  firstPageError?: string | null;
  onLoadEarlier: () => void;
  onReloadHistory?: () => void;
  historyScope?: string;
  messages: readonly ChatMessage[];
  developmentSimulator: boolean;
  onRetry?: () => void;
  onReviewChanges?: () => void;
  /** "activity": follow is paused and a running turn grew below. */
  showJumpToLatest?: boolean | "activity";
  onJumpToLatest?: () => void;
  followEndOwnerKey?: string;
  followEndRevision?: string | number;
  followEndSendKey?: string | number | null;
  followEndRunning?: boolean;
  pendingPrompt?: string | null;
  homeHarnessName?: string | null;
  homeModelId?: string | null;
  onSelectStarter?: (prompt: string) => void;
}) {
  const copySequence = useRef(0);
  const focusedRef = useRef(focused);
  useLayoutEffect(() => {
    focusedRef.current = focused;
  }, [focused]);
  const [copyFeedback, setCopyFeedback] = useState<{
    scope: string;
    announcement: Announcement;
  } | null>(null);
  const scope =
    useNativeAcp && page
      ? JSON.stringify([
          page.projectId,
          page.chatId,
          page.currentSessionId,
          page.turns.at(-1)?.id,
        ])
      : (messages.at(-1)?.text ?? "");
  const feedback =
    copyFeedback?.scope === scope ? copyFeedback.announcement : null;
  // Stable per scope: it is also every earlier and inherited answer's
  // Copy announcer (AnswerCopyFeedback).
  const announceCopy = useCallback(
    (text: string) => {
      if (!focusedRef.current) return;
      setCopyFeedback({
        scope,
        announcement: { id: `answer-copy:${++copySequence.current}`, text },
      });
    },
    [scope],
  );
  const forgetCopyFeedback = useCallback((id: string) => {
    setCopyFeedback((current) =>
      current?.announcement.id === id ? null : current,
    );
  }, []);
  const retryAction = useMemo(
    () =>
      useNativeAcp &&
      page &&
      !isSideChatId(page.chatId) &&
      latestRetryPrompt(page)
        ? onRetry
        : undefined,
    [useNativeAcp, page, onRetry],
  );
  const projectName = composerWorkspaceName(project, 1024);
  const jumpLabel =
    showJumpToLatest === "activity"
      ? "New activity below. Jump to latest"
      : "Jump to latest";
  const pending = pendingPrompt?.trim() || "";
  const showHome =
    !pending &&
    isNewProjectChat({
      useNativeAcp,
      page,
      project,
      projectTransitioning,
      loadingEarlier,
      historyError,
      hasEarlier,
      retentionIncomplete,
    });
  const historyFailure = historyError ?? firstPageError;
  const noticeFailure = projectTransitioning ? null : historyFailure;
  const historyNotice = (
    <Notice
      identity={
        projectTransitioning
          ? `project-transition:${project?.id ?? "current"}`
          : `history-load:${historyScope ?? page?.chatId ?? project?.id ?? "current"}`
      }
      severity={noticeFailure ? "blocking" : "info"}
      message={
        projectTransitioning
          ? "Loading the authoritative project…"
          : noticeFailure
            ? "Chat history could not be loaded."
            : "Loading chat history…"
      }
      progress={!noticeFailure}
      action={
        noticeFailure ? { label: "Retry", onClick: onReloadHistory } : undefined
      }
      details={noticeFailure}
    />
  );
  return (
    <ForkChatDialogHost focusRoot={transcriptRef}>
      <AnswerCopyFeedback.Provider value={announceCopy}>
        <div
          ref={transcriptRef}
          className={`message-list${showHome ? " message-list--home" : ""}`}
          onScroll={onScroll}
        >
          <div ref={contentRef} className="message-list__content">
            {projectTransitioning ||
            (useNativeAcp &&
              !page &&
              !pending &&
              (historyLoading || historyFailure || pageExpected)) ? (
              // A native chat never falls through to the legacy transcript
              // while its first page is on the way.
              historyNotice
            ) : useNativeAcp && (page || pending) ? (
              <>
                {page?.forkedFrom || page?.sessionNotices?.length ? (
                  <NoticePart
                    part="SessionStrip"
                    page={page}
                    hasEarlier={hasEarlier}
                  />
                ) : null}
                {page && (page.turns.length > 0 || !pending) ? (
                  <LiveAcpTranscript
                    chatId={chatId}
                    page={page}
                    editSummaryContainer={editSummaryContainer}
                    active
                    focused={focused}
                    projectRoots={projectRoots}
                    retentionIncomplete={retentionIncomplete}
                    onOpenResource={onOpenResource}
                    onOpenInEditor={onOpenInEditor}
                    hasEarlier={hasEarlier}
                    loadingEarlier={loadingEarlier}
                    historyError={historyError}
                    onLoadEarlier={onLoadEarlier}
                    onRetry={retryAction}
                    onReviewChanges={onReviewChanges}
                    feedback={feedback}
                    onFeedbackQueued={forgetCopyFeedback}
                    emptyState={
                      showHome ? (
                        isSideChatId(page.chatId) ? (
                          <TranscriptPart part="SideChatHome" />
                        ) : (
                          <ChatHome
                            projectName={projectName}
                            harnessName={homeHarnessName}
                            modelId={homeModelId}
                            onSelectStarter={onSelectStarter}
                          />
                        )
                      ) : !hasEarlier &&
                        page.nextCursor === null &&
                        !retentionIncomplete &&
                        historyError ? (
                        historyNotice
                      ) : undefined
                    }
                  />
                ) : null}
                {page?.sessionSurface ? (
                  // After the turns: Undo and background tasks belong to the
                  // latest one, not above the first prompt.
                  <NoticePart part="SessionStrip" page={page} active />
                ) : null}
                {pending ? (
                  <section
                    className="acp-turn acp-turn--pending"
                    aria-label="Sending message"
                  >
                    <div className="acp-turn__items">
                      <article className="acp-message acp-message--user">
                        <div className="acp-message__body">{pending}</div>
                      </article>
                      <p
                        className="acp-thought acp-live-shimmer"
                        data-activity-kind="thought"
                      >
                        Thinking
                      </p>
                    </div>
                  </section>
                ) : null}
              </>
            ) : (
              <LegacyTranscriptPart
                part="ChatLegacyTranscript"
                messages={messages}
                developmentSimulator={developmentSimulator}
              />
            )}
            {useNativeAcp && (page || pending) ? null : (
              <ChatTranscriptFooter key={scope} messages={messages} />
            )}
            {focused && (!useNativeAcp || !page) ? (
              <AcpAnnouncementRegions
                page={null}
                feedback={feedback}
                onFeedbackQueued={forgetCopyFeedback}
              />
            ) : null}
          </div>
          <div ref={endRef} />
          {useNativeAcp && page && !projectTransitioning ? (
            <TranscriptInteractionsGate
              key={page.chatId}
              chatId={page.chatId}
              focused={focused}
              contentRef={contentRef}
            />
          ) : null}
        </div>

        {followEndOwnerKey !== undefined ? (
          <ChatFollowEndControl
            chatId={chatId}
            useNativeAcp={useNativeAcp}
            ownerKey={followEndOwnerKey}
            revision={followEndRevision}
            sendKey={followEndSendKey}
            running={followEndRunning}
            transcriptRef={transcriptRef}
            contentRef={contentRef}
            endRef={endRef}
          />
        ) : (
          <button
            className="chat-follow-end"
            type="button"
            hidden={!showJumpToLatest}
            data-mode={showJumpToLatest === "activity" ? "activity" : undefined}
            aria-label={jumpLabel}
            title={jumpLabel}
            onClick={onJumpToLatest}
          >
            <ArrowDown size={24} aria-hidden="true" />
          </button>
        )}
      </AnswerCopyFeedback.Provider>
    </ForkChatDialogHost>
  );
});
