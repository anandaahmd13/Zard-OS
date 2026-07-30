# Zard OS

Zard OS is a Windows-first desktop workspace manager for running multiple isolated sessions of the same project. Each session gets its own Git worktree, branch, development port, terminal tabs, and Git workflow.

## Features

- Register an existing Git repository, initialize a regular folder with a baseline commit, or clone a remote repository.
- Create isolated sessions from new or existing local branches using `git worktree`.
- Allocate an available port automatically or choose one manually; every process receives `PORT` and supports `{{port}}` in commands.
- Run multiple interactive ConPTY terminals for shells, Claude Code, development servers, and custom commands.
- Save session-scoped terminal profiles and optionally restart selected commands when Zard OS launches.
- Store ordinary environment variables in SQLite and secret values in Windows Credential Manager.
- Inspect status and diffs; stage, unstage, commit, fetch, pull, push, merge, rebase, cherry-pick, import/export patches, reset, continue, or abort Git operations.
- Detect conflicts and hand resolution off to the session terminal or an external editor.

## Requirements

- Windows 10/11 with WebView2
- Git for Windows
- Node.js 24+ and npm 12+ for development
- Rust 1.97+ with the MSVC toolchain for development

Claude Code, npm, and other commands must be installed separately and available on `PATH` when their profiles are used.

## Development

```powershell
npm install
npm run tauri dev
```

Quality checks:

```powershell
npm run typecheck
npm run lint
npm test
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
```

Build the Windows installers:

```powershell
npm run tauri build
```

Build artifacts are written below `src-tauri/target/release/bundle/`.

## Data and security

Application metadata is stored in `zard-os.db` inside the Tauri app-data directory. Managed clones and worktrees are stored below the same app-data root. Terminal secret values are stored under the `com.zardos.desktop` service in Windows Credential Manager and are loaded only by the Rust backend while spawning a process. Terminal output is not persisted by default.

Remote VPS/SSH execution, Docker orchestration, an embedded code editor, and an embedded three-way conflict editor are intentionally outside the current MVP.
