import { useEffect, useState } from "react";
import { GitBranch, Network } from "lucide-react";
import { client, errorMessage } from "../lib/client";
import type { Branch, Project } from "../models";
import { useWorkspace } from "../store/workspace";
import { Button, Field, Modal } from "./ui";

export function CreateSessionDialog({ project, onClose }: { project: Project; onClose: () => void }) {
  const [branches, setBranches] = useState<Branch[]>([]);
  const [loadingBranches, setLoadingBranches] = useState(project.isGit);
  const [name, setName] = useState("");
  const [branchMode, setBranchMode] = useState<"existing" | "new">("existing");
  const [branch, setBranch] = useState("");
  const [portMode, setPortMode] = useState<"auto" | "manual">("auto");
  const [port, setPort] = useState("3000");
  const [busy, setBusy] = useState(false);
  const addSession = useWorkspace((state) => state.addSession);
  const notify = useWorkspace((state) => state.notify);

  useEffect(() => {
    if (!project.isGit) return;
    void client.listBranches(project.id).then((items) => {
      setBranches(items);
      setBranch(items.find((item) => item.current)?.name ?? items[0]?.name ?? "");
    }).catch((error) => notify(errorMessage(error), "error")).finally(() => setLoadingBranches(false));
  }, [notify, project.id, project.isGit]);

  const submit = async () => {
    setBusy(true);
    try {
      const allocatedPort = portMode === "auto" ? await client.allocateSessionPort(project.id) : Number(port);
      const session = await client.createSession({ projectId: project.id, name: name.trim(), branch: project.isGit ? branch.trim() : "", createBranch: project.isGit && branchMode === "new", port: allocatedPort });
      addSession(session);
      notify(`Session ${session.name} created on port ${session.port ?? allocatedPort}.`, "success");
      onClose();
    } catch (error) { notify(errorMessage(error), "error"); }
    finally { setBusy(false); }
  };

  const validPort = portMode === "auto" || (Number(port) >= 1 && Number(port) <= 65535);
  const valid = name.trim().length > 0 && validPort && (!project.isGit || branch.trim().length > 0);
  return (
    <Modal title="New session" description={`Create an isolated workspace for ${project.name}.`} onClose={onClose} footer={<><Button tone="ghost" onClick={onClose}>Cancel</Button><Button tone="primary" busy={busy} disabled={!valid || loadingBranches} onClick={() => void submit()}>Create session</Button></>}>
      <div className="form-stack">
        <Field label="Session name" hint="A short label used in the workspace tree."><input value={name} onChange={(event) => setName(event.target.value)} placeholder="feature-auth" autoFocus /></Field>
        {project.isGit && <section className="option-section"><div className="option-title"><GitBranch size={15} /> Branch</div><div className="segmented compact"><button className={branchMode === "existing" ? "active" : ""} onClick={() => setBranchMode("existing")}>Existing</button><button className={branchMode === "new" ? "active" : ""} onClick={() => { setBranchMode("new"); setBranch(""); }}>New branch</button></div>{branchMode === "existing" ? <select value={branch} disabled={loadingBranches} onChange={(event) => setBranch(event.target.value)}><option value="">{loadingBranches ? "Loading branches…" : "Choose branch"}</option>{branches.filter((item) => !item.remote).map((item) => <option value={item.name} key={item.name}>{item.name}{item.current ? " (current)" : ""}</option>)}</select> : <input value={branch} onChange={(event) => setBranch(event.target.value)} placeholder="feature/my-change" />}</section>}
        <section className="option-section"><div className="option-title"><Network size={15} /> Development port</div><div className="segmented compact"><button className={portMode === "auto" ? "active" : ""} onClick={() => setPortMode("auto")}>Auto allocate</button><button className={portMode === "manual" ? "active" : ""} onClick={() => setPortMode("manual")}>Manual</button></div>{portMode === "manual" && <input type="number" min="1" max="65535" value={port} onChange={(event) => setPort(event.target.value)} />}</section>
      </div>
    </Modal>
  );
}
