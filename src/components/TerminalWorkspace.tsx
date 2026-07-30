import { useCallback, useEffect, useRef, useState } from "react";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { Bot, ChevronDown, Code2, Plus, Settings2, Shell, TerminalSquare, X } from "lucide-react";
import { client, defaultProfiles, errorMessage } from "../lib/client";
import type { ShellKind, TerminalProfile, TerminalTab } from "../models";
import { useWorkspace } from "../store/workspace";
import { Button, Field, Modal } from "./ui";

const terminals = new Map<string, Terminal>();
const emptyProfiles: TerminalProfile[] = [];

function profileIcon(kind: ShellKind, size = 14) {
  if (kind === "claude") return <Bot size={size} />;
  if (kind === "dev") return <Code2 size={size} />;
  if (kind === "custom") return <Settings2 size={size} />;
  return <Shell size={size} />;
}

function TerminalPane({ tab, active }: { tab: TerminalTab; active: boolean }) {
  const host = useRef<HTMLDivElement>(null);
  const fitRef = useRef<FitAddon | undefined>(undefined);
  const notify = useWorkspace((state) => state.notify);

  useEffect(() => {
    if (!host.current) return;
    const terminal = new Terminal({
      cursorBlink: true,
      cursorStyle: "bar",
      fontFamily: '"Cascadia Code", "SFMono-Regular", Consolas, monospace',
      fontSize: 13,
      lineHeight: 1.25,
      scrollback: 6000,
      allowProposedApi: false,
      theme: {
        background: "#0b0d12",
        foreground: "#d7dce5",
        cursor: "#8b7cf6",
        cursorAccent: "#0b0d12",
        selectionBackground: "#6255b744",
        black: "#181b23",
        red: "#f07178",
        green: "#8bcf9b",
        yellow: "#e6c47a",
        blue: "#72a7e8",
        magenta: "#b894f6",
        cyan: "#71c7ca",
        white: "#d7dce5",
        brightBlack: "#626a7a",
      },
    });
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(host.current);
    terminals.set(tab.terminalId, terminal);
    fitRef.current = fit;
    const dataDisposable = terminal.onData((data) => void client.writeTerminal(tab.terminalId, data).catch((error) => notify(errorMessage(error), "error")));
    const resizeDisposable = terminal.onResize(({ cols, rows }) => void client.resizeTerminal(tab.terminalId, cols, rows).catch(() => undefined));
    const observer = new ResizeObserver(() => {
      if (host.current?.offsetParent) {
        try { fit.fit(); } catch { /* host can be mid-layout */ }
      }
    });
    observer.observe(host.current);
    requestAnimationFrame(() => { try { fit.fit(); terminal.focus(); } catch { /* unmounted */ } });
    return () => {
      observer.disconnect();
      dataDisposable.dispose();
      resizeDisposable.dispose();
      terminals.delete(tab.terminalId);
      terminal.dispose();
    };
  }, [notify, tab.terminalId]);

  useEffect(() => {
    if (!active) return;
    requestAnimationFrame(() => {
      try { fitRef.current?.fit(); terminals.get(tab.terminalId)?.focus(); } catch { /* host can be resizing */ }
    });
  }, [active, tab.terminalId]);

  return <div className={`terminal-pane ${active ? "active" : ""}`} ref={host} />;
}

function parseEnvironment(value: string) {
  return value.split(/\r?\n/).reduce<Record<string, string>>((environment, line) => {
    const trimmed = line.trim();
    if (!trimmed) return environment;
    const separator = trimmed.indexOf("=");
    const key = (separator >= 0 ? trimmed.slice(0, separator) : trimmed).trim();
    if (key) environment[key] = separator >= 0 ? trimmed.slice(separator + 1) : "";
    return environment;
  }, {});
}

function ProfileDialog({ existing, sessionId, onClose }: { existing?: TerminalProfile; sessionId: string; onClose: () => void }) {
  const [name, setName] = useState(existing?.name ?? "Custom command");
  const [kind, setKind] = useState<ShellKind>(existing?.kind ?? "custom");
  const [command, setCommand] = useState(existing?.command ?? "");
  const [workingDirectory, setWorkingDirectory] = useState(existing?.workingDirectory ?? "");
  const [plainEnvironment, setPlainEnvironment] = useState(
    Object.entries(existing?.env ?? {}).map(([key, value]) => `${key}=${value}`).join("\n"),
  );
  const [secretEnvironment, setSecretEnvironment] = useState(
    (existing?.secretEnvKeys ?? []).map((key) => `${key}=`).join("\n"),
  );
  const [restoreOnLaunch, setRestoreOnLaunch] = useState(existing?.restoreOnLaunch ?? false);
  const [busy, setBusy] = useState(false);
  const saveProfile = useWorkspace((state) => state.updateProfiles);
  const notify = useWorkspace((state) => state.notify);

  const save = async () => {
    setBusy(true);
    try {
      const plain = parseEnvironment(plainEnvironment);
      const secretEntries = parseEnvironment(secretEnvironment);
      const secretEnvKeys = Object.keys(secretEntries);
      const secretEnvValues = Object.fromEntries(
        Object.entries(secretEntries).filter(([, value]) => value.length > 0),
      );
      const saved = await client.saveTerminalProfile({
        ...existing,
        sessionId,
        name: name.trim(),
        kind,
        command: command.trim() || undefined,
        workingDirectory: workingDirectory.trim() || undefined,
        env: Object.keys(plain).length ? plain : undefined,
        secretEnvKeys: secretEnvKeys.length ? secretEnvKeys : undefined,
        secretEnvValues: Object.keys(secretEnvValues).length ? secretEnvValues : undefined,
        restoreOnLaunch,
      });
      saveProfile(saved);
      notify("Terminal profile saved.", "success");
      onClose();
    } catch (error) { notify(errorMessage(error), "error"); }
    finally { setBusy(false); }
  };

  return <Modal title="Terminal profile" description="Save a reusable command for this workspace." onClose={onClose} footer={<><Button tone="ghost" onClick={onClose}>Cancel</Button><Button tone="primary" busy={busy} disabled={!name.trim() || (kind !== "shell" && !command.trim())} onClick={() => void save()}>Save profile</Button></>}>
    <div className="form-stack"><Field label="Profile name"><input value={name} onChange={(event) => setName(event.target.value)} autoFocus /></Field><Field label="Preset type"><select value={kind} onChange={(event) => setKind(event.target.value as ShellKind)}>{defaultProfiles.map((profile) => <option key={profile.kind} value={profile.kind}>{profile.name}</option>)}</select></Field>{kind !== "shell" && <Field label="Command" hint="Executable and arguments; {{port}} is supported."><input className="mono" value={command} onChange={(event) => setCommand(event.target.value)} placeholder={kind === "claude" ? "claude" : kind === "dev" ? "npm.cmd run dev" : "your-command --flag"} /></Field>}<Field label="Working directory" hint="Optional; defaults to the session workspace."><input value={workingDirectory} onChange={(event) => setWorkingDirectory(event.target.value)} placeholder="Relative or absolute path" /></Field><Field label="Environment" hint="One KEY=value entry per line. PORT is injected automatically."><textarea className="mono env-editor" rows={3} value={plainEnvironment} onChange={(event) => setPlainEnvironment(event.target.value)} placeholder="NODE_ENV=development" /></Field><Field label="Secret environment" hint="Values are stored in Windows Credential Manager, never SQLite. Keep KEY= blank to retain an existing secret."><textarea className="mono env-editor" rows={3} value={secretEnvironment} onChange={(event) => setSecretEnvironment(event.target.value)} placeholder="API_TOKEN=secret-value" /></Field><label className="check-row"><input type="checkbox" checked={restoreOnLaunch} onChange={(event) => setRestoreOnLaunch(event.target.checked)} /><span><strong>Restore on launch</strong><small>Run this profile again in this session when Zard OS starts.</small></span></label></div>
  </Modal>;
}

export function TerminalWorkspace() {
  const tabs = useWorkspace((state) => state.terminalTabs);
  const activeTerminalId = useWorkspace((state) => state.activeTerminalId);
  const profiles = useWorkspace((state) => state.appState?.terminalProfiles ?? emptyProfiles);
  const activeSessionId = useWorkspace((state) => state.activeSessionId);
  const startTerminal = useWorkspace((state) => state.startTerminal);
  const closeTerminal = useWorkspace((state) => state.closeTerminal);
  const setActiveTerminal = useWorkspace((state) => state.setActiveTerminal);
  const markExited = useWorkspace((state) => state.markTerminalExited);
  const notify = useWorkspace((state) => state.notify);
  const [menuOpen, setMenuOpen] = useState(false);
  const [profileDialog, setProfileDialog] = useState(false);
  const sessionTabs = tabs.filter((tab) => tab.sessionId === activeSessionId);
  const visibleActiveId = sessionTabs.some((tab) => tab.terminalId === activeTerminalId) ? activeTerminalId : sessionTabs[0]?.terminalId;
  const allProfiles = [
    ...defaultProfiles.slice(0, 3),
    ...profiles.filter((profile) => profile.sessionId === activeSessionId),
  ];

  useEffect(() => {
    let alive = true;
    let offOutput: (() => void) | undefined;
    let offExit: (() => void) | undefined;
    void client.onTerminalOutput(({ terminalId, data }) => terminals.get(terminalId)?.write(data)).then((off) => { if (alive) offOutput = off; else off(); }).catch((error) => notify(errorMessage(error), "error"));
    void client.onTerminalExit(({ terminalId, code }) => {
      const terminal = terminals.get(terminalId);
      terminal?.writeln(`\r\n\x1b[90m[process exited${code === undefined ? "" : ` with code ${code}`} ]\x1b[0m`);
      markExited(terminalId, code);
    }).then((off) => { if (alive) offExit = off; else off(); }).catch((error) => notify(errorMessage(error), "error"));
    return () => { alive = false; offOutput?.(); offExit?.(); };
  }, [markExited, notify]);

  const openProfile = useCallback(async (profile: TerminalProfile) => {
    setMenuOpen(false);
    await startTerminal(profile);
  }, [startTerminal]);

  return <section className="terminal-workspace">
    <div className="terminal-tabs">
      <div className="terminal-tab-scroll">{sessionTabs.map((tab) => <button key={tab.terminalId} className={`terminal-tab ${tab.terminalId === visibleActiveId ? "active" : ""}`} onClick={() => setActiveTerminal(tab.terminalId)}>{profileIcon(tab.profile.kind)}<span>{tab.title}</span>{tab.exited && <span className="exit-badge">{tab.exitCode ?? "done"}</span>}<span className="tab-close" role="button" aria-label={`Close ${tab.title}`} onClick={(event) => { event.stopPropagation(); void closeTerminal(tab.terminalId); }}><X size={12} /></span></button>)}</div>
      <div className="new-terminal-wrap"><button className="new-terminal" disabled={!activeSessionId} onClick={() => void openProfile(defaultProfiles[0])}><Plus size={14} /> Terminal</button><button className="terminal-menu-toggle" disabled={!activeSessionId} aria-label="Choose terminal profile" onClick={() => setMenuOpen((value) => !value)}><ChevronDown size={13} /></button>{menuOpen && <div className="profile-menu">{allProfiles.map((profile, index) => <button key={`${profile.id ?? profile.kind}-${index}`} onClick={() => void openProfile(profile)}>{profileIcon(profile.kind, 15)}<span><strong>{profile.name}</strong><small>{profile.command || "System default shell"}</small></span>{profile.restoreOnLaunch && <span className="restore-dot" title="Restores on launch" />}</button>)}<div className="menu-divider" /><button onClick={() => { setMenuOpen(false); setProfileDialog(true); }}><Settings2 size={15} /><span><strong>New profile…</strong><small>Save a custom preset</small></span></button></div>}</div>
    </div>
    <div className="terminal-stage">
      {sessionTabs.map((tab) => <TerminalPane key={tab.terminalId} tab={tab} active={tab.terminalId === visibleActiveId} />)}
      {sessionTabs.length === 0 && <div className="terminal-empty"><div className="terminal-empty-glyph"><TerminalSquare size={28} /></div><strong>{activeSessionId ? "No terminal open" : "Select a session"}</strong><span>{activeSessionId ? "Start a shell or choose a saved terminal profile." : "Choose a workspace session from the sidebar to begin."}</span>{activeSessionId && <Button tone="primary" icon={<Shell size={14} />} onClick={() => void openProfile(defaultProfiles[0])}>Open shell</Button>}<kbd>Ctrl Shift T</kbd></div>}
    </div>
    {profileDialog && activeSessionId && <ProfileDialog sessionId={activeSessionId} onClose={() => setProfileDialog(false)} />}
  </section>;
}
