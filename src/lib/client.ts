import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type {
  AppState,
  Branch,
  CreateSessionInput,
  GitActionName,
  GitActionOptions,
  GitDiff,
  GitStatus,
  Project,
  Session,
  SpawnTerminalInput,
  SpawnTerminalResult,
  TerminalExitEvent,
  TerminalOutputEvent,
  TerminalProfile,
} from "../models";

const runtimeMessage =
  "Zard OS backend is unavailable. Run the app through Tauri with the workspace commands installed.";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function readableError(error: unknown): Error {
  if (error instanceof Error) return error;
  if (typeof error === "string") return new Error(error);
  if (error && typeof error === "object" && "message" in error && typeof error.message === "string") {
    return new Error(error.message);
  }
  try {
    return new Error(JSON.stringify(error));
  } catch {
    return new Error("Unknown backend error");
  }
}

async function command<T>(name: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauriRuntime()) throw new Error(runtimeMessage);
  try {
    return await invoke<T>(name, args);
  } catch (error) {
    throw readableError(error);
  }
}

export const client = {
  getAppState: () => command<AppState>("get_app_state"),
  registerProject: (path: string) =>
    command<Project>("register_project", { path }),
  cloneProject: (url: string, destination?: string) =>
    command<Project>("clone_project", { url, destination }),
  listBranches: (projectId: string) =>
    command<Branch[]>("list_branches", { projectId }),
  createSession: (input: CreateSessionInput) =>
    command<Session>("create_session", { input }),
  deleteSession: (sessionId: string) =>
    command<void>("delete_session", { sessionId }),
  allocateSessionPort: (projectId: string) =>
    command<number>("allocate_session_port", { projectId }),
  saveTerminalProfile: (profile: TerminalProfile) =>
    command<TerminalProfile>("save_terminal_profile", { profile }),
  spawnTerminal: (input: SpawnTerminalInput) =>
    command<SpawnTerminalResult>("spawn_terminal", { input }),
  writeTerminal: (terminalId: string, data: string) =>
    command<void>("write_terminal", { terminalId, data }),
  resizeTerminal: (terminalId: string, cols: number, rows: number) =>
    command<void>("resize_terminal", { terminalId, cols, rows }),
  closeTerminal: (terminalId: string) =>
    command<void>("close_terminal", { terminalId }),
  gitStatus: (sessionId: string) =>
    command<GitStatus>("git_status", { sessionId }),
  gitDiff: (sessionId: string, path?: string, staged = false) =>
    command<GitDiff>("git_diff", { sessionId, path, staged }),
  gitAction: (sessionId: string, action: GitActionName, options: GitActionOptions = {}) =>
    command<void>("git_action", { sessionId, action, options }),
  onTerminalOutput: (handler: (payload: TerminalOutputEvent) => void): Promise<UnlistenFn> =>
    listen<TerminalOutputEvent>("terminal-output", ({ payload }) => handler(payload)),
  onTerminalExit: (handler: (payload: TerminalExitEvent) => void): Promise<UnlistenFn> =>
    listen<TerminalExitEvent>("terminal-exit", ({ payload }) => handler(payload)),
  chooseProjectFolder: () => open({ directory: true, multiple: false, title: "Choose a project folder" }),
  chooseCloneDestination: () => open({ directory: true, multiple: false, title: "Choose clone destination" }),
  chooseGitExportPath: () =>
    save({ title: "Export Git patch or bundle", filters: [{ name: "Git file", extensions: ["patch", "diff", "bundle"] }] }),
  chooseGitImportPath: () =>
    open({ directory: false, multiple: false, title: "Import Git patch or bundle", filters: [{ name: "Git file", extensions: ["patch", "diff", "bundle"] }] }),
  revealFolder: (path: string) => revealItemInDir(path),
};

export const defaultProfiles: TerminalProfile[] = [
  { name: "Shell", kind: "shell", restoreOnLaunch: false },
  { name: "Claude", kind: "claude", command: "claude", restoreOnLaunch: false },
  { name: "Dev server", kind: "dev", command: "npm.cmd run dev", restoreOnLaunch: true },
  { name: "Custom", kind: "custom", command: "", restoreOnLaunch: false },
];

export function errorMessage(error: unknown): string {
  return readableError(error).message;
}
