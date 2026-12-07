import { Fragment, useEffect, useMemo, useState } from "react";
import { useAcpPageHead } from "../../../app/acp/acpPageSelectors";
import { acpProjectionStoreFor } from "../../../app/acp/acpProjectionRegistry";
import type { ImportedHistory } from "../../../services/nativeSessionImport";
import { useChatWorkbench } from "../state/selectors";
import type { AcpChatPage, ProjectGeneration } from "../../../domain/acp";
import { getGoalChatPage } from "../../../services/acpGoalDesktop";
import { turnViews, type TurnView } from "../home/newProjectChat";
import { LazyModuleBoundary } from "../../../ui/LazyModuleBoundary";
import { TurnDaySeparator } from "../acp/turns/AcpTurnDates";
import { useTurnDayTimestamps } from "../acp/turns/useTurnDayTimestamps";
import { GitBranch } from "../../../ui/leanIcons";
import "./fork-history.css";
import { useNativeTransitionEpoch } from "../../../app/workbenchReads";
export function ForkDivider({
  parentChatId,
  forkTurnId,
  forkChatId,
}: {
  parentChatId: string;
  forkTurnId?: string;
  forkChatId?: string;
}) {
  const open = useChatWorkbench((state) =>
    state.tabs.some((tab) => tab.kind === "chat" && tab.id === parentChatId),
  );
  const activateTab = useChatWorkbench((state) => state.activateTab);
  const inherited = useInheritedHistory(parentChatId, forkTurnId, forkChatId);
  return (
    <>
      <p className="acp-history-notice">This chat shares the project folder.</p>
      {inherited ? (
        <InheritedHistory
          page={inherited}
          earlier={inherited.earlier}
          label="History from the parent chat"
        />
      ) : null}
      <div className="chat-fork-divider">
        <GitBranch size={14} />
        {open ? (
          <button
            type="button"
            className="chat-fork-divider__link"
            onClick={() => void activateTab(parentChatId)}
          >
            Continued from chat
          </button>
        ) : (
          <span>Continued from an archived chat</span>
        )}
      </div>
    </>
  );
}

/** Subscribe to the current page only while imported history can be shown. */
export function ImportedHistoryView({
  chatId,
  history,
}: {
  chatId: string;
  history: ImportedHistory;
}) {
  // The imported turns replace the live ones, so only the page head (which a
  // streamed delta leaves unchanged) is subscribed; turn views never read the
  // projection revision, which is taken as of the head's last change.
  const head = useAcpPageHead(chatId);
  const page = useMemo<AcpChatPage | null>(
    () =>
      head && {
        ...head,
        projectionRevision:
          acpProjectionStoreFor(chatId).getState().page?.projectionRevision ??
          ("" as AcpChatPage["projectionRevision"]),
        turns: history.turns,
      },
    [chatId, head, history.turns],
  );
  return page ? (
    <InheritedHistory
      page={page}
      earlier={history.retentionLimited}
      label="History from the imported session"
    />
  ) : null;
}

export function InheritedHistory({
  page,
  earlier,
  label,
}: {
  page: AcpChatPage;
  earlier: boolean;
  label: string;
}) {
  return (
    <div className="chat-fork-inherited" aria-label={label} role="group">
      {earlier ? (
        <p className="acp-history-notice">Earlier history isn&apos;t shown.</p>
      ) : null}
      <InheritedTurns page={page} />
    </div>
  );
}

const MAX_INHERITED_TURNS = 20;

// The fork transcript owns the navigator, find, virtual list and edit summary.
const loadInheritedRows = () =>
  (
    turnViews.load ?? (() => Promise.reject(new Error("Turn loader unbound")))
  )().then(({ Turn }) => ({
    default: ({ page }: { page: AcpChatPage }) => (
      <InheritedRows page={page} TurnView={Turn} />
    ),
  }));

export function InheritedTurns({ page }: { page: AcpChatPage }) {
  return (
    <LazyModuleBoundary
      label="Inherited history"
      load={loadInheritedRows}
      render={(Rows) => <Rows page={page} />}
    />
  );
}

function InheritedRows({
  page,
  TurnView,
}: {
  page: AcpChatPage;
  TurnView: TurnView;
}) {
  const dayTimestamps = useTurnDayTimestamps(page.turns);
  return page.turns.map((turn, index) => (
    <Fragment key={turn.id}>
      <TurnDaySeparator timestamp={dayTimestamps[index]} />
      <section className="chat-fork-turn" aria-label={`Turn ${index + 1}`}>
        <TurnView page={page} turn={turn} inherited />
      </section>
    </Fragment>
  ));
}

type Inherited = AcpChatPage & {
  forkTurnId: string;
  earlier: boolean;
};

function useInheritedHistory(
  parentChatId: string,
  forkTurnId: string | undefined,
  forkChatId?: string,
) {
  const projectId = useChatWorkbench((state) => state.project?.id);
  const generation = useNativeTransitionEpoch();
  const [inherited, setInherited] = useState<Inherited | null>(null);
  useEffect(() => {
    if (!projectId || !forkTurnId) return;
    let live = true;
    void getGoalChatPage({
      projectId: projectId as AcpChatPage["projectId"],
      projectGeneration: String(generation) as ProjectGeneration,
      chatId: parentChatId as AcpChatPage["chatId"],
      cursor: null,
      ...(forkChatId
        ? { forkHistoryFor: forkChatId as AcpChatPage["chatId"] }
        : {}),
    })
      .then((page) => {
        if (!live || page.chatId !== parentChatId) return;
        const sessionOrd = new Map(
          page.sessions.map((session) => [session.id, session.ordinal]),
        );
        const turns = page.turns
          .map((turn) => ({
            ...turn,
            items: turn.items.slice().sort((a, b) => a.ordinal - b.ordinal),
          }))
          .sort(
            (a, b) =>
              (sessionOrd.get(a.sessionId) ?? 0) -
                (sessionOrd.get(b.sessionId) ?? 0) || a.ordinal - b.ordinal,
          );
        const end = forkChatId
          ? turns.length
          : turns.findIndex((turn) => turn.id === forkTurnId) + 1;
        if (!end) return setInherited(null);
        const start = Math.max(0, end - MAX_INHERITED_TURNS);
        setInherited({
          ...page,
          forkTurnId,
          earlier: start > 0 || page.nextCursor !== null,
          turns: turns.slice(start, end),
        });
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [projectId, generation, parentChatId, forkTurnId, forkChatId]);
  return inherited?.chatId === parentChatId &&
    inherited.forkTurnId === forkTurnId
    ? inherited
    : null;
}
