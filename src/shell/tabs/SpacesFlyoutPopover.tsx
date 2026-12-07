import { useEffect, useState, type CSSProperties, type RefObject } from "react";
import { Globe, Plus } from "../../ui/leanIcons";
import { PinOff } from "../../ui/leanIconNodesLazy";
import { MenuPopover } from "../../ui/MenuPopover";
import { usePinnedAppsStore } from "../../features/browser/state/pinnedAppsStore";
import { BrowserFavicon } from "../../ui/browserFavicon";
import type {
  PinnedAppScope,
  PinnedAppView,
} from "../../ports/nativePinnedAppsPort";
import { hostnameForSpaceUrl } from "./spacesDrag";
import "../navigation/pinned-apps.css";

function normalizeUrlInput(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  return `https://${trimmed}`;
}

function monogramFor(app: PinnedAppView): string {
  if (app.iconKind === "monogram" && app.iconValue) return app.iconValue;
  return app.title.trim().slice(0, 1).toUpperCase() || "S";
}

function positionBesideRail(
  trigger: HTMLElement | null,
  popover: HTMLElement,
): CSSProperties {
  const anchor = trigger?.getBoundingClientRect();
  const rect = popover.getBoundingClientRect();
  const gutter = 8;
  const width = rect.width || 288;
  const height = rect.height || 240;
  const left = anchor
    ? Math.min(window.innerWidth - width - gutter, anchor.right + 8)
    : 56;
  const rawTop = anchor ? anchor.top - 8 : 64;
  const top = Math.max(
    gutter,
    Math.min(window.innerHeight - height - gutter, rawTop),
  );
  return {
    left: Math.max(gutter, Math.round(left)),
    top: Math.round(top),
    maxHeight: Math.max(160, window.innerHeight - gutter * 2),
    visibility: "visible",
  };
}

export function SpacesFlyoutPopover({
  open,
  triggerRef,
  currentProjectId,
  activeSpaceId,
  onClose,
}: {
  open: boolean;
  triggerRef: RefObject<HTMLElement | null>;
  currentProjectId: string | null;
  activeSpaceId: string | null;
  onClose: () => void;
}) {
  const apps = usePinnedAppsStore((s) => s.apps);
  const error = usePinnedAppsStore((s) => s.error);
  const pin = usePinnedAppsStore((s) => s.pin);
  const update = usePinnedAppsStore((s) => s.update);
  const unpin = usePinnedAppsStore((s) => s.unpin);
  const openApp = usePinnedAppsStore((s) => s.open);
  const clearError = usePinnedAppsStore((s) => s.clearError);
  const [addOpen, setAddOpen] = useState(false);
  const [urlInput, setUrlInput] = useState("");
  const [titleInput, setTitleInput] = useState("");
  const [scopeInput, setScopeInput] = useState<PinnedAppScope>("global");

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
      triggerRef.current?.focus();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open, onClose, triggerRef]);

  const submitAdd = async () => {
    const normalized = normalizeUrlInput(urlInput);
    if (!normalized) return;
    clearError();
    const effectiveScope: PinnedAppScope =
      scopeInput === "project" && currentProjectId ? "project" : "global";
    const created = await pin(
      {
        url: normalized,
        title: titleInput.trim() || undefined,
        scope: effectiveScope,
        projectId:
          effectiveScope === "project"
            ? (currentProjectId ?? undefined)
            : undefined,
      },
      currentProjectId,
    );
    if (created) {
      setUrlInput("");
      setTitleInput("");
      setScopeInput("global");
      setAddOpen(false);
      onClose();
      void openApp(created.id);
    }
  };

  if (!open) return null;

  return (
    <MenuPopover
      open
      id="rail-spaces-popover"
      role="dialog"
      focusStrategy="none"
      ariaLabel="Spaces"
      className="rail-popover sp-pop"
      triggerRef={triggerRef}
      positionAt={(popover) => positionBesideRail(triggerRef.current, popover)}
      onDismiss={onClose}
    >
      <div className="sp-fly">
        <div className="sp-hd">
          <strong className="sp-ttl">Spaces</strong>
          {!addOpen ? (
            <button
              type="button"
              className="sp-b"
              onClick={() => {
                clearError();
                setAddOpen(true);
              }}
            >
              <Plus size={12} aria-hidden="true" />
              <span>Add URL</span>
            </button>
          ) : null}
        </div>

        {addOpen ? (
          <form
            className="sp-form"
            onSubmit={(event) => {
              event.preventDefault();
              void submitAdd();
            }}
          >
            <input
              type="text"
              aria-label="Space URL"
              placeholder="https://github.com"
              value={urlInput}
              onChange={(event) => setUrlInput(event.target.value)}
              autoFocus
            />
            <div className="sp-frow">
              <input
                type="text"
                aria-label="Space title"
                placeholder="Title (optional)"
                maxLength={128}
                value={titleInput}
                onChange={(event) => setTitleInput(event.target.value)}
              />
              <select
                aria-label="Space scope"
                value={scopeInput}
                onChange={(event) =>
                  setScopeInput(event.target.value as PinnedAppScope)
                }
              >
                <option value="global">Global</option>
                {currentProjectId ? (
                  <option value="project">This project only</option>
                ) : null}
              </select>
            </div>
            <div className="sp-fbtns">
              <button
                type="button"
                className="sp-b"
                onClick={() => setAddOpen(false)}
              >
                Cancel
              </button>
              <button
                type="submit"
                className="sp-b sp-b--pri"
                disabled={!urlInput.trim()}
              >
                Add
              </button>
            </div>
          </form>
        ) : null}

        {error ? (
          <p className="sp-err" role="alert">
            {error}
          </p>
        ) : null}

        {apps.length > 0 ? (
          <div className="sp-list" role="list" aria-label="Pinned Spaces">
            {apps.map((app) => {
              const host = hostnameForSpaceUrl(app.url, app.allowedOrigin);
              const active = app.id === activeSpaceId;
              const nextScope: PinnedAppScope =
                app.scope === "global" ? "project" : "global";
              return (
                <div
                  key={app.id}
                  role="listitem"
                  className={`sp-row${active ? " sp-row--active" : ""}`}
                >
                  <button
                    type="button"
                    className="sp-open"
                    aria-label={`Open ${app.title}`}
                    onClick={() => {
                      onClose();
                      void openApp(app.id);
                    }}
                  >
                    <span className="sp-ico" aria-hidden="true">
                      {app.iconKind === "favicon" ? (
                        <BrowserFavicon
                          value={app.iconValue}
                          className="sp-fav"
                          fallback={<span>{monogramFor(app)}</span>}
                        />
                      ) : (
                        <span>{monogramFor(app)}</span>
                      )}
                    </span>
                    <span className="sp-meta">
                      <span className="sp-top">
                        <span className="sp-name">{app.title}</span>
                        <span className="sp-bdg" data-scope={app.scope}>
                          {app.scope === "global" ? "Global" : "Project"}
                        </span>
                      </span>
                      <span className="sp-host">{host}</span>
                    </span>
                  </button>
                  <div className="sp-acts">
                    {currentProjectId ? (
                      <button
                        type="button"
                        className="sp-ib"
                        aria-label={
                          app.scope === "global"
                            ? `Switch ${app.title} to this project only`
                            : `Switch ${app.title} to Global`
                        }
                        data-tooltip={
                          app.scope === "global"
                            ? "Pin to this project only"
                            : "Move to Global"
                        }
                        onClick={() =>
                          void update(
                            {
                              appId: app.id,
                              scope: nextScope,
                              projectId:
                                nextScope === "project"
                                  ? currentProjectId
                                  : null,
                            },
                            currentProjectId,
                          )
                        }
                      >
                        <Globe size={13} aria-hidden="true" />
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="sp-ib sp-ib--del"
                      aria-label={`Unpin ${app.title} from Spaces`}
                      data-tooltip="Unpin from Spaces"
                      onClick={() => void unpin(app.id, currentProjectId)}
                    >
                      <PinOff size={13} aria-hidden="true" />
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        ) : !addOpen ? (
          <p className="sp-empty">
            No pinned Spaces yet — hover, right-click, or drag any browser tab
            here.
          </p>
        ) : null}
      </div>
    </MenuPopover>
  );
}
