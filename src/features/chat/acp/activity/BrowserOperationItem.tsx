import { type BrowserOperationProjection } from "../../../../domain/browserOperation";

type ActionTriple = readonly [string, string, string];

/** Rust's result for a call refused while the user holds the tab (`browser_operation.rs`). */
const USER_CONTROL_RESULT = "Paused: you took over this tab";

const ON_ORIGIN_VERBS: Partial<
  Record<BrowserOperationProjection["operation"], ActionTriple>
> = {
  snapshotPage: ["Reading page", "Read page", "read page"],
  screenshot: ["Capturing page", "Captured page", "capture page"],
  readConsole: ["Reading console", "Read console", "read console"],
  readNetwork: ["Reading network", "Read network", "read network"],
  waitFor: [
    "Waiting for page condition",
    "Waited for page condition",
    "wait for page condition",
  ],
};

const ACT_VERBS: Record<string, ActionTriple> = {
  "Click element": ["Clicking element", "Clicked element", "click element"],
  "Fill field": ["Typing into field", "Typed into field", "type into field"],
  "Press key": ["Pressing key", "Pressed key", "press key"],
  "Scroll page": ["Scrolling page", "Scrolled page", "scroll page"],
};

function actionWords(operation: BrowserOperationProjection): ActionTriple {
  let host = operation.origin;
  try {
    host = new URL(operation.origin).host;
  } catch {
    // Keep the backend's bounded origin label when no URL is available.
  }
  const suffix = host === "unavailable" ? "" : ` on ${host}`;
  const kind = operation.operation;
  if (kind === "unsupported")
    return [
      "Unsupported browser operation",
      "Unsupported browser operation",
      "perform unsupported browser operation",
    ];
  if (kind === "openTab")
    return [
      `Opening tab for ${host}`,
      `Opened tab for ${host}`,
      `open tab for ${host}`,
    ];
  if (kind === "navigate")
    return [
      `Navigating to ${host}`,
      `Navigated to ${host}`,
      `navigate to ${host}`,
    ];
  const summary = operation.summary;
  const clickLabel = summary.match(/^Click "([^"\r\n]{1,80})"$/u)?.[1];
  const verbs: ActionTriple =
    ON_ORIGIN_VERBS[kind] ??
    ACT_VERBS[summary] ??
    (clickLabel
      ? [
          `Clicking "${clickLabel}"`,
          `Clicked "${clickLabel}"`,
          `click "${clickLabel}"`,
        ]
      : summary.startsWith("Fill field")
        ? ACT_VERBS["Fill field"]!
        : ["Using page", "Used page", "use page"]);
  return suffix
    ? [verbs[0] + suffix, verbs[1] + suffix, verbs[2] + suffix]
    : verbs;
}

export function BrowserOperationItem({
  operation,
}: {
  operation: BrowserOperationProjection;
}) {
  const [ongoing, completed, imperative] = actionWords(operation);
  const { phase } = operation;
  const paused =
    phase === "denied" && operation.resultSummary === USER_CONTROL_RESULT;
  const title =
    phase === "started"
      ? `${ongoing}…`
      : phase === "completed"
        ? completed
        : paused
          ? `Paused: ${imperative}`
          : phase === "denied"
            ? `Blocked: ${imperative}`
            : phase === "failed"
              ? `Couldn't ${imperative}`
              : `${imperative[0].toUpperCase()}${imperative.slice(1)} — result unknown`;
  const status =
    phase === "outcomeUnknown"
      ? "Outcome unknown"
      : paused
        ? "Paused"
        : phase === "denied"
          ? "Denied"
          : phase === "started"
            ? "In progress"
            : phase === "failed"
              ? "Failed"
              : "Completed";
  const isFill =
    operation.operation === "act" && operation.summary.startsWith("Fill field");
  const isScreenshot = operation.operation === "screenshot";
  const detailSummary = isFill
    ? "Fill field"
    : isScreenshot
      ? "Capture screenshot"
      : operation.operation === "navigate"
        ? "Navigate to origin"
        : operation.summary;
  const resultSummary = isScreenshot
    ? /^Screenshot captured \(\d{1,4}×\d{1,4}\)$/.test(
        operation.resultSummary ?? "",
      )
      ? operation.resultSummary
      : status
    : isFill
      ? operation.resultSummary === "Action not applied" ||
        operation.resultSummary === "Action applied"
        ? operation.resultSummary
        : status
      : operation.resultSummary;
  return (
    <article
      className="acp-activity acp-browser-operation-item"
      role="group"
      aria-label={`${title} · ${status}`}
      data-activity-kind="browser"
      data-activity-state={phase}
    >
      <details className="acp-browser-operation acp-details">
        <summary>
          <strong>{title}</strong>
          {phase === "completed" ? null : (
            <span
              className="acp-state"
              role="status"
              aria-label={
                phase === "outcomeUnknown" ? "Warning: Outcome unknown" : status
              }
              aria-live="off"
            >
              {status}
            </span>
          )}
        </summary>
        <div className="acp-browser-operation__detail">
          <p>Tab {operation.tabId}</p>
          <p>Origin {operation.origin}</p>
          <p>{detailSummary}</p>
          {resultSummary ? <p>{resultSummary}</p> : null}
        </div>
      </details>
    </article>
  );
}
