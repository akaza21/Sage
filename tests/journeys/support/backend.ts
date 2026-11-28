// Starts and stops the real Sage debug app for one journey. Each start gets
// a throwaway profile and, unless it resumes one, a fresh git workspace that
// Sage opens as its project (SAGE_PROJECT_ROOT).
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { journeyBackendPaths } from "../../../scripts/lib/journey-backend.mjs";

const checkout = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../..",
);
export const paths = journeyBackendPaths(checkout);

const PROFILE_MARKER = ".sage-disposable-profile-v1";
const PROFILE_MARKER_TEXT = "sage-disposable-profile-v1\n";
const READY_TIMEOUT_MS = 60_000;
const OUTPUT_TAIL_BYTES = 4_096;

export type WorkspaceFiles = Record<string, string>;

/** A git repository with `files` committed on `main`. */
export function createWorkspace(files: WorkspaceFiles): string {
  rmSync(paths.workspace, { recursive: true, force: true });
  mkdirSync(paths.workspace, { recursive: true });
  for (const [relative, content] of Object.entries(files)) {
    const file = path.join(paths.workspace, relative);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, content);
  }
  git("init", "--quiet", "--initial-branch=main");
  // Sage commits only with a repository-local identity.
  git("config", "user.name", "Sage Journeys");
  git("config", "user.email", "journeys@sage.invalid");
  git("add", "--all");
  git("commit", "--quiet", "--message", "Initial commit");
  return paths.workspace;
}

/** Runs git in the workspace and returns its trimmed output. */
export function git(...args: string[]): string {
  const result = spawnSync(
    "git",
    ["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", ...args],
    { cwd: paths.workspace, encoding: "utf8" },
  );
  if (result.status !== 0)
    throw new Error(`git ${args.join(" ")} failed: ${result.stderr}`);
  return result.stdout.trim();
}

export function workspaceFile(relative: string): string {
  return path.join(paths.workspace, relative);
}

export function readWorkspaceFile(relative: string): string {
  return readFileSync(workspaceFile(relative), "utf8");
}

function freshProfile() {
  rmSync(paths.profile, { recursive: true, force: true });
  rmSync(path.join(paths.state, "home"), { recursive: true, force: true });
  mkdirSync(path.join(paths.profile, "durable"), { recursive: true });
  writeFileSync(path.join(paths.profile, PROFILE_MARKER), PROFILE_MARKER_TEXT);
}

function readRun(): { code?: string } | undefined {
  try {
    return JSON.parse(readFileSync(paths.runFile, "utf8")) as {
      code?: string;
    };
  } catch {
    return undefined;
  }
}

function commandDirectory(name: string): string {
  const result = spawnSync(process.platform === "win32" ? "where" : "which", [
    name,
  ]);
  const found = result.stdout?.toString("utf8").split(/\r?\n/u)[0]?.trim();
  if (result.status !== 0 || !found) throw new Error(`${name} is not on PATH`);
  return path.dirname(found);
}

/** The system's own directories: a shell for the terminal, nothing else. */
function systemPath(): string[] {
  if (process.platform !== "win32") return ["/usr/bin", "/bin"];
  const windows = process.env.SystemRoot ?? "C:\\Windows";
  return [
    path.join(windows, "System32"),
    windows,
    path.join(windows, "System32", "WindowsPowerShell", "v1.0"),
  ];
}

/**
 * Like scripts/dev-live.mjs, no inherited Sage or WebView2 setting. Home,
 * app data and PATH point into the journey state as well, so the app finds
 * none of this machine's agents, accounts or settings: only git, the system
 * shell, and the fake agent the journey registers.
 */
function backendEnvironment(): NodeJS.ProcessEnv {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(
      ([name]) => !/^(SAGE_|WEBVIEW2_|PATH$)/i.test(name),
    ),
  );
  const home = path.join(paths.state, "home");
  mkdirSync(path.join(home, "AppData", "Roaming"), { recursive: true });
  mkdirSync(path.join(home, "AppData", "Local"), { recursive: true });
  return {
    ...env,
    PATH: [commandDirectory("git"), ...systemPath()].join(path.delimiter),
    HOME: home,
    USERPROFILE: home,
    APPDATA: path.join(home, "AppData", "Roaming"),
    LOCALAPPDATA: path.join(home, "AppData", "Local"),
    XDG_CONFIG_HOME: path.join(home, ".config"),
    XDG_DATA_HOME: path.join(home, ".local", "share"),
    XDG_CACHE_HOME: path.join(home, ".cache"),
    SAGE_DISPOSABLE_PROFILE_ROOT: paths.profile,
    SAGE_PROJECT_ROOT: paths.workspace,
    WEBVIEW2_USER_DATA_FOLDER: path.join(paths.profile, "webview"),
  };
}

export class Backend {
  private child: ChildProcess | undefined;
  private output = "";

  /** Starts Sage; `resume` keeps the profile from the previous run. */
  async start({ resume = false } = {}): Promise<void> {
    if (this.child) throw new Error("the backend is already running");
    if (!resume) freshProfile();
    rmSync(paths.runFile, { force: true });
    this.output = "";
    const child = spawn(paths.app, [], {
      cwd: paths.workspace,
      env: backendEnvironment(),
      stdio: ["ignore", "pipe", "pipe"],
      // POSIX: its own process group, so stop() reaches every descendant.
      detached: process.platform !== "win32",
      windowsHide: true,
    });
    this.child = child;
    const keep = (chunk: Buffer) => {
      this.output = (this.output + chunk.toString("utf8")).slice(
        -OUTPUT_TAIL_BYTES,
      );
    };
    child.stdout?.on("data", keep);
    child.stderr?.on("data", keep);
    const deadline = Date.now() + READY_TIMEOUT_MS;
    while (Date.now() < deadline) {
      if (child.exitCode !== null || child.signalCode !== null)
        throw new Error(
          `Sage exited during startup (${child.exitCode ?? child.signalCode}):\n${this.output}`,
        );
      if (readRun()?.code) return;
      await new Promise((wait) => setTimeout(wait, 100));
    }
    throw new Error(`Sage did not publish a bridge run:\n${this.output}`);
  }

  /** Ends Sage and everything it started, as a crash would. */
  async stop(): Promise<void> {
    const child = this.child;
    if (!child) return;
    this.child = undefined;
    if (child.exitCode !== null || child.signalCode !== null) return;
    const exited = new Promise((resolve) => child.once("exit", resolve));
    if (process.platform === "win32") {
      spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], {
        stdio: "ignore",
      });
    } else {
      try {
        process.kill(-child.pid!, "SIGKILL");
      } catch {
        // Already gone.
      }
    }
    await exited;
  }
}

export function assertBinariesBuilt(): void {
  const missing = [paths.app, paths.fakeAgent].filter(
    (file) => !existsSync(file),
  );
  if (missing.length > 0)
    throw new Error(
      `Build the journey backend first (node scripts/build-journey-backend.mjs). Missing: ${missing.join(", ")}`,
    );
}
