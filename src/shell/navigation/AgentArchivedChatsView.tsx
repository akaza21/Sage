import {
  readWorkbenchError,
  useArchivedChats,
  useOpenProject,
  useProjectList,
  useProjectTransitioning,
  useUnscopedChats,
} from "../../app/workbenchReads";
import { useMemo, useState } from "react";
import "./agent-archived-chats.css";
import { RotateCcw, Trash2 } from "../../ui/leanIcons";
import { dispatchDeleteChat } from "../state/railLazySelectors";
import { dispatchRestoreChat } from "../state/agentSelectors";
import { errorMessage } from "../../domain/errors";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import { ConfirmDialog } from "../../ui/ConfirmDialog";

const ALL_SCOPE = "scope:all";
const PRIVATE_SCOPE = "scope:private";
const PAGE_SIZE = 50;

interface ArchivedRow {
  id: string;
  title: string;
  projectId: string;
  projectName: string;
}

export function AgentArchivedChatsView() {
  const project = useOpenProject();
  const projects = useProjectList();
  const unscopedChats = useUnscopedChats();
  const activeArchived = useArchivedChats();
  const transitioning = useProjectTransitioning();

  const [scope, setScope] = useState<string>(ALL_SCOPE);
  const [query, setQuery] = useState("");
  const [offset, setOffset] = useState(0);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [pendingDelete, setPendingDelete] = useState<ArchivedRow | null>(null);
  const [feedback, setFeedback] = useState<{
    kind: "status" | "error";
    text: string;
  } | null>(null);

  const rows = useMemo<ArchivedRow[]>(() => {
    const collect = (
      ownerId: string,
      ownerName: string,
      list: typeof activeArchived | undefined,
    ): ArchivedRow[] =>
      (ownerId === project?.id ? activeArchived : (list ?? [])).map((chat) => ({
        id: chat.id,
        title: chat.title,
        projectId: ownerId,
        projectName: ownerName,
      }));

    if (scope === PRIVATE_SCOPE) {
      return unscopedChats
        .flatMap((g) => collect(g.id, "Unscoped", g.railArchived))
        .slice(0, 200);
    }
    if (scope !== ALL_SCOPE) {
      const target =
        scope === project?.id
          ? { id: project.id, name: project.name, railArchived: activeArchived }
          : projects.find((item) => item.id === scope);
      return target ? collect(target.id, target.name, target.railArchived) : [];
    }
    const all: ArchivedRow[] = [];
    const seen = new Set<string>();
    if (project && !project.isInternal) {
      seen.add(project.id);
      all.push(...collect(project.id, project.name, activeArchived));
    }
    for (const item of projects.slice(0, 200)) {
      if (seen.has(item.id)) continue;
      seen.add(item.id);
      all.push(...collect(item.id, item.name, item.railArchived));
    }
    for (const item of unscopedChats) {
      if (seen.has(item.id)) continue;
      seen.add(item.id);
      all.push(...collect(item.id, "Unscoped", item.railArchived));
    }
    return all;
  }, [activeArchived, project, projects, scope, unscopedChats]);

  const trimmed = query.trim().toLowerCase();
  const filtered = useMemo(
    () =>
      trimmed
        ? rows.filter(
            (r) =>
              r.title.toLowerCase().includes(trimmed) ||
              r.projectName.toLowerCase().includes(trimmed),
          )
        : rows,
    [rows, trimmed],
  );

  const start = Math.min(
    offset,
    Math.max(0, Math.floor((filtered.length - 1) / PAGE_SIZE) * PAGE_SIZE),
  );
  const pageRows = filtered.slice(start, start + PAGE_SIZE);

  async function restore(row: ArchivedRow) {
    if (busyId || transitioning) return;
    setBusyId(row.id);
    setFeedback(null);
    try {
      const ok = await dispatchRestoreChat(row.id, row.projectId);
      setFeedback(
        ok
          ? { kind: "status", text: `Restored "${row.title}".` }
          : {
              kind: "error",
              text: readWorkbenchError() ?? "Could not restore chat.",
            },
      );
    } catch (cause) {
      setFeedback({ kind: "error", text: errorMessage(cause) });
    } finally {
      setBusyId(null);
    }
  }

  async function confirmDelete(row: ArchivedRow) {
    setPendingDelete(null);
    if (busyId || transitioning) return;
    setBusyId(row.id);
    setFeedback(null);
    try {
      const ok = await dispatchDeleteChat(row.id, row.projectId);
      setFeedback(
        ok
          ? { kind: "status", text: `Deleted "${row.title}".` }
          : {
              kind: "error",
              text: readWorkbenchError() ?? "Could not delete chat.",
            },
      );
    } catch (cause) {
      setFeedback({ kind: "error", text: errorMessage(cause) });
    } finally {
      setBusyId(null);
    }
  }

  return (
    <section className="archived-chats-view" aria-label="Archived chats">
      <div className="archived-chats-view__controls">
        <select
          className="select archived-chats-view__select"
          aria-label="Filter archived chats by project"
          value={scope}
          disabled={transitioning}
          onChange={(event) => {
            setScope(event.target.value);
            setOffset(0);
            setFeedback(null);
          }}
        >
          <option value={ALL_SCOPE}>All projects</option>
          {project && !project.isInternal ? (
            <option value={project.id}>{project.name}</option>
          ) : null}
          {projects
            .slice(0, 200)
            .filter((item) => item.id !== project?.id)
            .map((item) => (
              <option key={item.id} value={item.id}>
                {item.name}
              </option>
            ))}
          {unscopedChats.length > 0 ? (
            <option value={PRIVATE_SCOPE}>Chats without a project</option>
          ) : null}
        </select>
        <input
          type="search"
          className="input archived-chats-view__filter"
          aria-label="Filter archived chats"
          placeholder="Filter archived chats…"
          maxLength={128}
          value={query}
          onChange={(event) => {
            setQuery(event.currentTarget.value);
            setOffset(0);
          }}
        />
      </div>

      {feedback ? (
        <p
          className={`archived-chats-view__feedback${feedback.kind === "error" ? " archived-chats-view__feedback--error" : ""}`}
          role={feedback.kind === "error" ? "alert" : "status"}
        >
          {feedback.text}
        </p>
      ) : null}

      {pageRows.length > 0 ? (
        <ul className="archived-chats-view__list">
          {pageRows.map((row) => (
            <li
              key={`${row.projectId}:${row.id}`}
              className="archived-chats-view__row"
            >
              <div className="archived-chats-view__meta">
                <span className="archived-chats-view__title" title={row.title}>
                  {row.title}
                </span>
                {scope === ALL_SCOPE ? (
                  <span className="archived-chats-view__project">
                    {row.projectName}
                  </span>
                ) : null}
              </div>
              <div className="archived-chats-view__actions">
                <button
                  type="button"
                  className="archived-chats-view__btn"
                  aria-label={`Restore ${row.title}`}
                  title="Restore chat"
                  disabled={busyId !== null || transitioning}
                  onClick={() => void restore(row)}
                >
                  <RotateCcw size={13} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className="archived-chats-view__btn archived-chats-view__btn--danger"
                  aria-label={`Delete ${row.title} permanently`}
                  title="Delete permanently"
                  disabled={busyId !== null || transitioning}
                  onClick={() => setPendingDelete(row)}
                >
                  <Trash2 size={13} aria-hidden="true" />
                </button>
              </div>
            </li>
          ))}
        </ul>
      ) : (
        <p className="project-empty-copy" role="status">
          {trimmed
            ? "No archived chats match this filter."
            : "No archived chats."}
        </p>
      )}

      {filtered.length > PAGE_SIZE ? (
        <div className="archived-chats-view__pagination">
          <button
            type="button"
            className="button button--compact"
            disabled={start === 0}
            onClick={() => setOffset(Math.max(0, start - PAGE_SIZE))}
          >
            Previous
          </button>
          <span>
            {start + 1}–{Math.min(start + PAGE_SIZE, filtered.length)} of{" "}
            {filtered.length}
          </span>
          <button
            type="button"
            className="button button--compact"
            disabled={start + PAGE_SIZE >= filtered.length}
            onClick={() => setOffset(start + PAGE_SIZE)}
          >
            Next
          </button>
        </div>
      ) : null}

      <div className="archived-chats-view__footer">
        <button
          type="button"
          className="archived-chats-view__settings-link"
          onClick={() => useAgentSettingsState.getState().open("Data")}
        >
          Bulk cleanup in Settings…
        </button>
      </div>

      {pendingDelete ? (
        <ConfirmDialog
          title="Delete chat permanently?"
          description={`"${pendingDelete.title}" and its saved transcript will be permanently deleted. This cannot be undone.`}
          confirmLabel="Delete permanently"
          onCancel={() => setPendingDelete(null)}
          onConfirm={() => void confirmDelete(pendingDelete)}
        />
      ) : null}
    </section>
  );
}

export default AgentArchivedChatsView;
