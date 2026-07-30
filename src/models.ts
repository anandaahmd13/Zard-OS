export type SessionStatus = "stopped" | "starting" | "running" | "error";
export type ShellKind = "shell" | "claude" | "dev" | "custom";

export interface TerminalProfile {
  id?: string;
  sessionId?: string;
  name: string;
  kind: ShellKind;
  command?: string;
  args?: string[];
  workingDirectory?: string;
  env?: Record<string, string>;
  secretEnvKeys?: string[];
  secretEnvValues?: Record<string, string>;
  restoreOnLaunch: boolean;
}

export interface Session {
  id: string;
  projectId: string;
  name: string;
  path: string;
  branch?: string;
  port?: number;
  status: SessionStatus;
  createdAt?: string;
}

export interface Project {
  id: string;
  name: string;
  path: string;
  isGit: boolean;
  remoteUrl?: string;
  sessions: Session[];
}

export interface AppState {
  projects: Project[];
  terminalProfiles: TerminalProfile[];
  activeProjectId?: string;
  activeSessionId?: string;
}

export interface Branch {
  name: string;
  current?: boolean;
  remote?: boolean;
}

export interface CreateSessionInput {
  projectId: string;
  name: string;
  branch: string;
  createBranch: boolean;
  port: number;
}

export interface SpawnTerminalInput {
  sessionId: string;
  profile: TerminalProfile;
}

export interface SpawnTerminalResult {
  terminalId: string;
}

export interface TerminalOutputEvent {
  terminalId: string;
  data: string;
}

export interface TerminalExitEvent {
  terminalId: string;
  code?: number;
  signal?: string;
}

export type GitFileStatus =
  | "added"
  | "modified"
  | "deleted"
  | "renamed"
  | "copied"
  | "untracked"
  | "conflicted";

export interface GitFile {
  path: string;
  status: GitFileStatus;
  staged: boolean;
  conflicted?: boolean;
  additions?: number;
  deletions?: number;
}

export interface GitStatus {
  branch: string;
  upstream?: string;
  ahead: number;
  behind: number;
  files: GitFile[];
  merging?: boolean;
  rebasing?: boolean;
  cherryPicking?: boolean;
}

export interface GitDiff {
  path?: string;
  staged: boolean;
  content: string;
}

export type GitActionName =
  | "stage"
  | "unstage"
  | "commit"
  | "fetch"
  | "pull"
  | "push"
  | "merge"
  | "rebase"
  | "cherry-pick"
  | "continue"
  | "abort"
  | "export"
  | "import"
  | "reset";

export interface GitActionOptions {
  paths?: string[];
  message?: string;
  target?: string;
  path?: string;
  mode?: "soft" | "mixed" | "hard";
}

export interface TerminalTab {
  terminalId: string;
  sessionId: string;
  title: string;
  profile: TerminalProfile;
  exited?: boolean;
  exitCode?: number;
}
