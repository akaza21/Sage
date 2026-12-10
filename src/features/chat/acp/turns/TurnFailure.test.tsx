import {
  fireEvent,
  render,
  screen,
  within,
  waitFor,
} from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { page } from "../acpProjection.fixture";
import { TurnFailure } from "./TurnFailure";
import { AcpAnnouncementRegions } from "../projection/AcpAnnouncementRegions";
import { TurnHeader } from "./TurnHeader";
import { useWorkbenchStore } from "../../../../app/store";
import { harness } from "../../../../test/__tests__/factories";

describe("TurnFailure", () => {
  it("discloses the current failure diagnostics and unmounts them when closed", async () => {
    const turn = page("failed", {
      kind: "timeout",
      message: "The request timed out.",
    }).turns[0];
    turn.items = [
      {
        kind: "error",
        payload: {
          code: "requestTimeout",
          message: "The connection closed after 30 seconds.",
          recoverable: true,
        },
      } as never,
    ];
    const { container, rerender } = render(<TurnFailure turn={turn} />);
    expect(container.querySelector("pre")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    await waitFor(() => {
      expect(container.querySelector("pre")).toHaveTextContent(
        '"code": "requestTimeout"',
      );
    });
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(container.querySelector("pre")).toBeNull();
    rerender(
      <TurnFailure
        turn={{
          ...turn,
          terminalReason: {
            kind: "timeout",
            message: "The request timed out after reconnecting.",
          },
        }}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    await waitFor(() => {
      expect(container.querySelector("pre")).toHaveTextContent(
        '"message": "The request timed out after reconnecting."',
      );
    });
  });

  it("announces a newly failed turn through the gate once while keeping later copy revisions quiet", async () => {
    const view = (projection: ReturnType<typeof page>) => (
      <>
        <AcpAnnouncementRegions page={projection} />
        <TurnFailure turn={projection.turns[0]} />
      </>
    );
    const running = page("running");
    const { rerender, container } = render(view(running));
    const region = container.querySelector(
      '[data-acp-announcement="assertive"]',
    );
    expect(region).toBeEmptyDOMElement();
    const failed = page("failed", {
      kind: "timeout",
      message: "The request timed out.",
    });
    failed.projectionRevision = "13" as never;
    rerender(view(failed));
    await waitFor(() =>
      expect(region).toHaveTextContent("The request timed out."),
    );
    const updated = page("failed", {
      kind: "timeout",
      message: "The request timed out after reconnecting.",
    });
    updated.projectionRevision = "14" as never;
    rerender(view(updated));
    expect(
      screen.getByText("The request timed out after reconnecting."),
    ).toBeVisible();
    expect(region).toHaveTextContent("The request timed out.");
    expect(screen.queryByRole("alert")).toBeNull();
  });
  it("shows manual login instructions when the failed turn has no sign-in checker or remediation", async () => {
    const initial = useWorkbenchStore.getState();
    useWorkbenchStore.setState({
      harnesses: [
        harness({
          id: "opencode",
          name: "OpenCode",
          bindingId: "fixture-binding",
          description: "",
          signIn: {
            command: "opencode auth login",
            hint: "Choose a provider to sign in.",
          },
        }),
      ],
    });
    try {
      const failed = page("failed", { kind: "authRequired" });
      failed.sessions[0].bindingId = "fixture-binding" as never;
      render(<TurnFailure turn={failed.turns[0]} page={failed} />);
      const failure = screen.getByRole("group", { name: "Turn failed" });
      expect(
        within(failure).queryByText(/requires sign-in before it can continue/),
      ).toBeNull();
      fireEvent.click(within(failure).getByRole("button", { name: "Details" }));
      expect(
        await within(failure).findByText(
          "OpenCode requires sign-in before it can continue. Run opencode auth login. Choose a provider to sign in. Then try again.",
        ),
      ).toBeVisible();
    } finally {
      useWorkbenchStore.setState(initial, true);
    }
  });

  it("offers sign-in inside the failed turn for its originating harness", async () => {
    const initial = useWorkbenchStore.getState();
    useWorkbenchStore.setState({
      harnesses: [
        harness({
          id: "fixture",
          name: "Team agent",
          bindingId: "fixture-binding",
          description: "",
          signIn: { command: "", hint: "", statusCheck: "claudeCli" },
        }),
      ],
    });
    try {
      const failed = page("failed", { kind: "authRequired" });
      failed.sessions[0].bindingId = "fixture-binding" as never;
      render(<TurnFailure turn={failed.turns[0]} page={failed} />);
      const failure = screen.getByRole("group", { name: "Turn failed" });
      expect(
        within(failure).queryByRole("button", {
          name: "Sign in to Team agent",
        }),
      ).toBeNull();
      expect(within(failure).getAllByText("Not signed in")).toHaveLength(1);
      fireEvent.click(within(failure).getByRole("button", { name: "Details" }));
      expect(within(failure).getByText("Not signed in")).toBeVisible();
      expect(
        await within(failure).findByRole("button", {
          name: "Sign in to Team agent",
        }),
      ).toBeEnabled();
    } finally {
      useWorkbenchStore.setState(initial, true);
    }
  });
  it("does not substitute an earlier error for a later failure without details", () => {
    const turn = page("failed", { kind: "other" }).turns[0];
    turn.items = [
      {
        kind: "error",
        payload: {
          code: "earlier",
          message: "An earlier error",
          recoverable: false,
        },
      } as never,
      {
        kind: "error",
        payload: { code: "latest", message: " ", recoverable: false },
      } as never,
    ];
    render(<TurnFailure turn={turn} />);
    expect(
      screen.getByRole("group", { name: "Turn failed" }),
    ).toHaveTextContent("The harness gave no error details.");
    expect(screen.queryByText("An earlier error")).toBeNull();
  });

  it.each([
    ["authRequired", "Not signed in"],
    ["harnessExited", "Harness exited"],
    ["protocolError", "Protocol error"],
    ["refusedVersion", "Version refused"],
    ["timeout", "Timed out"],
    ["other", "The harness gave no error details."],
    ["cancelledByUser", "Cancelled by you"],
  ] as const)(
    "states a message-free %s failure cause only once in the turn",
    (kind, label) => {
      const turn = page("failed", { kind }).turns[0];
      render(
        <>
          <TurnHeader turn={turn} />
          <TurnFailure turn={turn} />
        </>,
      );
      expect(screen.getAllByText(label)).toHaveLength(1);
      expect(screen.queryByText("Turn failed")).toBeNull();
      expect(screen.queryByText("Turn failure")).toBeNull();
      expect(document.querySelector("code")).toBeNull();
      expect(
        within(screen.getByRole("group", { name: "Turn failed" })).getByText(
          label,
        ),
      ).toBeVisible();
    },
  );

  it("shows the failure message, remediation and existing retry action", () => {
    const onRetry = vi.fn();
    render(
      <TurnFailure
        turn={
          page("failed", {
            kind: "authRequired",
            message: "Authentication required",
            remediation: "Sign in to continue",
          }).turns[0]
        }
        onRetry={onRetry}
      />,
    );
    const failure = screen.getByRole("group", { name: "Turn failed" });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(failure).toHaveAccessibleName("Turn failed");
    expect(within(failure).getByText("Authentication required")).toBeVisible();
    expect(within(failure).getByText("Sign in to continue")).toBeVisible();
    fireEvent.click(within(failure).getByRole("button", { name: "Retry" }));
    expect(onRetry).toHaveBeenCalledOnce();
  });

  it("states explicitly when the harness supplied no failure detail", () => {
    render(<TurnFailure turn={page("failed").turns[0]} latest={false} />);
    expect(screen.queryByText("Turn failed")).toBeNull();
    expect(
      screen.getByText("The harness gave no error details."),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "Dismiss" })).toBeVisible();
  });

  it.each([
    ["authRequired", "Not signed in"],
    ["harnessExited", "Harness exited"],
    ["protocolError", "Protocol error"],
    ["refusedVersion", "Version refused"],
    ["timeout", "Timed out"],
    ["other", "The harness gave no error details."],
    ["cancelledByUser", "Cancelled by you"],
  ] as const)(
    "uses the %s reason as the cause when no text was supplied",
    (kind, label) => {
      render(<TurnFailure turn={page("failed", { kind }).turns[0]} />);
      expect(
        within(screen.getByRole("group", { name: "Turn failed" })).getByText(
          label,
        ),
      ).toBeVisible();
    },
  );

  it.each([
    ["terminal message", "Terminal cause", true],
    ["latest error", "Latest error", false],
  ] as const)(
    "uses the %s before historical error items",
    (_source, expected, hasMessage) => {
      const turn = page("failed", {
        kind: "timeout",
        ...(hasMessage ? { message: "Terminal cause" } : {}),
      }).turns[0];
      turn.items = [
        ...turn.items,
        {
          id: "old-error",
          kind: "error",
          payload: {
            code: "old",
            message: "Earlier error",
            recoverable: false,
          },
        } as never,
        {
          id: "last-error",
          kind: "error",
          lifecycle: "failed",
          payload: {
            code: "latest",
            message: "Latest error",
            recoverable: false,
          },
        } as never,
      ];
      render(<TurnFailure turn={turn} />);
      const failure = screen.getByRole("group", { name: "Turn failed" });
      expect(within(failure).getByText(expected)).toBeVisible();
      expect(failure).not.toHaveTextContent("Earlier error");
      expect(failure).not.toHaveTextContent("Timed out");
      if (hasMessage) expect(failure).not.toHaveTextContent("Latest error");
    },
  );

  it.each([
    [false, "failed"],
    [true, "failed"],
    [false, "completed"],
    [true, "completed"],
  ] as const)(
    "skips an attempt kind with teardown=%s and lifecycle=%s",
    (hasTeardownError, lifecycle) => {
      const turn = page("failed", { kind: "authRequired" }).turns[0];
      turn.items = [
        ...(hasTeardownError
          ? [
              {
                id: "teardown-error",
                kind: "error",
                lifecycle: "failed",
                payload: {
                  code: "auth",
                  message: "Harness authentication failed",
                  recoverable: false,
                },
              } as never,
            ]
          : []),
        {
          id: "retry-error",
          kind: "error",
          lifecycle,
          payload: {
            kind: "attempt",
            code: "Renamed attempt label",
            message: "Earlier retry attempt failed",
            recoverable: false,
          },
        } as never,
      ];
      render(<TurnFailure turn={turn} />);
      const failure = screen.getByRole("group", { name: "Turn failed" });
      expect(
        within(failure).getByText(
          hasTeardownError ? "Harness authentication failed" : "Not signed in",
        ),
      ).toBeVisible();
      expect(failure).not.toHaveTextContent("Earlier retry attempt failed");
    },
  );

  it("never shows a notice as the failure of a harness that exited", () => {
    const turn = page("failed", { kind: "harnessExited" }).turns[0];
    turn.items = [
      {
        id: "browser-notice",
        kind: "error",
        lifecycle: "failed",
        payload: {
          kind: "notice",
          code: "browserMcpUnavailable",
          message: "Browser tools are unavailable for this Codex version.",
          recoverable: false,
        },
      } as never,
    ];
    render(<TurnFailure turn={turn} />);
    const failure = screen.getByRole("group", { name: "Turn failed" });
    expect(within(failure).getByText("Harness exited")).toBeVisible();
    expect(failure).not.toHaveTextContent("Browser tools are unavailable");
  });

  it("does not exclude a display label without an attempt kind", () => {
    const turn = page("failed", { kind: "other" }).turns[0];
    turn.items = [
      {
        kind: "error",
        lifecycle: "failed",
        payload: {
          code: "Attempt failed",
          message: "Harness teardown failed",
          recoverable: false,
        },
      } as never,
    ];
    render(<TurnFailure turn={turn} />);
    expect(screen.getByText("Harness teardown failed")).toBeVisible();
  });

  it("shows no failure box for a completed turn", () => {
    render(<TurnFailure turn={page("completed").turns[0]} onRetry={vi.fn()} />);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByRole("group", { name: "Turn failed" })).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("uses the latest error item for a legacy turn without a terminal reason", () => {
    const turn = page("failed").turns[0];
    turn.items = [
      { kind: "error", payload: { message: "Earlier error" } } as never,
      { kind: "error", payload: { message: "Latest error" } } as never,
    ];
    render(<TurnFailure turn={turn} />);
    const failure = screen.getByRole("group", { name: "Turn failed" });
    expect(within(failure).getByText("Latest error")).toBeVisible();
    expect(failure).not.toHaveTextContent("Earlier error");
  });

  it("treats whitespace-only terminal and error messages as missing failure detail", () => {
    const turn = page("failed", { kind: "other", message: " \n\t " }).turns[0];
    turn.items = [{ kind: "error", payload: { message: "  " } } as never];
    render(<TurnFailure turn={turn} />);
    expect(
      screen.getByText("The harness gave no error details."),
    ).toBeVisible();
  });

  it("unwraps stray raw JSON provider errors and offers Switch model action when applicable", () => {
    const projection = page("failed", {
      kind: "other",
      message:
        '401 {"type":"error","error":{"type":"authentication_error","message":"Invalid API key provided"}}',
      remediation:
        "The selected model is unavailable or unsupported. Switch models, then retry.",
    });
    render(<TurnFailure turn={projection.turns[0]} page={projection} />);
    const failure = screen.getByRole("group", { name: "Turn failed" });
    expect(within(failure).getByText("Invalid API key provided")).toBeVisible();
    expect(failure.textContent).not.toContain('"authentication_error"');
    expect(
      within(failure).getByRole("button", { name: "Switch model" }),
    ).toBeVisible();
  });

  it("renders structured failure metadata (class, resource, limit, remediation) inside Details", async () => {
    const turn = page("failed", {
      kind: "protocolError",
      message:
        "adapter batch exceeded a frozen count or byte limit (class: batchCapacity, resource: batch, limit: 4194304)",
      remediation: "Start a new turn or chat.",
    }).turns[0];
    const { container } = render(<TurnFailure turn={turn} />);
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    await waitFor(() => {
      const meta = container.querySelector(".acp-turn-failure__meta");
      expect(meta).not.toBeNull();
      expect(meta).toHaveTextContent("batchCapacity");
      expect(meta).toHaveTextContent("batch");
      expect(meta).toHaveTextContent("4194304");
      expect(meta).toHaveTextContent("Start a new turn or chat.");
    });
  });
});
