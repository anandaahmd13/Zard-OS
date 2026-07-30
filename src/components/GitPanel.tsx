import { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowDownToLine,
  ArrowUpFromLine,
  Check,
  ChevronDown,
  ChevronRight,
  CircleDot,
  CloudDownload,
  Download,
  FileCode2,
  GitCommitHorizontal,
  GitMerge,
  GitPullRequest,
  LoaderCircle,
  Minus,
  MoreHorizontal,
  Plus,
  RefreshCw,
  RotateCcw,
  Upload,
  X,
} from "lucide-react";
import { client, errorMessage } from "../lib/client";
import type { GitActionName, GitFile, GitStatus } from "../models";
import { selectActiveProject, selectActiveSession, useWorkspace } from "../store/workspace";
import { Button, EmptyMessage, IconButton } from "./ui";

function statusLetter(file: GitFile) {
  const letters: Record<GitFile["status"], string> = { added: "A", modified: "M", deleted: "D", renamed: "R", copied: "C", untracked: "U", conflicted: "!" };
  return letters[file.status];
}

export function GitPanel() {
  const project = useWorkspace(selectActiveProject);
  const session = useWorkspace(selectActiveSession);
  const notify = useWorkspace((state) => state.notify);
  const [status, setStatus] = useState<GitStatus>();
  const [loading, setLoading] = useState(false);
  const [actionBusy, setActionBusy] = useState<string>();
  const [selected, setSelected] = useState<GitFile>();
  const [diff, setDiff] = useState("");
  const [diffLoading, setDiffLoading] = useState(false);
  const [commitMessage, setCommitMessage] = useState("");
  const [target, setTarget] = useState("");
  const [operation, setOperation] = useState<"merge" | "rebase" | "cherry-pick">("merge");
  const [moreOpen, setMoreOpen] = useState(false);
  const [stagedOpen, setStagedOpen] = useState(true);
  const [changesOpen, setChangesOpen] = useState(true);

  const loadStatus = useCallback(async (quiet = false) => {
    if (!session || !project?.isGit) { setStatus(undefined); setSelected(undefined); setDiff(""); return; }
    if (!quiet) setLoading(true);
    try { setStatus(await client.gitStatus(session.id)); }
    catch (error) { notify(errorMessage(error), "error"); }
    finally { setLoading(false); }
  }, [notify, project?.isGit, session]);

  useEffect(() => {
    const timer = window.setTimeout(() => void loadStatus(), 0);
    return () => window.clearTimeout(timer);
  }, [loadStatus]);

  useEffect(() => {
    if (!session || !selected) return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      setDiffLoading(true);
      void client.gitDiff(session.id, selected.path, selected.staged)
        .then((result) => { if (!cancelled) setDiff(result.content); })
        .catch((error) => { if (!cancelled) notify(errorMessage(error), "error"); })
        .finally(() => { if (!cancelled) setDiffLoading(false); });
    }, 0);
    return () => { cancelled = true; window.clearTimeout(timer); };
  }, [notify, selected, session]);

  const runAction = async (action: GitActionName, options: Parameters<typeof client.gitAction>[2] = {}) => {
    if (!session) return;
    setActionBusy(action);
    setMoreOpen(false);
    try {
      await client.gitAction(session.id, action, options);
      notify(`${action.charAt(0).toUpperCase()}${action.slice(1)} completed.`, "success");
      if (action === "commit") setCommitMessage("");
      await loadStatus(true);
    } catch (error) { notify(errorMessage(error), "error"); }
    finally { setActionBusy(undefined); }
  };

  const fileAction = (file: GitFile) => void runAction(file.staged ? "unstage" : "stage", { paths: [file.path] });
  const staged = status?.files.filter((file) => file.staged) ?? [];
  const changes = status?.files.filter((file) => !file.staged) ?? [];
  const hasOperation = status?.merging || status?.rebasing || status?.cherryPicking;
  const conflicts = status?.files.filter((file) => file.conflicted || file.status === "conflicted") ?? [];

  const chooseTransferPath = async (action: "export" | "import") => {
    try {
      const path = action === "export" ? await client.chooseGitExportPath() : await client.chooseGitImportPath();
      if (typeof path === "string") await runAction(action, { path });
    } catch (error) { notify(errorMessage(error), "error"); }
  };

  const reset = () => {
    if (!window.confirm("Reset the current branch? A hard reset can permanently discard uncommitted work.")) return;
    const mode = window.prompt("Reset mode: soft, mixed, or hard", "mixed");
    if (mode !== "soft" && mode !== "mixed" && mode !== "hard") return;
    const resetTarget = window.prompt("Reset target", "HEAD")?.trim();
    if (resetTarget) void runAction("reset", { mode, target: resetTarget });
  };

  const renderFiles = (files: GitFile[]) => files.length ? files.map((file) => <div className={`git-file ${selected?.path === file.path && selected.staged === file.staged ? "active" : ""}`} key={`${file.staged}-${file.path}`}><button className="git-file-main" onClick={() => setSelected(file)}><span className={`file-status file-status-${file.status}`}>{statusLetter(file)}</span><span className="truncate" title={file.path}>{file.path}</span>{file.additions !== undefined && <small className="diff-stat"><span>+{file.additions}</span><em>-{file.deletions ?? 0}</em></small>}</button><IconButton label={file.staged ? `Unstage ${file.path}` : `Stage ${file.path}`} disabled={Boolean(actionBusy)} onClick={() => fileAction(file)}>{file.staged ? <Minus size={13} /> : <Plus size={13} />}</IconButton></div>) : <div className="git-group-empty">No files</div>;

  if (!session || !project?.isGit) return <aside className="git-panel"><div className="panel-title"><span>Source control</span></div><EmptyMessage icon={<GitPullRequest size={24} />} title={!session ? "No session selected" : "Git unavailable"} detail={!session ? "Select a session to inspect source control." : "This project is not a Git repository."} /></aside>;

  return <aside className="git-panel">
    <div className="panel-title"><span>Source control</span><div><IconButton label="Refresh Git status" disabled={loading} onClick={() => void loadStatus()}>{loading ? <LoaderCircle className="spin" size={14} /> : <RefreshCw size={14} />}</IconButton><div className="more-wrap"><IconButton label="More Git actions" onClick={() => setMoreOpen((value) => !value)}><MoreHorizontal size={15} /></IconButton>{moreOpen && <div className="git-more-menu"><button onClick={() => void runAction("fetch")}><CloudDownload size={14} /> Fetch</button><button onClick={() => void chooseTransferPath("export")}><Upload size={14} /> Export patch/bundle</button><button onClick={() => void chooseTransferPath("import")}><Download size={14} /> Import patch/bundle</button><button className="danger-item" onClick={reset}><RotateCcw size={14} /> Reset…</button></div>}</div></div></div>
    {status && <div className="branch-summary"><div><CircleDot size={13} /><strong>{status.branch}</strong></div><span title="Ahead"><ArrowUpFromLine size={12} /> {status.ahead}</span><span title="Behind"><ArrowDownToLine size={12} /> {status.behind}</span></div>}
    {hasOperation && <div className="operation-banner"><div><AlertTriangle size={15} /><span><strong>{status?.merging ? "Merge" : status?.rebasing ? "Rebase" : "Cherry-pick"} in progress</strong><small>{conflicts.length ? `${conflicts.length} conflict${conflicts.length === 1 ? "" : "s"} must be resolved` : "Ready to continue"}</small></span></div><div><Button tone="primary" icon={<Check size={13} />} disabled={conflicts.length > 0 || Boolean(actionBusy)} onClick={() => void runAction("continue")}>Continue</Button><Button tone="danger" icon={<X size={13} />} disabled={Boolean(actionBusy)} onClick={() => void runAction("abort")}>Abort</Button></div></div>}
    <div className="sync-actions"><Button icon={<ArrowDownToLine size={13} />} busy={actionBusy === "pull"} onClick={() => void runAction("pull")}>Pull</Button><Button icon={<ArrowUpFromLine size={13} />} busy={actionBusy === "push"} onClick={() => void runAction("push")}>Push</Button><Button icon={<CloudDownload size={13} />} busy={actionBusy === "fetch"} onClick={() => void runAction("fetch")}>Fetch</Button></div>
    <div className="git-scroll">
      <section className="git-group"><button className="git-group-header" onClick={() => setStagedOpen((value) => !value)}>{stagedOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}<span>Staged changes</span><em>{staged.length}</em>{staged.length > 0 && <span className="group-action" role="button" title="Unstage all" onClick={(event) => { event.stopPropagation(); void runAction("unstage", { paths: staged.map((file) => file.path) }); }}><Minus size={12} /></span>}</button>{stagedOpen && renderFiles(staged)}</section>
      <section className="git-group"><button className="git-group-header" onClick={() => setChangesOpen((value) => !value)}>{changesOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}<span>Changes</span><em>{changes.length}</em>{changes.length > 0 && <span className="group-action" role="button" title="Stage all" onClick={(event) => { event.stopPropagation(); void runAction("stage", { paths: changes.map((file) => file.path) }); }}><Plus size={12} /></span>}</button>{changesOpen && renderFiles(changes)}</section>
      <section className="git-operation-form"><div className="segmented compact"><button className={operation === "merge" ? "active" : ""} onClick={() => setOperation("merge")}>Merge</button><button className={operation === "rebase" ? "active" : ""} onClick={() => setOperation("rebase")}>Rebase</button><button className={operation === "cherry-pick" ? "active" : ""} onClick={() => setOperation("cherry-pick")}>Cherry-pick</button></div><div className="input-action"><input value={target} onChange={(event) => setTarget(event.target.value)} placeholder={operation === "cherry-pick" ? "Commit SHA" : "Branch or ref"} /><IconButton label={`Run ${operation}`} disabled={!target.trim() || Boolean(actionBusy)} onClick={() => { void runAction(operation, { target: target.trim() }); setTarget(""); }}><GitMerge size={14} /></IconButton></div></section>
      {selected && <section className="diff-preview"><header><FileCode2 size={13} /><span className="truncate">{selected.path}</span><small>{selected.staged ? "staged" : "working tree"}</small></header><pre>{diffLoading ? "Loading diff…" : diff || "No textual diff available."}</pre></section>}
    </div>
    <div className="commit-box"><textarea value={commitMessage} onChange={(event) => setCommitMessage(event.target.value)} placeholder={staged.length ? "Commit message" : "Stage changes to commit"} rows={2} /><Button tone="primary" icon={<GitCommitHorizontal size={14} />} busy={actionBusy === "commit"} disabled={!staged.length || !commitMessage.trim()} onClick={() => void runAction("commit", { message: commitMessage.trim() })}>Commit <span className="button-count">{staged.length}</span></Button></div>
  </aside>;
}
