import { useMemo, useState } from "react";
import {
  Box,
  ChevronDown,
  ChevronRight,
  CircleDot,
  FolderGit2,
  FolderPlus,
  GitBranch,
  MoreHorizontal,
  Plus,
  Search,
  Server,
  Trash2,
} from "lucide-react";
import { client, errorMessage } from "../lib/client";
import type { Project } from "../models";
import { useWorkspace } from "../store/workspace";
import { IconButton } from "./ui";

interface SidebarProps {
  onImport: () => void;
  onCreateSession: (project: Project) => void;
}

const emptyProjects: Project[] = [];

export function Sidebar({ onImport, onCreateSession }: SidebarProps) {
  const projects = useWorkspace((state) => state.appState?.projects ?? emptyProjects);
  const activeProjectId = useWorkspace((state) => state.activeProjectId);
  const activeSessionId = useWorkspace((state) => state.activeSessionId);
  const selectProject = useWorkspace((state) => state.selectProject);
  const selectSession = useWorkspace((state) => state.selectSession);
  const removeSession = useWorkspace((state) => state.removeSession);
  const closeSessionTerminals = useWorkspace((state) => state.closeSessionTerminals);
  const notify = useWorkspace((state) => state.notify);
  const [query, setQuery] = useState("");
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [menuSession, setMenuSession] = useState<string>();

  const visibleProjects = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return projects;
    return projects
      .map((project) => ({
        ...project,
        sessions: project.sessions.filter((session) => session.name.toLowerCase().includes(needle) || session.branch?.toLowerCase().includes(needle)),
      }))
      .filter((project) => project.name.toLowerCase().includes(needle) || project.sessions.length > 0);
  }, [projects, query]);

  const toggleProject = (projectId: string) => {
    setCollapsed((current) => {
      const next = new Set(current);
      if (next.has(projectId)) next.delete(projectId); else next.add(projectId);
      return next;
    });
  };

  const deleteSession = async (sessionId: string) => {
    setMenuSession(undefined);
    if (!window.confirm("Delete this session? Its managed workspace and running terminals will be removed.")) return;
    try {
      await closeSessionTerminals(sessionId);
      await client.deleteSession(sessionId);
      removeSession(sessionId);
      notify("Session deleted.", "success");
    } catch (error) {
      notify(errorMessage(error), "error");
    }
  };

  return (
    <aside className="sidebar">
      <div className="brand"><div className="brand-mark"><Box size={17} /></div><span>Zard OS</span><span className="brand-badge">LOCAL</span></div>
      <div className="sidebar-heading"><span>Workspaces</span><IconButton label="Add project" onClick={onImport}><FolderPlus size={16} /></IconButton></div>
      <div className="sidebar-search"><Search size={14} /><input value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Filter projects" aria-label="Filter projects" /></div>
      <nav className="project-tree" aria-label="Projects and sessions">
        {visibleProjects.map((project) => {
          const isCollapsed = collapsed.has(project.id);
          const projectActive = activeProjectId === project.id;
          return <section className="project-node" key={project.id}>
            <div className={`tree-row project-row ${projectActive ? "selected-parent" : ""}`}>
              <button className="tree-chevron" onClick={() => toggleProject(project.id)} aria-label={`${isCollapsed ? "Expand" : "Collapse"} ${project.name}`}>{isCollapsed ? <ChevronRight size={14} /> : <ChevronDown size={14} />}</button>
              <button className="tree-main" onClick={() => selectProject(project.id)}><FolderGit2 size={15} /><span className="truncate">{project.name}</span>{!project.isGit && <span className="plain-badge">folder</span>}</button>
              <IconButton label={`New session in ${project.name}`} onClick={() => onCreateSession(project)}><Plus size={14} /></IconButton>
            </div>
            {!isCollapsed && <div className="session-list">
              {project.sessions.map((session) => {
                const active = session.id === activeSessionId;
                return <div className={`tree-row session-row ${active ? "active" : ""}`} key={session.id}>
                  <button className="tree-main" onClick={() => selectSession(session.id)}>
                    <span className={`status-dot status-${session.status}`} />
                    <span className="session-copy"><span className="truncate">{session.name}</span><small><GitBranch size={11} /> {session.branch || "workspace"}{session.port ? ` · :${session.port}` : ""}</small></span>
                  </button>
                  <div className="session-menu-wrap"><IconButton label={`Session actions for ${session.name}`} onClick={() => setMenuSession((value) => value === session.id ? undefined : session.id)}><MoreHorizontal size={14} /></IconButton>{menuSession === session.id && <div className="context-menu"><button className="danger-item" onClick={() => void deleteSession(session.id)}><Trash2 size={13} /> Delete session</button></div>}</div>
                </div>;
              })}
              {project.sessions.length === 0 && <button className="add-session-row" onClick={() => onCreateSession(project)}><CircleDot size={12} /> Create first session</button>}
            </div>}
          </section>;
        })}
        {visibleProjects.length === 0 && <div className="sidebar-empty"><Server size={20} /><span>{projects.length ? "No matches" : "No projects yet"}</span><button onClick={onImport}>Add a project</button></div>}
      </nav>
      <footer className="sidebar-footer"><span className="runtime-indicator" /><span>Local workspace</span><span className="version">v0.1</span></footer>
    </aside>
  );
}
