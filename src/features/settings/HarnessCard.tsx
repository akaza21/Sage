import { useEffect, useId, useRef, useState } from "react";
import type { HarnessDefinition } from "../../domain/harness";
import { Check, ChevronRight, Copy } from "../../ui/leanIcons";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { PickerLogo } from "../../ui/PickerLogo";
import { HarnessLoginAction } from "../harness";
import { signInProvider } from "../harness";
import type { HarnessOverride } from "./api/harnessOverrides";
import {
  HARNESS_BADGE_LABEL,
  type HarnessCardStatus,
} from "./harnessCardStatus";
import { useSettingsEscapeLayer } from "./settingsEscapeLayer";

const loadHarnessConfigDrawer = () => import("./HarnessConfigDrawer");
const preloadDrawer = () => void loadHarnessConfigDrawer();

function CopyActionButton({
  text,
  label,
  copiedLabel,
  ariaLabel,
  className,
}: {
  text: string;
  label: string;
  copiedLabel: string;
  ariaLabel: string;
  className: string;
}) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    },
    [],
  );

  async function copy() {
    try {
      await navigator.clipboard?.writeText(text);
      setCopied(true);
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
      timerRef.current = window.setTimeout(() => setCopied(false), 1500);
    } catch {
      // Clipboard write may be denied in headless or restricted contexts.
    }
  }

  return (
    <button
      className={className}
      type="button"
      aria-label={ariaLabel}
      onClick={() => void copy()}
    >
      {copied ? (
        <Check size={13} aria-hidden="true" />
      ) : (
        <Copy size={13} aria-hidden="true" />
      )}
      {copied ? copiedLabel : label}
    </button>
  );
}

/** Provider card: status, inline binary/onboarding metadata, and lazy config drawer. */
export function HarnessCard({
  harness,
  override,
  status,
  note,
  selected,
  disabled,
  onSelect,
  onOverridesChange,
}: {
  harness: HarnessDefinition;
  override?: HarnessOverride;
  status: HarnessCardStatus;
  /** A qualifier on the version, such as an untested release. */
  note: string | null;
  selected: boolean;
  disabled: boolean;
  onSelect: () => void;
  onOverridesChange: (next: HarnessOverride[]) => void;
}) {
  const headingId = useId();
  const [open, setOpen] = useState(false);
  const configureButtonRef = useRef<HTMLButtonElement | null>(null);
  const runnable =
    status.badge === "ready" ||
    status.badge === "available" ||
    status.badge === "signInNeeded";
  const detecting = harness.installState === "detecting";
  const drawerOpen = open && !detecting;
  const closeDrawer = () => {
    setOpen(false);
    configureButtonRef.current?.focus();
  };
  useSettingsEscapeLayer(drawerOpen, closeDrawer);
  const canLoginInline =
    status.badge === "signInNeeded" && Boolean(signInProvider(harness.id));
  const customBinary =
    Boolean(override?.binaryPath) || harness.binarySource === "override";
  const customConfig = Boolean(override?.configDir && harness.configDirEnvVar);
  const displayedPath = harness.resolvedPath ?? override?.binaryPath ?? null;
  const showPathRow = Boolean(displayedPath || customConfig);
  const showSignInRow = Boolean(
    runnable && status.showSignInHint && harness.signIn?.command,
  );
  const showInstallRow = Boolean(
    harness.installState === "notInstalled" && harness.installCommand,
  );
  const { version, update } = harness;

  return (
    <section
      className="agent-settings__card harness-card"
      data-status={status.badge}
      data-selected={selected || undefined}
      aria-labelledby={headingId}
    >
      <div className="agent-settings__row">
        <PickerLogo icon={harness.brand ?? "generic"} />
        <div className="agent-settings__copy harness-card__copy">
          <div className="harness-card__flex">
            <h3 id={headingId}>{harness.name}</h3>
            {version ? (
              <code>{/^\d/.test(version) ? `v${version}` : version}</code>
            ) : null}
            <span className="harness-badge" data-status={status.badge}>
              {HARNESS_BADGE_LABEL[status.badge]}
            </span>
            {update ? (
              <span className="harness-badge" data-update="true">
                Update {update.latestVersion}
              </span>
            ) : null}
          </div>
          {note || status.summary ? (
            <p className="harness-card__summary">
              {note ? `${note}. ` : ""}
              {status.summary}
            </p>
          ) : null}
        </div>
        {!detecting ? (
          <div className="harness-card__flex">
            {canLoginInline ? (
              <HarnessLoginAction harness={harness} />
            ) : runnable ? (
              selected ? (
                <span className="harness-badge">Active</span>
              ) : (
                <button
                  className="button button--compact"
                  type="button"
                  aria-label={`Set active: ${harness.name}`}
                  disabled={disabled}
                  onClick={onSelect}
                >
                  Set active
                </button>
              )
            ) : harness.installState === "notInstalled" &&
              harness.installCommand ? (
              <CopyActionButton
                text={harness.installCommand}
                label="Copy install"
                copiedLabel="Copied"
                ariaLabel={`Copy install command for ${harness.name}`}
                className="button button--compact"
              />
            ) : null}
            <button
              ref={configureButtonRef}
              className="agent-settings__action"
              type="button"
              aria-label={`Configure ${harness.name}`}
              aria-expanded={open}
              onMouseEnter={preloadDrawer}
              onFocus={preloadDrawer}
              onClick={() => setOpen((value) => !value)}
            >
              Configure
              <ChevronRight
                size={14}
                className="harness-card__chevron"
                data-open={open || undefined}
                aria-hidden="true"
              />
            </button>
          </div>
        ) : null}
      </div>

      {!detecting && (showPathRow || showSignInRow || showInstallRow) ? (
        <div className="agent-settings__row harness-card__meta">
          {displayedPath ? (
            <div className="harness-card__flex">
              <code className="harness-card__path" title={displayedPath}>
                {displayedPath}
              </code>
              {customBinary ? (
                <span className="harness-badge">Custom</span>
              ) : null}
              {customConfig && harness.configDirEnvVar ? (
                <span className="harness-badge">{harness.configDirEnvVar}</span>
              ) : null}
              <CopyActionButton
                text={displayedPath}
                label="Copy path"
                copiedLabel="Copied"
                ariaLabel={`Copy ${harness.name} path`}
                className="agent-settings__action"
              />
            </div>
          ) : customConfig && harness.configDirEnvVar ? (
            <div className="harness-card__flex">
              <span className="harness-badge">{harness.configDirEnvVar}</span>
            </div>
          ) : null}

          {runnable && status.showSignInHint && harness.signIn?.command ? (
            <div className="harness-card__flex">
              <span>Sign in</span>
              <code>{harness.signIn.command}</code>
              <CopyActionButton
                text={harness.signIn.command}
                label="Copy"
                copiedLabel="Copied"
                ariaLabel={`Copy ${harness.name} sign-in command`}
                className="agent-settings__action"
              />
            </div>
          ) : null}

          {showInstallRow && harness.installCommand ? (
            <div className="harness-card__flex">
              <code>{harness.installCommand}</code>
              <CopyActionButton
                text={harness.installCommand}
                label="Copy"
                copiedLabel="Copied"
                ariaLabel={`Copy ${harness.name} install command`}
                className="agent-settings__action"
              />
            </div>
          ) : null}
        </div>
      ) : null}

      {drawerOpen ? (
        <LazyModuleBoundary
          label={`${harness.name} configuration`}
          fallback={
            <div className="harness-drawer__loading">
              Loading configuration…
            </div>
          }
          load={loadHarnessConfigDrawer}
          render={(Drawer) => (
            <Drawer
              harness={harness}
              override={override}
              selected={selected}
              available={runnable}
              showSignInHint={status.showSignInHint}
              disabled={disabled}
              onOverridesChange={onOverridesChange}
              onClose={closeDrawer}
            />
          )}
        />
      ) : null}
    </section>
  );
}
