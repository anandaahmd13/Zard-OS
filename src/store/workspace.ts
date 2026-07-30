import { create } from "zustand";
import { client, defaultProfiles, errorMessage } from "../lib/client";
import type { AppState, Project, Session, TerminalProfile, TerminalTab } from "../models";

export interface Toast {
  id: number;
  tone: "info" | "success" | "error";
  message: string;
}

interface WorkspaceStore {
  appState: AppState | null;
  loading: boolean;
  startupError: string | null;
  activeProjectId?: string;
  activeSessionId?: string;
  terminalTabs: TerminalTab[];
  activeTerminalId?: string;
  toasts: Toast[];
  load: () => Promise<void>;
  refresh: () => Promise<void>;
  selectProject: (projectId: string) => void;
  selectSession: (sessionId: string) => void;
  addProject: (project: Project) => void;
  addSession: (session: Session) => void;
  removeSession: (sessionId: string) => void;
  updateProfiles: (profile: TerminalProfile) => void;
  startTerminal: (profile: TerminalProfile, sessionId?: string) => Promise<TerminalTab | undefined>;
  closeTerminal: (terminalId: string) => Promise<void>;
  closeSessionTerminals: (sessionId?: string) => Promise<void>;
  restartSession: () => Promise<void>;
  setActiveTerminal: (terminalId: string) => void;
  markTerminalExited: (terminalId: string, code?: number) => void;
  notify: (message: string, tone?: Toast["tone"]) => void;
  dismissToast: (id: number) => void;
}

let nextToastId = 1;

function chooseSelection(state: AppState) {
  const project = state.projects.find((item) => item.id === state.activeProjectId) ?? state.projects[0];
  const session = project?.sessions.find((item) => item.id === state.activeSessionId) ?? project?.sessions[0];
  return { projectId: project?.id, sessionId: session?.id };
}

export const useWorkspace = create<WorkspaceStore>((set, get) => ({
  appState: null,
  loading: true,
  startupError: null,
  terminalTabs: [],
  toasts: [],

  load: async () => {
    set({ loading: true, startupError: null });
    try {
      const appState = await client.getAppState();
      const selected = chooseSelection(appState);
      set({
        appState: { ...appState, terminalProfiles: appState.terminalProfiles ?? [] },
        activeProjectId: selected.projectId,
        activeSessionId: selected.sessionId,
        loading: false,
      });
    } catch (error) {
      set({ loading: false, startupError: errorMessage(error), appState: { projects: [], terminalProfiles: [] } });
    }
  },

  refresh: async () => {
    try {
      const appState = await client.getAppState();
      const current = get();
      const projectExists = appState.projects.some((project) => project.id === current.activeProjectId);
      const activeProjectId = projectExists ? current.activeProjectId : chooseSelection(appState).projectId;
      const project = appState.projects.find((item) => item.id === activeProjectId);
      const sessionExists = project?.sessions.some((session) => session.id === current.activeSessionId);
      set({
        appState,
        activeProjectId,
        activeSessionId: sessionExists ? current.activeSessionId : project?.sessions[0]?.id,
      });
    } catch (error) {
      get().notify(errorMessage(error), "error");
    }
  },

  selectProject: (projectId) => {
    const project = get().appState?.projects.find((item) => item.id === projectId);
    set({ activeProjectId: projectId, activeSessionId: project?.sessions[0]?.id });
  },
  selectSession: (sessionId) => {
    const project = get().appState?.projects.find((item) => item.sessions.some((session) => session.id === sessionId));
    set({ activeProjectId: project?.id, activeSessionId: sessionId });
  },
  addProject: (project) => set((state) => ({
    appState: state.appState ? { ...state.appState, projects: [...state.appState.projects, project] } : { projects: [project], terminalProfiles: [] },
    activeProjectId: project.id,
    activeSessionId: project.sessions[0]?.id,
    startupError: null,
  })),
  addSession: (session) => set((state) => ({
    appState: state.appState ? {
      ...state.appState,
      projects: state.appState.projects.map((project) => project.id === session.projectId
        ? { ...project, sessions: [...project.sessions, session] }
        : project),
    } : state.appState,
    activeProjectId: session.projectId,
    activeSessionId: session.id,
  })),
  removeSession: (sessionId) => set((state) => {
    const projects = state.appState?.projects.map((project) => ({ ...project, sessions: project.sessions.filter((session) => session.id !== sessionId) })) ?? [];
    const project = projects.find((item) => item.id === state.activeProjectId);
    return {
      appState: state.appState ? { ...state.appState, projects } : state.appState,
      activeSessionId: state.activeSessionId === sessionId ? project?.sessions[0]?.id : state.activeSessionId,
    };
  }),
  updateProfiles: (profile) => set((state) => {
    if (!state.appState) return state;
    const profiles = state.appState.terminalProfiles.filter((item) => item.id ? item.id !== profile.id : item.name !== profile.name);
    return { appState: { ...state.appState, terminalProfiles: [...profiles, profile] } };
  }),

  startTerminal: async (profile, requestedSessionId) => {
    const sessionId = requestedSessionId ?? get().activeSessionId;
    if (!sessionId) {
      get().notify("Select a session before opening a terminal.", "error");
      return undefined;
    }
    try {
      const result = await client.spawnTerminal({ sessionId, profile });
      const tab: TerminalTab = { terminalId: result.terminalId, sessionId, title: profile.name, profile };
      set((state) => ({ terminalTabs: [...state.terminalTabs, tab], activeTerminalId: tab.terminalId }));
      return tab;
    } catch (error) {
      get().notify(errorMessage(error), "error");
      return undefined;
    }
  },
  closeTerminal: async (terminalId) => {
    const tab = get().terminalTabs.find((item) => item.terminalId === terminalId);
    try {
      if (!tab?.exited) await client.closeTerminal(terminalId);
    } catch (error) {
      get().notify(errorMessage(error), "error");
    } finally {
      set((state) => {
        const tabs = state.terminalTabs.filter((tab) => tab.terminalId !== terminalId);
        return { terminalTabs: tabs, activeTerminalId: state.activeTerminalId === terminalId ? tabs[tabs.length - 1]?.terminalId : state.activeTerminalId };
      });
    }
  },
  closeSessionTerminals: async (requestedSessionId) => {
    const sessionId = requestedSessionId ?? get().activeSessionId;
    const tabs = get().terminalTabs.filter((tab) => tab.sessionId === sessionId);
    await Promise.all(tabs.map((tab) => get().closeTerminal(tab.terminalId)));
  },
  restartSession: async () => {
    const sessionId = get().activeSessionId;
    if (!sessionId) return;
    await get().closeSessionTerminals(sessionId);
    await get().startTerminal(defaultProfiles[2], sessionId);
  },
  setActiveTerminal: (activeTerminalId) => set({ activeTerminalId }),
  markTerminalExited: (terminalId, code) => set((state) => ({
    terminalTabs: state.terminalTabs.map((tab) => tab.terminalId === terminalId ? { ...tab, exited: true, exitCode: code } : tab),
  })),
  notify: (message, tone = "info") => {
    const id = nextToastId++;
    set((state) => ({ toasts: [...state.toasts, { id, message, tone }] }));
    window.setTimeout(() => get().dismissToast(id), 5000);
  },
  dismissToast: (id) => set((state) => ({ toasts: state.toasts.filter((toast) => toast.id !== id) })),
}));

export const selectActiveProject = (state: WorkspaceStore) =>
  state.appState?.projects.find((project) => project.id === state.activeProjectId);

export const selectActiveSession = (state: WorkspaceStore) =>
  state.appState?.projects.flatMap((project) => project.sessions).find((session) => session.id === state.activeSessionId);
