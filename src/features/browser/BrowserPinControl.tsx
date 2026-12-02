import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Pin } from "../../ui/leanIconNodesLazy";
import { usePinnedAppsStore } from "../../app/pinnedAppsStore";
import { useWorkbenchStore } from "../../app/store";
import { useNativePageLayer } from "../../ui/nativePageLayers";
import type {
  PinnedAppAccess,
  PinnedAppScope,
} from "../../ports/nativePinnedAppsPort";
import "../../workbench/pinned-apps.css";

export default function BrowserPinControl({
  tabId,
  projectId = null,
  url = null,
  title = null,
  disabled = !url,
}: {
  tabId: string;
  projectId?: string | null;
  url?: string | null;
  title?: string | null;
  disabled?: boolean;
}) {
  const apps = usePinnedAppsStore((s) => s.apps);
  const refresh = usePinnedAppsStore((s) => s.refresh);
  const pin = usePinnedAppsStore((s) => s.pin);
  const update = usePinnedAppsStore((s) => s.update);
  const unpin = usePinnedAppsStore((s) => s.unpin);
  const workbenchProjectId = useWorkbenchStore((s) => s.project?.id ?? null);
  const effectiveProjectId = projectId ?? workbenchProjectId;
  const [open, setOpen] = useState(false);
  const [coords, setCoords] = useState<{ top: number; right: number }>({
    top: 44,
    right: 12,
  });
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);

  const existing = apps.find((app) => app.boundTabId === tabId) ?? null;
  const [draftTitle, setDraftTitle] = useState("");
  const [scope, setScope] = useState<PinnedAppScope>("global");
  const [access, setAccess] = useState<PinnedAppAccess>("readOnly");
  const [keepAlive, setKeepAlive] = useState(false);

  useNativePageLayer(popoverRef, { open });
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (
        target instanceof Node &&
        (popoverRef.current?.contains(target) ||
          triggerRef.current?.contains(target))
      ) {
        return;
      }
      setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      triggerRef.current?.focus();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  useLayoutEffect(() => {
    if (!open || !triggerRef.current) return;
    const rect = triggerRef.current.getBoundingClientRect();
    setCoords({
      top: Math.max(8, Math.round(rect.bottom + 4)),
      right: Math.max(8, Math.round(window.innerWidth - rect.right)),
    });
  }, [open]);

  useEffect(() => {
    void refresh(effectiveProjectId);
  }, [effectiveProjectId, refresh]);

  const toggleOpen = () => {
    if (!open) {
      if (existing) {
        setDraftTitle(existing.title);
        setScope(existing.scope);
        setAccess(existing.agentAccess);
        setKeepAlive(existing.keepAlive);
      } else {
        let fallback = title?.trim() ?? "";
        if (!fallback && url) {
          try {
            fallback = new URL(url).hostname;
          } catch {
            fallback = "App";
          }
        }
        setDraftTitle(fallback);
        setScope("global");
        setAccess("readOnly");
        setKeepAlive(false);
      }
    }
    setOpen((value) => !value);
  };

  const handleSave = async () => {
    if (existing) {
      await update(
        {
          appId: existing.id,
          title: draftTitle.trim() || existing.title,
          scope,
          projectId: scope === "project" ? effectiveProjectId : null,
          agentAccess: access,
          keepAlive,
        },
        effectiveProjectId,
      );
    } else if (url) {
      await pin(
        {
          tabId,
          url,
          title: draftTitle.trim() || undefined,
          scope,
          projectId:
            scope === "project" ? (effectiveProjectId ?? undefined) : undefined,
          agentAccess: access,
          keepAlive,
        },
        effectiveProjectId,
      );
    }
    setOpen(false);
  };

  return (
    <div className="browser-pin-control">
      <button
        ref={triggerRef}
        type="button"
        className={`browser-pin-control__trigger${existing ? " browser-pin-control__trigger--pinned" : ""}`}
        aria-label={existing ? "Pinned to sidebar" : "Pin to sidebar"}
        aria-expanded={open}
        title={
          existing
            ? `Pinned as "${existing.title}" (${existing.agentAccess})`
            : "Pin this web app to the left sidebar"
        }
        disabled={disabled && !existing}
        onClick={toggleOpen}
      >
        <Pin size={15} aria-hidden="true" />
      </button>
      {open
        ? createPortal(
            <div
              ref={popoverRef}
              className="pinned-apps-popover browser-pin-control__popover"
              style={{ top: coords.top, right: coords.right }}
              role="dialog"
              aria-label="Pin web app to sidebar"
            >
              <form
                onSubmit={(event) => {
                  event.preventDefault();
                  void handleSave();
                }}
              >
                <label className="pinned-apps-popover__field">
                  <span>Sidebar name</span>
                  <input
                    type="text"
                    maxLength={128}
                    value={draftTitle}
                    onChange={(event) => setDraftTitle(event.target.value)}
                    autoFocus
                  />
                </label>
                <label className="pinned-apps-popover__field">
                  <span>Scope</span>
                  <select
                    value={scope}
                    onChange={(event) =>
                      setScope(event.target.value as PinnedAppScope)
                    }
                  >
                    <option value="global">Global (all projects)</option>
                    {effectiveProjectId ? (
                      <option value="project">This project only</option>
                    ) : null}
                  </select>
                </label>
                <label className="pinned-apps-popover__field">
                  <span>Agent access</span>
                  <select
                    value={access}
                    onChange={(event) =>
                      setAccess(event.target.value as PinnedAppAccess)
                    }
                  >
                    <option value="readOnly">Read-only (recommended)</option>
                    <option value="interactive">
                      Interactive (forms & clicks)
                    </option>
                    <option value="off">UI only (hidden from agents)</option>
                  </select>
                </label>
                <label className="pinned-apps-popover__checkbox">
                  <input
                    type="checkbox"
                    checked={keepAlive}
                    onChange={(event) => setKeepAlive(event.target.checked)}
                  />
                  <span>Keep alive in memory (max 2 apps)</span>
                </label>
                <div className="pinned-apps-popover__actions">
                  {existing ? (
                    <button
                      type="button"
                      className="pinned-apps-popover__btn pinned-apps-popover__btn--danger"
                      onClick={() => {
                        void unpin(existing.id, effectiveProjectId).then(() =>
                          setOpen(false),
                        );
                      }}
                    >
                      Unpin
                    </button>
                  ) : null}
                  <button
                    type="button"
                    className="pinned-apps-popover__btn"
                    onClick={() => setOpen(false)}
                  >
                    Cancel
                  </button>
                  <button
                    type="submit"
                    className="pinned-apps-popover__btn pinned-apps-popover__btn--primary"
                  >
                    {existing ? "Update" : "Pin"}
                  </button>
                </div>
              </form>
            </div>,
            document.body,
          )
        : null}
    </div>
  );
}
