import { useState } from "react";
import { ExternalLink, FolderOpen, GitBranch, LoaderCircle, Play, RotateCw, Square, TerminalSquare } from "lucide-react";
import { client, defaultProfiles, errorMessage } from "../lib/client";
import { selectActiveProject, selectActiveSession, useWorkspace } from "../store/workspace";
import { Button, IconButton } from "./ui";

export function WorkspaceHeader() {
  const project = useWorkspace(selectActiveProject);
  const session = useWorkspace(selectActiveSession);
  const tabs = useWorkspace((state) => state.terminalTabs);
  const startTerminal = useWorkspace((state) => state.startTerminal);
  const closeSessionTerminals = useWorkspace((state) => state.closeSessionTerminals);
  const restartSession = useWorkspace((state) => state.restartSession);
  const notify = useWorkspace((state) => state.notify);
  const [busy, setBusy] = useState<"start" | "stop" | "restart" | "folder">();
  const running = tabs.some((tab) => tab.sessionId === session?.id && !tab.exited);

  const run = async (kind: NonNullable<typeof busy>, action: () => Promise<unknown>) => {
    setBusy(kind);
    try { await action(); }
    finally { setBusy(undefined); }
  };

  const reveal = async () => {
    if (!session && !project) return;
    await run("folder", async () => {
      try { await client.revealFolder(session?.path ?? project?.path ?? ""); }
      catch (error) { notify(errorMessage(error), "error"); }
    });
  };

  return (
    <header className="workspace-header">
      <div className="workspace-identity">
        <div className="workspace-icon"><TerminalSquare size={19} /></div>
        <div><div className="workspace-title"><strong>{session?.name ?? project?.name ?? "Workspace"}</strong>{session?.status && <span className={`status-pill status-pill-${running ? "running" : session.status}`}><span />{running ? "running" : session.status}</span>}</div><div className="workspace-meta">{project?.name ?? "No project selected"}{session?.branch && <><span className="meta-separator">/</span><GitBranch size={12} /> {session.branch}</>}{session?.port && <><span className="meta-separator">/</span><span className="mono">localhost:{session.port}</span></>}</div></div>
      </div>
      <div className="header-actions">
        <Button tone="primary" icon={busy === "start" ? <LoaderCircle className="spin" size={14} /> : <Play size={13} fill="currentColor" />} disabled={!session || Boolean(busy)} onClick={() => void run("start", () => startTerminal(defaultProfiles[2]))}>Start</Button>
        <Button icon={<Square size={12} fill="currentColor" />} disabled={!session || !running || Boolean(busy)} onClick={() => void run("stop", () => closeSessionTerminals())}>Stop</Button>
        <IconButton label="Restart session" disabled={!session || Boolean(busy)} onClick={() => void run("restart", restartSession)}>{busy === "restart" ? <LoaderCircle className="spin" size={15} /> : <RotateCw size={15} />}</IconButton>
        <div className="header-divider" />
        <Button tone="ghost" icon={<FolderOpen size={15} />} disabled={!project || Boolean(busy)} onClick={() => void reveal()}>Open folder</Button>
        {session?.port && <IconButton label="Open local development URL" onClick={() => window.open(`http://localhost:${session.port}`, "_blank")}><ExternalLink size={15} /></IconButton>}
      </div>
    </header>
  );
}
