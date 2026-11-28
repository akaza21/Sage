import { createNativeWorkbenchPorts } from "../../../src/ports/nativeWorkbenchPorts";
import { isTauriRuntime } from "../../../src/ports/nativeInvoke";
import type { WorkbenchPorts } from "../../../src/ports/workbenchPorts";
import { createBrowserWorkbenchPorts } from "./browserWorkbenchPorts";

// Test-only stand-in for src/ports/workbenchRuntime.ts, used only by Vitest
// and the smoke walk (Vite `ui-fixture` mode). A page with a fake Tauri IPC
// surface still reaches the native adapter; otherwise the in-page simulator
// answers.
let ports: WorkbenchPorts | null = null;

// The simulator stands in for a backend, so the app always mounts.
export function hasWorkbenchBackend(): boolean {
  return true;
}

export function getWorkbenchPorts(): WorkbenchPorts {
  if (!ports) {
    ports = isTauriRuntime()
      ? createNativeWorkbenchPorts()
      : createBrowserWorkbenchPorts();
  }
  return ports;
}

export function resetWorkbenchPortsForTests(): void {
  ports = null;
}
