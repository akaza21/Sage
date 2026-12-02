import { useEffect, useState, type DragEvent } from "react";

import {
  SAGE_BROWSER_TAB_DRAG_MIME,
  usePinnedAppsStore,
  type BrowserTabDragPayload,
} from "../app/pinnedAppsStore";
import type {
  PinnedAppAccess,
  PinnedAppScope,
} from "../ports/nativePinnedAppsPort";
import { PinnedAppRow } from "./PinnedAppRow";
import "./pinned-apps.css";

const APP_PRESETS: ReadonlyArray<{ title: string; url: string }> = [
  { title: "Gmail", url: "https://mail.google.com" },
  { title: "GitHub", url: "https://github.com" },
  { title: "Linear", url: "https://linear.app" },
  { title: "Jira", url: "https://id.atlassian.com" },
  { title: "Slack", url: "https://app.slack.com" },
  { title: "LinkedIn", url: "https://www.linkedin.com" },
  { title: "Notion", url: "https://www.notion.so" },
];

function normalizeUrlInput(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  return `https://${trimmed}`;
}

export function PinnedAppsSection({
  currentProjectId,
  addOpen,
  onAddOpenChange,
}: {
  currentProjectId: string | null;
  addOpen: boolean;
  onAddOpenChange: (open: boolean) => void;
}) {
  const apps = usePinnedAppsStore((s) => s.apps);
  const error = usePinnedAppsStore((s) => s.error);
  const refresh = usePinnedAppsStore((s) => s.refresh);
  const pin = usePinnedAppsStore((s) => s.pin);
  const open = usePinnedAppsStore((s) => s.open);
  const clearError = usePinnedAppsStore((s) => s.clearError);
  const [dropActive, setDropActive] = useState(false);
  const [menuAppId, setMenuAppId] = useState<string | null>(null);
  const [urlInput, setUrlInput] = useState("");
  const [titleInput, setTitleInput] = useState("");
  const [scopeInput, setScopeInput] = useState<PinnedAppScope>("global");
  const [accessInput, setAccessInput] = useState<PinnedAppAccess>("readOnly");

  useEffect(() => {
    void refresh(currentProjectId);
  }, [currentProjectId, refresh]);

  const handleDragOver = (event: DragEvent<HTMLDivElement>) => {
    if (event.dataTransfer.types.includes(SAGE_BROWSER_TAB_DRAG_MIME)) {
      event.preventDefault();
      event.dataTransfer.dropEffect = "copy";
      setDropActive(true);
    }
  };

  const handleDrop = (event: DragEvent<HTMLDivElement>) => {
    setDropActive(false);
    const raw = event.dataTransfer.getData(SAGE_BROWSER_TAB_DRAG_MIME);
    if (!raw) return;
    event.preventDefault();
    try {
      const payload = JSON.parse(raw) as BrowserTabDragPayload;
      if (payload.tabId) {
        void pin(
          {
            tabId: payload.tabId,
            url: payload.url,
            title: payload.title,
            scope: "global",
          },
          currentProjectId,
        );
      }
    } catch {
      // Ignore malformed drop payload
    }
  };

  const submitAdd = async () => {
    const normalized = normalizeUrlInput(urlInput);
    if (!normalized) return;
    clearError();
    const created = await pin(
      {
        url: normalized,
        title: titleInput.trim() || undefined,
        scope: scopeInput,
        projectId:
          scopeInput === "project"
            ? (currentProjectId ?? undefined)
            : undefined,
        agentAccess: accessInput,
      },
      currentProjectId,
    );
    if (created) {
      setUrlInput("");
      setTitleInput("");
      onAddOpenChange(false);
      void open(created.id);
    }
  };

  return (
    <div
      className={`pinned-apps${dropActive ? " pinned-apps--drop-active" : ""}`}
      data-testid="pinned-apps-dropzone"
      onDragOver={handleDragOver}
      onDragLeave={() => setDropActive(false)}
      onDrop={handleDrop}
    >
      {addOpen ? (
        <form
          className="pinned-apps-popover"
          onSubmit={(event) => {
            event.preventDefault();
            void submitAdd();
          }}
        >
          <div className="pinned-apps-popover__presets">
            {APP_PRESETS.map((preset) => (
              <button
                key={preset.title}
                type="button"
                className="pinned-apps-popover__preset"
                onClick={() => {
                  setTitleInput(preset.title);
                  setUrlInput(preset.url);
                }}
              >
                {preset.title}
              </button>
            ))}
          </div>
          <label className="pinned-apps-popover__field">
            <span>App URL</span>
            <input
              type="text"
              placeholder="https://github.com"
              value={urlInput}
              onChange={(event) => setUrlInput(event.target.value)}
              autoFocus
            />
          </label>
          <label className="pinned-apps-popover__field">
            <span>Name (optional)</span>
            <input
              type="text"
              placeholder="GitHub PRs"
              maxLength={128}
              value={titleInput}
              onChange={(event) => setTitleInput(event.target.value)}
            />
          </label>
          <label className="pinned-apps-popover__field">
            <span>Scope</span>
            <select
              value={scopeInput}
              onChange={(event) =>
                setScopeInput(event.target.value as PinnedAppScope)
              }
            >
              <option value="global">Global (all projects)</option>
              {currentProjectId ? (
                <option value="project">This project only</option>
              ) : null}
            </select>
          </label>
          <label className="pinned-apps-popover__field">
            <span>Agent access</span>
            <select
              value={accessInput}
              onChange={(event) =>
                setAccessInput(event.target.value as PinnedAppAccess)
              }
            >
              <option value="readOnly">Read-only (recommended)</option>
              <option value="interactive">Interactive (forms & clicks)</option>
              <option value="off">UI only (hidden from agents)</option>
            </select>
          </label>
          <div className="pinned-apps-popover__actions">
            <button
              type="button"
              className="pinned-apps-popover__btn"
              onClick={() => onAddOpenChange(false)}
            >
              Cancel
            </button>
            <button
              type="submit"
              className="pinned-apps-popover__btn pinned-apps-popover__btn--primary"
            >
              Pin &amp; Open
            </button>
          </div>
        </form>
      ) : null}

      {error ? (
        <p className="pinned-apps__error" role="alert">
          {error}
        </p>
      ) : null}

      {apps.length > 0 ? (
        <div className="pinned-apps__list" role="list" aria-label="Pinned apps">
          {apps.map((app, index) => (
            <PinnedAppRow
              key={app.id}
              app={app}
              index={index}
              total={apps.length}
              currentProjectId={currentProjectId}
              menuOpen={menuAppId === app.id}
              onToggleMenu={() =>
                setMenuAppId((current) => (current === app.id ? null : app.id))
              }
              onCloseMenu={() => setMenuAppId(null)}
            />
          ))}
        </div>
      ) : !addOpen ? (
        <p className="pinned-apps__empty">
          {dropActive
            ? "Drop browser tab to pin as sidebar app"
            : "Pin any web app or drag a browser tab here."}
        </p>
      ) : null}
    </div>
  );
}
