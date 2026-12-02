import { useId, useRef, useState } from "react";
import { Ellipsis } from "../ui/leanIcons";
import { MenuPopover } from "../ui/MenuPopover";

import { usePinnedAppsStore } from "../app/pinnedAppsStore";
import { BrowserFavicon } from "../features/browser/browserFavicon";
import type {
  PinnedAppAccess,
  PinnedAppScope,
  PinnedAppView,
} from "../ports/nativePinnedAppsPort";

function accessShortLabel(access: PinnedAppAccess): string {
  switch (access) {
    case "readOnly":
      return "Read";
    case "interactive":
      return "Auto";
    case "off":
      return "UI";
  }
}

export function PinnedAppRow({
  app,
  index,
  total,
  currentProjectId,
  menuOpen,
  onToggleMenu,
  onCloseMenu,
}: {
  app: PinnedAppView;
  index: number;
  total: number;
  currentProjectId: string | null;
  menuOpen: boolean;
  onToggleMenu: () => void;
  onCloseMenu: () => void;
}) {
  const open = usePinnedAppsStore((s) => s.open);
  const update = usePinnedAppsStore((s) => s.update);
  const unpin = usePinnedAppsStore((s) => s.unpin);
  const reorder = usePinnedAppsStore((s) => s.reorder);
  const apps = usePinnedAppsStore((s) => s.apps);
  const [renaming, setRenaming] = useState(false);
  const [draftTitle, setDraftTitle] = useState(app.title);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();

  const dotClass = app.agentActive
    ? "pinned-app-row__dot--agent"
    : app.lifecycleState === "active"
      ? "pinned-app-row__dot--active"
      : app.lifecycleState === "sleeping"
        ? "pinned-app-row__dot--sleeping"
        : "pinned-app-row__dot--cold";

  const statusTitle = app.agentActive
    ? "Agent reading"
    : app.lifecycleState === "active"
      ? "Active"
      : app.lifecycleState === "sleeping"
        ? "Sleeping"
        : "Cold (0 MiB)";

  const monogram =
    app.iconValue && app.iconKind === "monogram"
      ? app.iconValue
      : app.title.slice(0, 1).toUpperCase();

  const move = (delta: -1 | 1) => {
    const target = index + delta;
    if (target < 0 || target >= total) return;
    const ids = apps.map((item) => item.id);
    const [moved] = ids.splice(index, 1);
    ids.splice(target, 0, moved);
    void reorder(ids, currentProjectId);
    onCloseMenu();
  };

  if (renaming) {
    return (
      <form
        className="pinned-apps-popover"
        onSubmit={(event) => {
          event.preventDefault();
          void update(
            { appId: app.id, title: draftTitle.trim() || app.title },
            currentProjectId,
          ).then(() => setRenaming(false));
        }}
      >
        <label className="pinned-apps-popover__field">
          <span>App name</span>
          <input
            type="text"
            maxLength={128}
            value={draftTitle}
            onChange={(event) => setDraftTitle(event.target.value)}
            autoFocus
          />
        </label>
        <div className="pinned-apps-popover__actions">
          <button
            type="button"
            className="pinned-apps-popover__btn"
            onClick={() => setRenaming(false)}
          >
            Cancel
          </button>
          <button
            type="submit"
            className="pinned-apps-popover__btn pinned-apps-popover__btn--primary"
          >
            Save
          </button>
        </div>
      </form>
    );
  }

  return (
    <div
      className="pinned-app-row"
      onContextMenu={(event) => {
        event.preventDefault();
        onToggleMenu();
      }}
    >
      <button
        type="button"
        className="pinned-app-row__open"
        aria-label={`Open ${app.title}`}
        title={`${app.title} (${app.allowedOrigin}) — ${statusTitle}`}
        onClick={() => void open(app.id)}
      >
        <span className="pinned-app-row__icon" aria-hidden="true">
          {app.iconKind === "favicon" ? (
            <BrowserFavicon
              value={app.iconValue}
              className="pinned-app-row__favicon"
              fallback={<span>{monogram}</span>}
            />
          ) : (
            <span>{monogram}</span>
          )}
          <span className={`pinned-app-row__dot ${dotClass}`} />
        </span>
        <span className="pinned-app-row__title">{app.title}</span>
        <span className="pinned-app-row__badge">
          {accessShortLabel(app.agentAccess)}
        </span>
      </button>
      <button
        ref={triggerRef}
        type="button"
        className="pinned-app-row__menu-trigger"
        aria-label={`Manage ${app.title}`}
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        aria-controls={menuId}
        onClick={onToggleMenu}
      >
        <Ellipsis size={14} aria-hidden="true" />
      </button>
      <MenuPopover
        id={menuId}
        open={menuOpen}
        triggerRef={triggerRef}
        ariaLabel={`${app.title} actions`}
        onDismiss={onCloseMenu}
      >
        <button
          type="button"
          className="menu-item pinned-app-menu__item"
          role="menuitem"
          onClick={() => {
            onCloseMenu();
            void open(app.id);
          }}
        >
          <span>Open</span>
        </button>
        <button
          type="button"
          className="menu-item pinned-app-menu__item"
          role="menuitem"
          onClick={() => {
            onCloseMenu();
            setDraftTitle(app.title);
            setRenaming(true);
          }}
        >
          <span>Rename</span>
        </button>
        <button
          type="button"
          className="menu-item pinned-app-menu__item"
          role="menuitem"
          onClick={() => {
            onCloseMenu();
            const nextAccess: PinnedAppAccess =
              app.agentAccess === "readOnly"
                ? "interactive"
                : app.agentAccess === "interactive"
                  ? "off"
                  : "readOnly";
            void update(
              { appId: app.id, agentAccess: nextAccess },
              currentProjectId,
            );
          }}
        >
          <span>Agent access</span>
          <span>{accessShortLabel(app.agentAccess)}</span>
        </button>
        {currentProjectId ? (
          <button
            type="button"
            className="menu-item pinned-app-menu__item"
            role="menuitem"
            onClick={() => {
              onCloseMenu();
              const nextScope: PinnedAppScope =
                app.scope === "global" ? "project" : "global";
              void update(
                {
                  appId: app.id,
                  scope: nextScope,
                  projectId: nextScope === "project" ? currentProjectId : null,
                },
                currentProjectId,
              );
            }}
          >
            <span>Scope</span>
            <span>{app.scope === "global" ? "Global" : "Project"}</span>
          </button>
        ) : null}
        <button
          type="button"
          className="menu-item pinned-app-menu__item"
          role="menuitem"
          onClick={() => {
            onCloseMenu();
            void update(
              { appId: app.id, keepAlive: !app.keepAlive },
              currentProjectId,
            );
          }}
        >
          <span>Keep alive</span>
          <span>{app.keepAlive ? "On" : "Off"}</span>
        </button>
        {index > 0 ? (
          <button
            type="button"
            className="menu-item pinned-app-menu__item"
            role="menuitem"
            onClick={() => move(-1)}
          >
            <span>Move up</span>
          </button>
        ) : null}
        {index < total - 1 ? (
          <button
            type="button"
            className="menu-item pinned-app-menu__item"
            role="menuitem"
            onClick={() => move(1)}
          >
            <span>Move down</span>
          </button>
        ) : null}
        <button
          type="button"
          className="menu-item pinned-app-menu__item pinned-app-menu__danger"
          role="menuitem"
          onClick={() => {
            onCloseMenu();
            void unpin(app.id, currentProjectId);
          }}
        >
          <span>Unpin</span>
        </button>
      </MenuPopover>
    </div>
  );
}
