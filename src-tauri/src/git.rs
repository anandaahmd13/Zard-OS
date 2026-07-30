use crate::error::{ErrorCode, ZardError, ZardResult};
use crate::models::{Branch, GitDiff, GitFile, GitStatus, Project};
use crate::validation::{
    canonical_existing_dir, validate_branch_name, validate_clone_source, validate_display_name,
    validate_git_ref, validate_repo_relative_path,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use uuid::Uuid;

const COMMAND_STDOUT_LIMIT: usize = 1024 * 1024;
const COMMAND_STDERR_LIMIT: usize = 256 * 1024;
const STATUS_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const DIFF_OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
const PATCH_FILE_LIMIT: u64 = 32 * 1024 * 1024;
const MAX_COMMAND_ARGUMENTS: usize = 8192;
const MAX_COMMAND_ARGUMENT_BYTES: usize = 512 * 1024;
const MAX_PATHS: usize = 4096;
const MAX_MESSAGE_BYTES: usize = 128 * 1024;
const MAX_CLONE_SOURCE_BYTES: usize = 16 * 1024;
const TRUNCATED_MARKER: &str = "\n[output truncated]";

/// The branch DTO currently exposed by `models.rs`.
pub type GitBranch = Branch;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommandResult {
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisterProjectRequest {
    pub name: Option<String>,
    pub path: String,
    #[serde(default)]
    pub initialize_git: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneProjectRequest {
    pub name: Option<String>,
    pub remote_url: String,
    pub destination: String,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

impl ResetMode {
    fn flag(self) -> &'static str {
        match self {
            Self::Soft => "--soft",
            Self::Mixed => "--mixed",
            Self::Hard => "--hard",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOperation {
    Merge,
    Rebase,
    CherryPick,
}

#[derive(Debug)]
struct RawCommandOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

/// Register an existing folder. A non-Git folder is returned as a non-Git
/// project unless `initialize_git` is set.
pub fn register_project(request: &RegisterProjectRequest) -> ZardResult<Project> {
    let supplied_path = canonical_existing_dir(&request.path)?;
    let mut is_git = is_git_repository_at(&supplied_path)?;

    if !is_git && request.initialize_git {
        run_checked(&supplied_path, strings(&["init"]), COMMAND_STDOUT_LIMIT)?;
        is_git = true;
    }

    let project_path = if is_git {
        canonical_repository(&supplied_path)?
    } else {
        supplied_path
    };
    build_project(project_path, request.name.as_deref(), is_git)
}

/// Initializes an existing directory and creates a local baseline commit when
/// the repository has no commits yet. The identity is scoped to this one commit
/// and never changes the user's global or repository Git configuration.
pub fn initialize_repository(path: impl AsRef<Path>) -> ZardResult<GitCommandResult> {
    let path = canonical_existing_dir(path)?;
    checked_result(&path, strings(&["init"]))?;

    let head = run_git(
        &path,
        strings(&["rev-parse", "--verify", "HEAD"]),
        64 * 1024,
    )?;
    if head.status.success() {
        return Ok(GitCommandResult {
            stdout: capped_text(&head.stdout, head.stdout_truncated),
            stderr: capped_text(&head.stderr, head.stderr_truncated),
        });
    }

    checked_result(&path, strings(&["add", "--all", "--", "."]))?;
    checked_result_with_args(
        &path,
        vec![
            OsString::from("-c"),
            OsString::from("user.name=Zard OS"),
            OsString::from("-c"),
            OsString::from("user.email=zard-os@local"),
            OsString::from("commit"),
            OsString::from("--allow-empty"),
            OsString::from("--message"),
            OsString::from("Initialize Zard OS project"),
        ],
    )
}

/// Clone into an exact, not-yet-existing destination and return project
/// metadata for the canonical repository root.
pub fn clone_project(request: &CloneProjectRequest) -> ZardResult<Project> {
    let source = validate_clone_source(&request.remote_url)?;
    if source.len() > MAX_CLONE_SOURCE_BYTES {
        return Err(ZardError::invalid_argument("clone source is too long"));
    }
    let destination = safe_new_directory(&request.destination)?;
    let parent = destination
        .parent()
        .ok_or_else(|| ZardError::invalid_path("clone destination has no parent"))?;
    let parent = canonical_existing_dir(parent)?;
    let destination_name = destination
        .file_name()
        .ok_or_else(|| ZardError::invalid_path("clone destination has no directory name"))?;

    let mut args = strings(&["clone"]);
    if let Some(branch) = request.branch.as_deref() {
        args.push(OsString::from("--branch"));
        args.push(OsString::from(validate_git_ref(branch)?));
    }
    args.push(OsString::from("--"));
    args.push(OsString::from(source));
    args.push(destination_name.to_os_string());
    run_checked(&parent, args, COMMAND_STDOUT_LIMIT)?;

    let cloned = canonical_existing_dir(parent.join(destination_name))?;
    build_project(
        canonical_repository(&cloned)?,
        request.name.as_deref(),
        true,
    )
}

/// Resolve a directory to the canonical root of its non-bare working tree.
pub fn canonical_repository(path: impl AsRef<Path>) -> ZardResult<PathBuf> {
    let candidate = canonical_existing_dir(path)?;
    let output = run_checked(
        &candidate,
        strings(&["rev-parse", "--show-toplevel"]),
        64 * 1024,
    )?;
    require_complete(&output, "repository path")?;
    let root = text(&output.stdout).trim().to_owned();
    if root.is_empty() {
        return Err(ZardError::new(
            ErrorCode::Git,
            "Git returned an empty repository path",
        ));
    }
    canonical_existing_dir(root)
}

/// Create a linked worktree. Existing branches are checked out when
/// `checkout_existing_branch` is true; otherwise a branch is created at
/// `base_ref`.
pub fn create_worktree(
    repository: impl AsRef<Path>,
    worktree_path: impl AsRef<Path>,
    branch: &str,
    base_ref: &str,
    checkout_existing_branch: bool,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    let destination = safe_new_path_from(&repository, worktree_path.as_ref())?;
    let branch = validate_branch_name(branch)?;
    let base_ref = validate_git_ref(base_ref)?;

    let mut args = strings(&["worktree", "add"]);
    if !checkout_existing_branch {
        args.push(OsString::from("-b"));
        args.push(OsString::from(branch.clone()));
    }
    args.push(OsString::from("--"));
    args.push(destination.into_os_string());
    args.push(OsString::from(if checkout_existing_branch {
        branch
    } else {
        base_ref
    }));
    checked_result_with_args(&repository, args)
}

/// Ask Git to remove a linked worktree. No filesystem tree is removed directly.
pub fn remove_worktree(
    repository: impl AsRef<Path>,
    worktree_path: impl AsRef<Path>,
    force: bool,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    let worktree = existing_or_missing_path_from(&repository, worktree_path.as_ref())?;
    let mut args = strings(&["worktree", "remove"]);
    if force {
        args.push(OsString::from("--force"));
    }
    args.push(OsString::from("--"));
    args.push(worktree.into_os_string());
    checked_result_with_args(&repository, args)
}

/// List local and remote branches using a machine-readable format.
pub fn list_branches(repository: impl AsRef<Path>) -> ZardResult<Vec<GitBranch>> {
    let repository = canonical_repository(repository)?;
    let output = run_checked(
        &repository,
        strings(&[
            "for-each-ref",
            "--format=%(refname)%00%(HEAD)",
            "refs/heads",
            "refs/remotes",
        ]),
        2 * 1024 * 1024,
    )?;
    require_complete(&output, "branch list")?;
    let mut branches = Vec::new();

    for line in text(&output.stdout).lines() {
        let mut fields = line.trim_end_matches('\r').split('\0');
        let Some(full_name) = fields.next() else {
            continue;
        };
        let current = fields.next().unwrap_or_default() == "*";
        let (name, remote) = if let Some(name) = full_name.strip_prefix("refs/heads/") {
            (name, false)
        } else if let Some(name) = full_name.strip_prefix("refs/remotes/") {
            (name, true)
        } else {
            continue;
        };
        if remote && name.ends_with("/HEAD") {
            continue;
        }
        branches.push(GitBranch {
            name: name.to_owned(),
            current: Some(current),
            remote: Some(remote),
        });
    }
    Ok(branches)
}

/// Parse porcelain v2 status, including branch tracking, conflicts, and active
/// merge/rebase/cherry-pick state.
pub fn status(repository: impl AsRef<Path>) -> ZardResult<GitStatus> {
    let repository = canonical_repository(repository)?;
    let output = run_checked(
        &repository,
        strings(&[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
        ]),
        STATUS_OUTPUT_LIMIT,
    )?;
    require_complete(&output, "Git status")?;
    let (merging, rebasing, cherry_picking) = operation_state(&repository)?;
    parse_status(&text(&output.stdout), merging, rebasing, cherry_picking)
}

pub fn diff(repository: impl AsRef<Path>, path: Option<&str>, staged: bool) -> ZardResult<GitDiff> {
    let repository = canonical_repository(repository)?;
    let mut args = strings(&["diff", "--no-ext-diff", "--no-color"]);
    if staged {
        args.push(OsString::from("--cached"));
    }
    let normalized_path = path.map(validate_repo_relative_path).transpose()?;
    if let Some(path) = normalized_path.as_ref() {
        args.push(OsString::from("--"));
        args.push(path.as_os_str().to_os_string());
    }
    let output = run_checked(&repository, args, DIFF_OUTPUT_LIMIT)?;
    Ok(GitDiff {
        path: normalized_path.map(|path| path.to_string_lossy().into_owned()),
        staged,
        content: capped_text(&output.stdout, output.stdout_truncated),
    })
}

pub fn stage(repository: impl AsRef<Path>, paths: &[String]) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    let mut args = strings(&["add", "--"]);
    args.extend(validated_paths(paths)?);
    checked_result_with_args(&repository, args)
}

pub fn unstage(repository: impl AsRef<Path>, paths: &[String]) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    let mut args = strings(&["reset", "--"]);
    args.extend(validated_paths(paths)?);
    checked_result_with_args(&repository, args)
}

pub fn commit(repository: impl AsRef<Path>, message: &str) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    checked_result_with_args(
        &repository,
        vec![
            OsString::from("commit"),
            OsString::from("--message"),
            OsString::from(validate_commit_message(message)?),
        ],
    )
}

/// Export the current working-tree or staged binary diff to a new patch file.
pub fn export_patch(
    repository: impl AsRef<Path>,
    output_path: impl AsRef<Path>,
    staged: bool,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    let output_path = safe_output_file_from(&repository, output_path.as_ref())?;
    let mut args = strings(&["diff", "--binary", "--no-ext-diff", "--no-color"]);
    if staged {
        args.push(OsString::from("--cached"));
    }
    let output = run_checked(&repository, args, PATCH_FILE_LIMIT as usize)?;
    if output.stdout_truncated {
        return Err(ZardError::new(
            ErrorCode::Git,
            format!("patch exceeds the {PATCH_FILE_LIMIT} byte export limit"),
        ));
    }

    let parent = output_path
        .parent()
        .ok_or_else(|| ZardError::invalid_path("patch path has no parent"))?;
    let temporary = parent.join(format!(".zard-patch-{}.tmp", Uuid::new_v4()));
    let write_result = (|| -> ZardResult<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&output.stdout)?;
        file.sync_all()?;
        fs::rename(&temporary, &output_path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result?;

    Ok(GitCommandResult {
        stdout: String::new(),
        stderr: capped_text(&output.stderr, output.stderr_truncated),
    })
}

/// Apply a bounded existing patch. Git's unsafe-path protection remains on.
pub fn import_patch(
    repository: impl AsRef<Path>,
    patch_path: impl AsRef<Path>,
    stage_changes: bool,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    let patch = existing_file_from(&repository, patch_path.as_ref())?;
    if fs::metadata(&patch)?.len() > PATCH_FILE_LIMIT {
        return Err(ZardError::invalid_argument(format!(
            "patch exceeds the {PATCH_FILE_LIMIT} byte import limit"
        )));
    }
    let mut args = strings(&["apply"]);
    if stage_changes {
        args.push(OsString::from("--index"));
    }
    args.push(OsString::from("--"));
    args.push(patch.into_os_string());
    checked_result_with_args(&repository, args)
}

pub fn reset(
    repository: impl AsRef<Path>,
    target: &str,
    mode: ResetMode,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    checked_result_with_args(
        &repository,
        vec![
            OsString::from("reset"),
            OsString::from(mode.flag()),
            OsString::from(validate_git_ref(target)?),
        ],
    )
}

pub fn fetch(repository: impl AsRef<Path>, remote: Option<&str>) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    let mut args = strings(&["fetch", "--prune"]);
    if let Some(remote) = remote {
        args.push(OsString::from("--"));
        args.push(OsString::from(validate_remote_name(remote)?));
    }
    checked_result_with_args(&repository, args)
}

pub fn pull(
    repository: impl AsRef<Path>,
    remote: Option<&str>,
    branch: Option<&str>,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    let mut args = strings(&["pull", "--ff-only"]);
    match (remote, branch) {
        (None, None) => {}
        (Some(remote), branch) => {
            args.push(OsString::from("--"));
            args.push(OsString::from(validate_remote_name(remote)?));
            if let Some(branch) = branch {
                args.push(OsString::from(validate_git_ref(branch)?));
            }
        }
        (None, Some(_)) => {
            return Err(ZardError::invalid_argument(
                "a pull branch requires a remote",
            ));
        }
    }
    checked_result_with_args(&repository, args)
}

pub fn push(
    repository: impl AsRef<Path>,
    remote: Option<&str>,
    branch: Option<&str>,
    set_upstream: bool,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    if set_upstream && (remote.is_none() || branch.is_none()) {
        return Err(ZardError::invalid_argument(
            "setting an upstream requires both a remote and branch",
        ));
    }
    let mut args = strings(&["push"]);
    if set_upstream {
        args.push(OsString::from("--set-upstream"));
    }
    match (remote, branch) {
        (None, None) => {}
        (Some(remote), branch) => {
            args.push(OsString::from("--"));
            args.push(OsString::from(validate_remote_name(remote)?));
            if let Some(branch) = branch {
                args.push(OsString::from(validate_git_ref(branch)?));
            }
        }
        (None, Some(_)) => {
            return Err(ZardError::invalid_argument(
                "a push branch requires a remote",
            ));
        }
    }
    checked_result_with_args(&repository, args)
}

pub fn merge(repository: impl AsRef<Path>, target: &str) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    checked_result_with_args(
        &repository,
        vec![
            OsString::from("merge"),
            OsString::from("--no-edit"),
            OsString::from("--"),
            OsString::from(validate_git_ref(target)?),
        ],
    )
}

pub fn rebase(repository: impl AsRef<Path>, target: &str) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    checked_result_with_args(
        &repository,
        vec![
            OsString::from("rebase"),
            OsString::from("--"),
            OsString::from(validate_git_ref(target)?),
        ],
    )
}

pub fn cherry_pick(repository: impl AsRef<Path>, target: &str) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    checked_result_with_args(
        &repository,
        vec![
            OsString::from("cherry-pick"),
            OsString::from("--"),
            OsString::from(validate_git_ref(target)?),
        ],
    )
}

pub fn continue_operation(
    repository: impl AsRef<Path>,
    operation: GitOperation,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    checked_result(
        &repository,
        strings(&[operation_subcommand(operation), "--continue"]),
    )
}

pub fn abort_operation(
    repository: impl AsRef<Path>,
    operation: GitOperation,
) -> ZardResult<GitCommandResult> {
    let repository = canonical_repository(repository)?;
    checked_result(
        &repository,
        strings(&[operation_subcommand(operation), "--abort"]),
    )
}

fn operation_subcommand(operation: GitOperation) -> &'static str {
    match operation {
        GitOperation::Merge => "merge",
        GitOperation::Rebase => "rebase",
        GitOperation::CherryPick => "cherry-pick",
    }
}

fn build_project(path: PathBuf, name: Option<&str>, is_git: bool) -> ZardResult<Project> {
    let inferred_name = path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| ZardError::invalid_path("project folder has no valid name"))?;
    Ok(Project {
        id: Uuid::new_v4().to_string(),
        name: validate_display_name(name.unwrap_or(inferred_name), "project name")?,
        path: path.to_string_lossy().into_owned(),
        is_git,
        remote_url: if is_git { origin_url(&path)? } else { None },
        sessions: Vec::new(),
    })
}

fn origin_url(repository: &Path) -> ZardResult<Option<String>> {
    let output = run_git(
        repository,
        strings(&["remote", "get-url", "--", "origin"]),
        64 * 1024,
    )?;
    if !output.status.success() {
        return Ok(None);
    }
    require_complete(&output, "origin URL")?;
    Ok(nonempty(text(&output.stdout).trim()))
}

fn is_git_repository_at(path: &Path) -> ZardResult<bool> {
    let output = run_git(
        path,
        strings(&["rev-parse", "--is-inside-work-tree"]),
        64 * 1024,
    )?;
    Ok(output.status.success() && text(&output.stdout).trim() == "true")
}

fn operation_state(repository: &Path) -> ZardResult<(bool, bool, bool)> {
    let output = run_checked(
        repository,
        strings(&["rev-parse", "--absolute-git-dir"]),
        64 * 1024,
    )?;
    require_complete(&output, "Git directory")?;
    let raw_path = text(&output.stdout).trim().to_owned();
    if raw_path.is_empty() {
        return Err(ZardError::new(
            ErrorCode::Git,
            "Git returned an empty metadata path",
        ));
    }
    let git_dir = canonical_existing_dir(raw_path)?;
    Ok((
        git_dir.join("MERGE_HEAD").is_file(),
        git_dir.join("rebase-merge").is_dir() || git_dir.join("rebase-apply").is_dir(),
        git_dir.join("CHERRY_PICK_HEAD").is_file(),
    ))
}

fn parse_status(
    output: &str,
    merging: bool,
    rebasing: bool,
    cherry_picking: bool,
) -> ZardResult<GitStatus> {
    let records = status_records(output);
    let mut branch = None;
    let mut upstream = None;
    let mut ahead = 0;
    let mut behind = 0;
    let mut files = Vec::new();
    let mut index = 0;

    while index < records.len() {
        let record = records[index].as_str();
        if let Some(value) = record.strip_prefix("# branch.head ") {
            branch = nonempty(value);
        } else if let Some(value) = record.strip_prefix("# branch.upstream ") {
            upstream = nonempty(value);
        } else if let Some(value) = record.strip_prefix("# branch.ab ") {
            for part in value.split_whitespace() {
                if let Some(value) = part.strip_prefix('+') {
                    ahead = value.parse().unwrap_or(0);
                } else if let Some(value) = part.strip_prefix('-') {
                    behind = value.parse().unwrap_or(0);
                }
            }
        } else if let Some(path) = record.strip_prefix("? ") {
            files.push(git_file(path, "untracked", false, false));
        } else if record.starts_with("1 ") {
            let fields: Vec<&str> = record.splitn(9, ' ').collect();
            if fields.len() == 9 {
                push_xy_files(&mut files, fields[8], fields[1]);
            }
        } else if record.starts_with("2 ") {
            let fields: Vec<&str> = record.splitn(10, ' ').collect();
            if fields.len() == 10 {
                push_xy_files(&mut files, fields[9], fields[1]);
                // Porcelain v2 emits the original rename path as the next NUL record.
                index += 1;
            }
        } else if record.starts_with("u ") {
            let fields: Vec<&str> = record.splitn(11, ' ').collect();
            if fields.len() == 11 {
                files.push(git_file(fields[10], "conflicted", false, true));
            }
        }
        index += 1;
    }

    Ok(GitStatus {
        branch: branch.unwrap_or_else(|| "(detached)".to_owned()),
        upstream,
        ahead,
        behind,
        files,
        merging: merging.then_some(true),
        rebasing: rebasing.then_some(true),
        cherry_picking: cherry_picking.then_some(true),
    })
}

fn status_records(output: &str) -> Vec<String> {
    let mut records = Vec::new();
    for chunk in output.split('\0').filter(|chunk| !chunk.is_empty()) {
        // Some Git versions leave branch headers line-delimited with -z. Peel
        // off only leading header lines; the remainder is a file record whose
        // path may legitimately contain newlines.
        let mut remainder = chunk;
        while remainder.starts_with("# ") {
            if let Some(newline) = remainder.find('\n') {
                records.push(remainder[..newline].trim_end_matches('\r').to_owned());
                remainder = &remainder[newline + 1..];
            } else {
                records.push(remainder.trim_end_matches('\r').to_owned());
                remainder = "";
            }
        }
        if !remainder.is_empty() {
            records.push(remainder.trim_end_matches('\r').to_owned());
        }
    }
    records
}

fn push_xy_files(files: &mut Vec<GitFile>, path: &str, xy: &str) {
    let mut chars = xy.chars();
    let index = chars.next().and_then(status_name);
    let worktree = chars.next().and_then(status_name);
    if index == Some("conflicted") || worktree == Some("conflicted") {
        files.push(git_file(path, "conflicted", false, true));
        return;
    }
    if let Some(status) = index {
        files.push(git_file(path, status, true, false));
    }
    if let Some(status) = worktree {
        files.push(git_file(path, status, false, false));
    }
}

fn status_name(value: char) -> Option<&'static str> {
    match value {
        '.' | ' ' => None,
        'A' => Some("added"),
        'M' | 'T' => Some("modified"),
        'D' => Some("deleted"),
        'R' => Some("renamed"),
        'C' => Some("copied"),
        'U' => Some("conflicted"),
        _ => Some("modified"),
    }
}

fn git_file(path: &str, status: &str, staged: bool, conflicted: bool) -> GitFile {
    GitFile {
        path: path.to_owned(),
        status: status.to_owned(),
        staged,
        conflicted: conflicted.then_some(true),
        additions: None,
        deletions: None,
    }
}

fn validated_paths(paths: &[String]) -> ZardResult<Vec<OsString>> {
    if paths.is_empty() {
        return Err(ZardError::invalid_argument("at least one path is required"));
    }
    if paths.len() > MAX_PATHS {
        return Err(ZardError::invalid_argument("too many paths"));
    }
    paths
        .iter()
        .map(|path| validate_repo_relative_path(path).map(PathBuf::into_os_string))
        .collect()
}

fn validate_commit_message(message: &str) -> ZardResult<String> {
    let message = message.trim();
    if message.is_empty() {
        return Err(ZardError::invalid_argument(
            "commit message cannot be empty",
        ));
    }
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(ZardError::invalid_argument("commit message is too long"));
    }
    if message
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(ZardError::invalid_argument(
            "commit message contains unsupported control characters",
        ));
    }
    Ok(message.to_owned())
}

fn validate_remote_name(value: &str) -> ZardResult<String> {
    let value = validate_git_ref(value)?;
    if value.contains('/') || value.contains('^') || value.contains('~') {
        return Err(ZardError::invalid_argument("invalid Git remote name"));
    }
    Ok(value)
}

fn safe_new_directory(path: impl AsRef<Path>) -> ZardResult<PathBuf> {
    let supplied = path.as_ref();
    if supplied.as_os_str().is_empty() {
        return Err(ZardError::invalid_path("destination path is empty"));
    }
    if supplied.exists() {
        return Err(ZardError::new(
            ErrorCode::AlreadyExists,
            format!("{} already exists", supplied.display()),
        ));
    }
    if supplied
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(ZardError::invalid_path("destination cannot contain '..'"));
    }
    let name = supplied
        .file_name()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ZardError::invalid_path("destination has no directory name"))?;
    let parent = supplied
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(canonical_existing_dir(parent)?.join(name))
}

fn safe_new_path_from(base: &Path, supplied: &Path) -> ZardResult<PathBuf> {
    safe_new_directory(resolve_from(base, supplied)?)
}

fn existing_or_missing_path_from(base: &Path, supplied: &Path) -> ZardResult<PathBuf> {
    let resolved = resolve_from(base, supplied)?;
    if resolved.exists() {
        canonical_existing_dir(resolved)
    } else {
        safe_new_directory(resolved)
    }
}

fn existing_file_from(base: &Path, supplied: &Path) -> ZardResult<PathBuf> {
    let resolved = resolve_from(base, supplied)?;
    let canonical = dunce::canonicalize(&resolved)
        .map_err(|error| ZardError::invalid_path(format!("{}: {error}", resolved.display())))?;
    if !canonical.is_file() {
        return Err(ZardError::invalid_path(format!(
            "{} is not a file",
            resolved.display()
        )));
    }
    Ok(canonical)
}

fn safe_output_file_from(base: &Path, supplied: &Path) -> ZardResult<PathBuf> {
    let resolved = resolve_from(base, supplied)?;
    if resolved.exists() {
        return Err(ZardError::new(
            ErrorCode::AlreadyExists,
            format!("{} already exists", resolved.display()),
        ));
    }
    let name = resolved
        .file_name()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ZardError::invalid_path("output path has no file name"))?;
    let parent = resolved
        .parent()
        .ok_or_else(|| ZardError::invalid_path("output path has no parent"))?;
    Ok(canonical_existing_dir(parent)?.join(name))
}

fn resolve_from(base: &Path, supplied: &Path) -> ZardResult<PathBuf> {
    if supplied.as_os_str().is_empty() {
        return Err(ZardError::invalid_path("path is empty"));
    }
    if supplied
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(ZardError::invalid_path("path traversal is not allowed"));
    }
    Ok(if supplied.is_absolute() {
        supplied.to_path_buf()
    } else {
        base.join(supplied)
    })
}

fn checked_result(repository: &Path, args: Vec<OsString>) -> ZardResult<GitCommandResult> {
    checked_result_with_args(repository, args)
}

fn checked_result_with_args(
    repository: &Path,
    args: Vec<OsString>,
) -> ZardResult<GitCommandResult> {
    let output = run_checked(repository, args, COMMAND_STDOUT_LIMIT)?;
    Ok(GitCommandResult {
        stdout: capped_text(&output.stdout, output.stdout_truncated),
        stderr: capped_text(&output.stderr, output.stderr_truncated),
    })
}

fn run_checked(
    repository: &Path,
    args: Vec<OsString>,
    stdout_limit: usize,
) -> ZardResult<RawCommandOutput> {
    let argument_count = args.len();
    let output = run_git(repository, args, stdout_limit)?;
    if output.status.success() {
        return Ok(output);
    }
    let placeholders = vec![String::new(); argument_count];
    Err(ZardError::command_failure(
        "git",
        &placeholders,
        output.status.code(),
        &capped_text(&output.stderr, output.stderr_truncated),
    ))
}

fn run_git(
    repository: &Path,
    args: Vec<OsString>,
    stdout_limit: usize,
) -> ZardResult<RawCommandOutput> {
    validate_argument_budget(&args)?;
    let current_dir = canonical_existing_dir(repository)?;
    let mut command = Command::new("git");
    command
        .arg("--no-pager")
        .args(&args)
        .current_dir(current_dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().map_err(|error| {
        ZardError::new(ErrorCode::Git, "failed to start Git").with_details(json!({
            "kind": format!("{:?}", error.kind()),
            "message": error.to_string(),
        }))
    })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ZardError::new(ErrorCode::Internal, "Git stdout was unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ZardError::new(ErrorCode::Internal, "Git stderr was unavailable"))?;

    let stdout_reader = thread::spawn(move || read_capped(stdout, stdout_limit));
    let stderr_reader = thread::spawn(move || read_capped(stderr, COMMAND_STDERR_LIMIT));
    let status = child.wait()?;
    let (stdout, stdout_truncated) = stdout_reader
        .join()
        .map_err(|_| ZardError::new(ErrorCode::Internal, "Git stdout reader failed"))??;
    let (stderr, stderr_truncated) = stderr_reader
        .join()
        .map_err(|_| ZardError::new(ErrorCode::Internal, "Git stderr reader failed"))??;

    Ok(RawCommandOutput {
        status,
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
    })
}

fn read_capped<R: Read>(mut reader: R, limit: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut output = Vec::with_capacity(limit.min(64 * 1024));
    let mut buffer = [0_u8; 8192];
    let mut truncated = false;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let remaining = limit.saturating_sub(output.len());
        let retained = remaining.min(count);
        output.extend_from_slice(&buffer[..retained]);
        if retained < count {
            truncated = true;
        }
    }
    Ok((output, truncated))
}

fn validate_argument_budget(args: &[OsString]) -> ZardResult<()> {
    if args.len() > MAX_COMMAND_ARGUMENTS {
        return Err(ZardError::invalid_argument("too many Git arguments"));
    }
    let bytes = args.iter().try_fold(0_usize, |total, argument| {
        total.checked_add(argument.to_string_lossy().len())
    });
    if bytes.is_none() || bytes.unwrap_or(usize::MAX) > MAX_COMMAND_ARGUMENT_BYTES {
        return Err(ZardError::invalid_argument("Git arguments are too large"));
    }
    Ok(())
}

fn require_complete(output: &RawCommandOutput, description: &str) -> ZardResult<()> {
    if output.stdout_truncated {
        Err(ZardError::new(
            ErrorCode::Git,
            format!("{description} exceeded the output limit"),
        ))
    } else {
        Ok(())
    }
}

fn strings(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn capped_text(bytes: &[u8], truncated: bool) -> String {
    let mut value = text(bytes);
    if truncated {
        value.push_str(TRUNCATED_MARKER);
    }
    value
}

fn nonempty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_v2_status() {
        let input = concat!(
            "# branch.oid abc\0",
            "# branch.head main\0",
            "# branch.upstream origin/main\0",
            "# branch.ab +2 -3\0",
            "1 M. N... 100644 100644 100644 abc def src/lib.rs\0",
            "? new file.txt\0",
            "2 R. N... 100644 100644 100644 abc def R100 moved.rs\0old.rs\0",
        );
        let parsed = parse_status(input, false, false, false).unwrap();
        assert_eq!(parsed.branch, "main");
        assert_eq!(parsed.upstream.as_deref(), Some("origin/main"));
        assert_eq!((parsed.ahead, parsed.behind), (2, 3));
        assert_eq!(parsed.files.len(), 3);
        assert_eq!(parsed.files[2].path, "moved.rs");
        assert_eq!(parsed.files[2].status, "renamed");
        assert!(parsed.files[2].staged);
    }

    #[test]
    fn splits_index_and_worktree_changes() {
        let parsed = parse_status(
            concat!(
                "# branch.head main\0",
                "1 MM N... 100644 100644 100644 abc def file.rs\0"
            ),
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(parsed.files.len(), 2);
        assert!(parsed.files[0].staged);
        assert!(!parsed.files[1].staged);
    }

    #[test]
    fn rejects_empty_path_sets() {
        assert!(validated_paths(&[]).is_err());
    }

    #[test]
    fn initializes_repository_and_creates_isolated_worktree() {
        let root = std::env::temp_dir().join(format!("zard-os-git-smoke-{}", Uuid::new_v4()));
        let repository = root.join("base");
        let worktree = root.join("worktree");
        fs::create_dir_all(&repository).unwrap();
        fs::write(repository.join("README.md"), "# smoke\n").unwrap();

        let result = (|| -> ZardResult<()> {
            initialize_repository(&repository)?;
            create_worktree(&repository, &worktree, "feature/zard-smoke", "HEAD", false)?;
            assert_eq!(
                fs::read_to_string(worktree.join("README.md"))?.trim_end(),
                "# smoke"
            );
            assert_eq!(status(&worktree)?.branch, "feature/zard-smoke");
            remove_worktree(&repository, &worktree, true)?;
            Ok(())
        })();

        let _ = fs::remove_dir_all(&root);
        result.unwrap();
    }
}
