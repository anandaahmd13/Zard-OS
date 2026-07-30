import { useState } from "react";
import { FolderGit2, GitBranch, Link2 } from "lucide-react";
import { client, errorMessage } from "../lib/client";
import { useWorkspace } from "../store/workspace";
import { Button, Field, Modal } from "./ui";

export function ImportProjectDialog({ onClose }: { onClose: () => void }) {
  const [mode, setMode] = useState<"local" | "clone">("local");
  const [path, setPath] = useState("");
  const [url, setUrl] = useState("");
  const [destination, setDestination] = useState("");
  const [busy, setBusy] = useState(false);
  const addProject = useWorkspace((state) => state.addProject);
  const notify = useWorkspace((state) => state.notify);

  const chooseLocal = async () => {
    try {
      const selected = await client.chooseProjectFolder();
      if (typeof selected === "string") setPath(selected);
    } catch (error) { notify(errorMessage(error), "error"); }
  };

  const chooseDestination = async () => {
    try {
      const selected = await client.chooseCloneDestination();
      if (typeof selected === "string") setDestination(selected);
    } catch (error) { notify(errorMessage(error), "error"); }
  };

  const submit = async () => {
    setBusy(true);
    try {
      const project = mode === "local"
        ? await client.registerProject(path)
        : await client.cloneProject(url, destination || undefined);
      addProject(project);
      notify(`${project.name} added to the workspace.`, "success");
      onClose();
    } catch (error) {
      notify(errorMessage(error), "error");
    } finally { setBusy(false); }
  };

  const valid = mode === "local" ? path.trim().length > 0 : url.trim().length > 0;
  return (
    <Modal title="Add project" description="Open an existing folder or clone a Git repository." onClose={onClose} footer={<><Button tone="ghost" onClick={onClose}>Cancel</Button><Button tone="primary" busy={busy} disabled={!valid} onClick={() => void submit()}>{mode === "local" ? "Add project" : "Clone repository"}</Button></>}>
      <div className="segmented">
        <button className={mode === "local" ? "active" : ""} onClick={() => setMode("local")}><FolderGit2 size={15} /> Local folder</button>
        <button className={mode === "clone" ? "active" : ""} onClick={() => setMode("clone")}><GitBranch size={15} /> Clone URL</button>
      </div>
      {mode === "local" ? <div className="form-stack">
        <Field label="Project folder"><div className="input-action"><input value={path} onChange={(event) => setPath(event.target.value)} placeholder="C:\\code\\my-project" autoFocus /><Button onClick={() => void chooseLocal()}>Browse</Button></div></Field>
        <div className="inline-note"><GitBranch size={14} /><span>Folders without Git will be initialized with a local baseline commit so every session can use an isolated worktree.</span></div>
      </div> : <div className="form-stack">
        <Field label="Repository URL"><div className="input-with-icon"><Link2 size={15} /><input value={url} onChange={(event) => setUrl(event.target.value)} placeholder="https://github.com/org/repository.git" autoFocus /></div></Field>
        <Field label="Destination" hint="Leave blank to use the backend default."><div className="input-action"><input value={destination} onChange={(event) => setDestination(event.target.value)} placeholder="Choose a parent folder" /><Button onClick={() => void chooseDestination()}>Browse</Button></div></Field>
      </div>}
    </Modal>
  );
}
