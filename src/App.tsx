import { useEffect, useRef, useState } from "react";
import { AlertTriangle, FolderPlus, LoaderCircle, PanelRightClose, PanelRightOpen, RefreshCw } from "lucide-react";
import "./App.css";
import { CreateSessionDialog } from "./components/CreateSessionDialog";
import { GitPanel } from "./components/GitPanel";
import { ImportProjectDialog } from "./components/ImportProjectDialog";
import { Sidebar } from "./components/Sidebar";
import { TerminalWorkspace } from "./components/TerminalWorkspace";
import { Button, EmptyMessage, IconButton, Toasts } from "./components/ui";
import { WorkspaceHeader } from "./components/WorkspaceHeader";
import type { Project } from "./models";
import { useWorkspace } from "./store/workspace";

let restoredProfiles = false;

export default function App() {
  const load = useWorkspace((state) => state.load);
  const loading = useWorkspace((state) => state.loading);
  const startupError = useWorkspace((state) => state.startupError);
  const appState = useWorkspace((state) => state.appState);
  const activeSessionId = useWorkspace((state) => state.activeSessionId);
  const activeTerminalId = useWorkspace((state) => state.activeTerminalId);
  const terminalTabs = useWorkspace((state) => state.terminalTabs);
  const startTerminal = useWorkspace((state) => state.startTerminal);
  const closeTerminal = useWorkspace((state) => state.closeTerminal);
  const setActiveTerminal = useWorkspace((state) => state.setActiveTerminal);
  const [importOpen, setImportOpen] = useState(false);
  const [sessionProject, setSessionProject] = useState<Project>();
  const [gitOpen, setGitOpen] = useState(true);
  const restoreStarted = useRef(false);

  useEffect(() => { void load(); }, [load]);

  useEffect(() => {
    if (restoredProfiles || restoreStarted.current || loading || !appState) return;
    restoredProfiles = true;
    restoreStarted.current = true;
    const sessions = new Set(appState.projects.flatMap((project) => project.sessions.map((session) => session.id)));
    const profiles = appState.terminalProfiles.filter(
      (profile) => profile.restoreOnLaunch && profile.sessionId && sessions.has(profile.sessionId),
    );
    void Promise.all(profiles.map((profile) => startTerminal(profile, profile.sessionId)));
  }, [appState, loading, startTerminal]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!event.ctrlKey) return;
      if (event.shiftKey && event.key.toLowerCase() === "t") {
        event.preventDefault();
        const shell = appState?.terminalProfiles.find((profile) => profile.kind === "shell") ?? { name: "Shell", kind: "shell" as const, restoreOnLaunch: false };
        void startTerminal(shell);
      } else if (event.key.toLowerCase() === "w" && activeTerminalId) {
        event.preventDefault();
        void closeTerminal(activeTerminalId);
      } else if (event.key === "Tab" && terminalTabs.length > 1) {
        event.preventDefault();
        const sessionTabs = terminalTabs.filter((tab) => tab.sessionId === activeSessionId);
        const index = sessionTabs.findIndex((tab) => tab.terminalId === activeTerminalId);
        const direction = event.shiftKey ? -1 : 1;
        const next = sessionTabs[(index + direction + sessionTabs.length) % sessionTabs.length];
        if (next) setActiveTerminal(next.terminalId);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [activeSessionId, activeTerminalId, appState?.terminalProfiles, closeTerminal, setActiveTerminal, startTerminal, terminalTabs]);

  const noProjects = !loading && (appState?.projects.length ?? 0) === 0;
  return <div className="app-shell">
    <Sidebar onImport={() => setImportOpen(true)} onCreateSession={setSessionProject} />
    <main className="workspace-main">
      <WorkspaceHeader />
      {loading ? <div className="screen-state"><LoaderCircle className="spin" size={25} /><strong>Opening workspace…</strong><span>Loading projects and sessions</span></div> : noProjects ? <div className="welcome-stage"><EmptyMessage icon={<FolderPlus size={30} />} title="Bring your work into Zard OS" detail="Open a local Git repository, use a regular project folder, or clone from a remote URL." action={<Button tone="primary" icon={<FolderPlus size={15} />} onClick={() => setImportOpen(true)}>Add your first project</Button>} />{startupError && <div className="runtime-error"><AlertTriangle size={17} /><div><strong>Desktop runtime unavailable</strong><span>{startupError}</span></div><Button tone="ghost" icon={<RefreshCw size={13} />} onClick={() => void load()}>Retry</Button></div>}</div> : <div className={`workspace-body ${gitOpen ? "" : "git-collapsed"}`}><TerminalWorkspace />{gitOpen && <GitPanel />}<IconButton className="git-panel-toggle" label={gitOpen ? "Hide source control" : "Show source control"} onClick={() => setGitOpen((value) => !value)}>{gitOpen ? <PanelRightClose size={15} /> : <PanelRightOpen size={15} />}</IconButton></div>}
    </main>
    {importOpen && <ImportProjectDialog onClose={() => setImportOpen(false)} />}
    {sessionProject && <CreateSessionDialog project={sessionProject} onClose={() => setSessionProject(undefined)} />}
    <Toasts />
  </div>;
}
