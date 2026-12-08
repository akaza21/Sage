type SessionActivityState = "running" | "completed" | "failed" | "cancelled";

export interface SessionActivity {
  /** Opaque key; the harness's own id stays in native code. */
  key: string;
  kind: string;
  label: string;
  state: SessionActivityState;
  progress: string | null;
  commandLine?: string | null;
  stoppable: boolean;
}

export interface AcpSessionSurface {
  activities: readonly SessionActivity[];
  /**
   * Latest turn the running session can undo; `undoKeepsFiles` means
   * conversation-only undo.
   */
  undoTurn?: string;
  undoKeepsFiles?: boolean;
  /** Undo restores files only after Rewind's file preview and check. */
  undoPreviewsFiles?: true;
}
