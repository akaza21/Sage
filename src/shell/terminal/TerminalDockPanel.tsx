import { useEffect, useEffectEvent, useRef, useState } from "react";

import { IconButton } from "../../ui/QuestionBadgeIcon";
import { useTerminalHandoff } from "../../app/workbenchReads";
import {
  closeUserTerminal,
  createUserTerminal,
  terminalErrorLabel,
  writeUserTerminal,
  type UserTerminalScope,
  type UserTerminalSession,
} from "../../services/userTerminalDesktop";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { useEnterMotion } from "../../ui/resizeSession";
import { ChevronDown, Plus, X, TerminalSquare } from "../../ui/leanIcons";

/** `a` when it is for exactly the native scope `b`, otherwise null. */
export const forScope = <T extends UserTerminalScope>(
  a: T | null | undefined,
  b: UserTerminalScope,
) =>
  a?.projectId === b.projectId &&
  a.projectGeneration === b.projectGeneration &&
  (a.chatId ?? null) === (b.chatId ?? null)
    ? a
    : null;

const loadTerminalView = () =>
  Promise.all([import("./TerminalDock"), import("./TerminalContextMenu")]).then(
    ([dock]) => dock,
  );

type SessionEntry = readonly [
  session: UserTerminalSession,
  ended: boolean,
  message: string | null,
];

/** One chat's terminal tabs; the lazy dock entry mounts it for its scope. */
export function TerminalDockPanel({
  inert,
  scope,
  onClose,
  visible,
  open,
}: {
  inert?: boolean;
  scope: UserTerminalScope;
  onClose: () => void;
  visible: boolean;
  open: boolean;
}) {
  const limit = scope.chatId ? 4 : 16;
  const [entries, setEntries] = useState<SessionEntry[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  // Bit 1: create in flight; bit 2: close in flight.
  const [busy, setBusy] = useState(0);
  const [collapsed, setCollapsed] = useState(false);
  if (!open && collapsed) setCollapsed(false);
  const [message, setMessage] = useState<string | null>(null);
  // A pending handoff for this dock's chat and project takes the next new tab;
  // one for another chat or project stays pending until its sender expires it.
  const handoff = forScope(useTerminalHandoff(), scope);
  // Short private fields (`l` list, `b` busy mask, `e` epoch, `c` autoClose).
  const ownerRef = useRef({
    l: [] as SessionEntry[],
    b: 0,
    e: 0,
    c: false,
  });

  const commit = (next: SessionEntry[]) =>
    setEntries((ownerRef.current.l = next));

  const runBusy = async (
    bit: number,
    work: (o: typeof ownerRef.current, epoch: number) => Promise<void>,
  ) => {
    const o = ownerRef.current;
    const epoch = o.e;
    if (o.b & bit) return;
    setBusy((o.b |= bit));
    try {
      await work(o, epoch);
    } catch (error) {
      if (o.e === epoch) setMessage(terminalErrorLabel(error));
    } finally {
      if (o.e === epoch) {
        setBusy((o.b &= ~bit));
        if (bit & 1 && o.c && !o.l.length) onClose();
      }
    }
  };

  const create = () =>
    runBusy(1, async (o, epoch) => {
      if (o.l.length >= limit) return handoff?.run(null);
      setMessage(null);
      const session = await createUserTerminal(scope, 80, 24);
      // A tab the dock no longer owns closes best effort, without waiting.
      if (o.e !== epoch)
        return void closeUserTerminal(scope, session).catch(() => {});
      o.c = false;
      commit([...o.l, [session, false, null]]);
      setActiveId(session.sessionId);
      setCollapsed(false);
      // Typed through the keystroke write path, unterminated, so it stays unrun.
      // The sender types nothing once it timed out, and reports a failed write.
      handoff?.run((text) => writeUserTerminal(scope, session, text));
    });
  const autoCreate = useEffectEvent(create);

  useEffect(() => {
    const o = ownerRef.current;
    o.e++;
    return () => {
      o.e++;
      o.b &= ~1;
      setBusy((current) => current & ~1);
      o.l.splice(0).forEach(([s]) => {
        void closeUserTerminal(scope, s).catch(() => {});
      });
    };
  }, [scope]);

  const count = entries.length;
  useEffect(() => {
    if (!visible || (count && !handoff)) return;
    const o = ownerRef.current;
    const epoch = o.e;
    // A tab in flight holds `create`; one that lands changes `entries` first.
    queueMicrotask(() => o.e === epoch && void autoCreate());
  }, [visible, count, handoff, scope]);

  const close = (sessionId: string) =>
    runBusy(2, async (o) => {
      const index = o.l.findIndex(([s]) => s.sessionId === sessionId);
      if (index < 0) return;
      await closeUserTerminal(scope, o.l[index]![0]);
      // Closing is serialized; a concurrent creation can only append.
      const next = o.l.filter((_, i) => i !== index);
      commit(next);
      setActiveId((current) =>
        current === sessionId
          ? ((next[index] ?? next[index - 1])?.[0].sessionId ?? null)
          : current,
      );
      if (!next.length) {
        if (o.b & 1) o.c = true;
        else onClose();
      }
    });

  const dockRef = useRef<HTMLElement | null>(null);
  useEnterMotion(dockRef, visible);
  const status =
    message ?? entries.find(([s]) => s.sessionId === activeId)?.[2];
  return (
    <section
      ref={dockRef}
      className={`terminal-dock${collapsed ? " terminal-dock--collapsed" : ""}`}
      aria-label="Terminal"
      hidden={!visible}
      inert={inert}
    >
      <div className="terminal-dock__header">
        <div
          className="terminal-dock__tabs"
          role="tablist"
          aria-label="Terminal tabs"
        >
          {entries.map(([session], index) => {
            const id = session.sessionId;
            return (
              <div className="terminal-dock__tab" key={id}>
                <button
                  type="button"
                  role="tab"
                  className="terminal-dock__tab-label"
                  aria-selected={id === activeId}
                  title={session.shellPath}
                  onClick={() => setActiveId(id)}
                >
                  <TerminalSquare size={14} />
                  <span>
                    {session.shellPath.split(/[\\/]/).pop()}
                    {count > 1 && ` ${index + 1}`}
                  </span>
                </button>
                <IconButton
                  aria-label="Close terminal tab"
                  disabled={!!(busy & 2)}
                  onClick={() => void close(id)}
                >
                  <X size={14} />
                </IconButton>
              </div>
            );
          })}
        </div>
        <div className="terminal-dock__actions">
          <IconButton
            aria-label="New terminal"
            disabled={!!(busy & 1) || count >= limit}
            onClick={create}
          >
            <Plus size={16} />
          </IconButton>
          <IconButton
            aria-label={`${collapsed ? "Expand" : "Collapse"} terminal`}
            onClick={() => setCollapsed(!collapsed)}
          >
            <ChevronDown size={16} />
          </IconButton>
        </div>
      </div>
      {!collapsed && status && (
        <p className="terminal-dock__message" role="status">
          {status}
        </p>
      )}
      {!!count && (
        <LazyModuleBoundary
          label="Terminal"
          load={loadTerminalView}
          fallback={null}
          render={(TerminalView) =>
            entries.map(([session, ended]) => (
              <TerminalView
                key={session.sessionId}
                scope={scope}
                session={session}
                ended={ended}
                visible={
                  visible && !collapsed && session.sessionId === activeId
                }
                onStatus={(s, end) =>
                  commit(
                    ownerRef.current.l.map((e) =>
                      e[0] === session ? [session, e[1] || !!end, s] : e,
                    ),
                  )
                }
              />
            ))
          }
        />
      )}
    </section>
  );
}
