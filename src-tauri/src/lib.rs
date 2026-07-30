mod db;
mod error;
mod git;
mod models;
mod secrets;
mod terminal;
mod validation;

use crate::{
    db::Database,
    error::{ErrorCode, ZardError, ZardResult},
    git::{CloneProjectRequest, GitOperation, RegisterProjectRequest, ResetMode},
    models::{
        AppStateDto, Branch, CreateSessionInput, GitActionOptions, GitDiff, GitStatus, Project,
        Session, SpawnTerminalInput, SpawnTerminalResult, TerminalProfile,
    },
    terminal::TerminalManager,
    validation::{
        allocate_available_port, canonical_existing_dir, port_is_available, validate_display_name,
        validate_identifier, validate_port,
    },
};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

/// Shared application state managed by Tauri. Persisted data lives in SQLite;
/// live PTYs intentionally remain process-local and are not resurrected after a
/// crash. Persisted terminal profiles are startup-safe definitions only.
pub struct AppState {
    database: Database,
    terminals: TerminalManager,
    workspaces_dir: PathBuf,
    clones_dir: PathBuf,
}

fn validate_id(value: &str, label: &str) -> ZardResult<()> {
    validate_identifier(value, label)
}

fn project_for_session(state: &AppState, session_id: &str) -> ZardResult<(Session, Project)> {
    validate_id(session_id, "session id")?;
    let session = state.database.get_session(session_id)?;
    let project = state.database.get_project(&session.project_id)?;
    Ok((session, project))
}

fn repository_path(project: &Project, session: &Session) -> ZardResult<PathBuf> {
    if !project.is_git {
        return Err(ZardError::new(
            ErrorCode::Unsupported,
            "Git is unavailable for this project",
        ));
    }
    canonical_existing_dir(&session.path)
}

fn inferred_clone_name(url: &str) -> ZardResult<String> {
    let value = url.trim().trim_end_matches('/').trim_end_matches('\\');
    let name = value
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or_default()
        .strip_suffix(".git")
        .unwrap_or_else(|| value.rsplit(['/', '\\', ':']).next().unwrap_or_default());
    let name = validate_display_name(name, "repository name")?;
    if name == "." || name == ".." {
        return Err(ZardError::invalid_argument("invalid repository name"));
    }
    Ok(name)
}

fn now_string() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string()
}

#[tauri::command]
fn get_app_state(state: State<'_, AppState>) -> ZardResult<AppStateDto> {
    let projects = state.database.list_projects()?;
    let terminal_profiles = state.database.list_profiles()?;
    Ok(AppStateDto {
        active_project_id: projects.first().map(|project| project.id.clone()),
        active_session_id: projects
            .iter()
            .flat_map(|project| project.sessions.iter())
            .next()
            .map(|session| session.id.clone()),
        projects,
        terminal_profiles,
    })
}

#[tauri::command(rename_all = "camelCase")]
fn register_project(state: State<'_, AppState>, path: String) -> ZardResult<Project> {
    let supplied_path = canonical_existing_dir(path)?;
    let path = match git::canonical_repository(&supplied_path) {
        Ok(repository) => repository,
        Err(_) => {
            git::initialize_repository(&supplied_path)?;
            git::canonical_repository(&supplied_path)?
        }
    };
    if let Some(project) = state
        .database
        .find_project_by_path(&path.to_string_lossy())?
    {
        return Ok(project);
    }
    let request = RegisterProjectRequest {
        name: None,
        path: path.to_string_lossy().into_owned(),
        initialize_git: false,
    };
    let project = git::register_project(&request)?;
    state.database.insert_project(&project)
}

#[tauri::command(rename_all = "camelCase")]
fn clone_project(
    state: State<'_, AppState>,
    url: String,
    destination: Option<String>,
) -> ZardResult<Project> {
    let name = inferred_clone_name(&url)?;
    let parent = match destination {
        Some(path) if !path.trim().is_empty() => canonical_existing_dir(path)?,
        _ => state.clones_dir.clone(),
    };
    let destination = parent.join(&name);
    let request = CloneProjectRequest {
        name: Some(name),
        remote_url: url,
        destination: destination.to_string_lossy().into_owned(),
        branch: None,
    };
    let project = git::clone_project(&request)?;
    if let Err(error) = state.database.insert_project(&project) {
        let _ = fs::remove_dir_all(&project.path);
        return Err(error);
    }
    Ok(project)
}

#[tauri::command(rename_all = "camelCase")]
fn list_branches(state: State<'_, AppState>, project_id: String) -> ZardResult<Vec<Branch>> {
    validate_id(&project_id, "project id")?;
    let project = state.database.get_project(&project_id)?;
    if !project.is_git {
        return Ok(Vec::new());
    }
    git::list_branches(&project.path)
}

#[tauri::command]
fn create_session(state: State<'_, AppState>, input: CreateSessionInput) -> ZardResult<Session> {
    validate_id(&input.project_id, "project id")?;
    let project = state.database.get_project(&input.project_id)?;
    let name = validate_display_name(&input.name, "session name")?;
    let port = validate_port(input.port)?;
    if state.database.list_allocated_ports()?.contains(&port) || !port_is_available(port) {
        return Err(ZardError::conflict(format!("port {port} is unavailable")));
    }

    let id = Uuid::new_v4().to_string();
    let (path, branch) = if project.is_git {
        let branch = validation::validate_branch_name(&input.branch)?;
        let path = state.workspaces_dir.join(&project.id).join(&id);
        fs::create_dir_all(
            path.parent()
                .ok_or_else(|| ZardError::invalid_path("worktree has no parent directory"))?,
        )?;
        git::create_worktree(&project.path, &path, &branch, "HEAD", !input.create_branch)?;
        (path, Some(branch))
    } else {
        (canonical_existing_dir(&project.path)?, None)
    };

    let session = Session {
        id,
        project_id: project.id,
        name,
        path: path.to_string_lossy().into_owned(),
        branch,
        port: Some(port),
        status: "stopped".to_owned(),
        created_at: Some(now_string()),
    };
    if let Err(error) = state.database.insert_session(&session) {
        if project.is_git {
            let _ = git::remove_worktree(&project.path, &session.path, true);
        }
        return Err(error);
    }
    Ok(session)
}

#[tauri::command(rename_all = "camelCase")]
fn delete_session(state: State<'_, AppState>, session_id: String) -> ZardResult<()> {
    let (session, project) = project_for_session(&state, &session_id)?;
    if project.is_git && Path::new(&session.path).exists() {
        git::remove_worktree(&project.path, &session.path, false)?;
    }
    state.database.delete_session(&session_id)
}

#[tauri::command(rename_all = "camelCase")]
fn allocate_session_port(state: State<'_, AppState>, project_id: String) -> ZardResult<u16> {
    validate_id(&project_id, "project id")?;
    state.database.get_project(&project_id)?;
    let used = state.database.list_allocated_ports()?;
    allocate_available_port(&used, 3000)
}

fn validate_env_key_name(key: &str) -> ZardResult<()> {
    let mut chars = key.chars();
    let valid_first = chars
        .next()
        .is_some_and(|character| character == '_' || character.is_ascii_alphabetic());
    if !valid_first
        || key.len() > 128
        || !chars.all(|character| character == '_' || character.is_ascii_alphanumeric())
    {
        return Err(ZardError::invalid_argument(format!(
            "invalid environment variable name '{key}'"
        )));
    }
    Ok(())
}

#[tauri::command]
fn save_terminal_profile(
    state: State<'_, AppState>,
    mut profile: TerminalProfile,
) -> ZardResult<TerminalProfile> {
    profile.name = validate_display_name(&profile.name, "terminal profile name")?;
    let session_id = profile
        .session_id
        .as_deref()
        .ok_or_else(|| ZardError::invalid_argument("terminal profile session is required"))?;
    validate_id(session_id, "session id")?;
    state.database.get_session(session_id)?;

    let previous = match profile.id.as_deref() {
        Some(id) => {
            validate_id(id, "terminal profile id")?;
            Some(state.database.get_profile(id)?)
        }
        None => {
            profile.id = Some(Uuid::new_v4().to_string());
            None
        }
    };
    if !matches!(profile.kind.as_str(), "shell" | "claude" | "dev" | "custom") {
        return Err(ZardError::invalid_argument("invalid terminal profile kind"));
    }

    let profile_id = profile
        .id
        .as_deref()
        .ok_or_else(|| ZardError::new(ErrorCode::Internal, "profile id was not assigned"))?;
    let ordinary_keys = profile
        .env
        .as_ref()
        .map(|values| values.keys().cloned().collect::<BTreeSet<_>>())
        .unwrap_or_default();
    for key in &ordinary_keys {
        validate_env_key_name(key)?;
    }

    let supplied_secrets = profile.secret_env_values.take().unwrap_or_default();
    let mut secret_keys = profile
        .secret_env_keys
        .take()
        .unwrap_or_default()
        .into_iter()
        .collect::<BTreeSet<_>>();
    secret_keys.extend(supplied_secrets.keys().cloned());
    for key in &secret_keys {
        validate_env_key_name(key)?;
        if ordinary_keys.contains(key) {
            return Err(ZardError::invalid_argument(format!(
                "environment variable '{key}' cannot be both plain and secret"
            )));
        }
    }

    let previous_keys = previous
        .as_ref()
        .and_then(|value| value.secret_env_keys.as_ref())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .collect::<BTreeSet<_>>();
    for key in secret_keys.difference(&previous_keys) {
        if !supplied_secrets.contains_key(key) {
            return Err(ZardError::invalid_argument(format!(
                "a value is required for new secret '{key}'"
            )));
        }
    }
    for (key, value) in &supplied_secrets {
        if value.contains('\0') {
            return Err(ZardError::invalid_argument(format!(
                "secret '{key}' cannot contain NUL"
            )));
        }
        secrets::set(profile_id, key, value)?;
    }
    for key in previous_keys.difference(&secret_keys) {
        secrets::delete(profile_id, key)?;
    }

    profile.secret_env_keys = (!secret_keys.is_empty()).then(|| secret_keys.into_iter().collect());
    profile.secret_env_values = None;
    state.database.save_terminal_profile(&profile)
}

#[tauri::command]
fn spawn_terminal(
    app: AppHandle,
    state: State<'_, AppState>,
    input: SpawnTerminalInput,
) -> ZardResult<SpawnTerminalResult> {
    let (session, project) = project_for_session(&state, &input.session_id)?;
    let mut profile = if let Some(profile_id) = input.profile.id.as_deref() {
        validate_id(profile_id, "terminal profile id")?;
        state.database.get_profile(profile_id)?
    } else {
        if input.profile.secret_env_values.is_some() || input.profile.secret_env_keys.is_some() {
            return Err(ZardError::invalid_argument(
                "secrets require a saved terminal profile",
            ));
        }
        input.profile
    };
    if profile
        .session_id
        .as_deref()
        .is_some_and(|profile_session| profile_session != session.id)
    {
        return Err(ZardError::conflict(
            "terminal profile belongs to a different session",
        ));
    }

    if let Some(profile_id) = profile.id.as_deref() {
        let mut environment = profile.env.take().unwrap_or_default();
        for key in profile.secret_env_keys.as_ref().into_iter().flatten() {
            environment.insert(key.clone(), secrets::get(profile_id, key)?);
        }
        profile.env = (!environment.is_empty()).then_some(environment);
    }
    profile.secret_env_values = None;

    let context = db::TemplateContext {
        project_path: project.path,
        session_path: session.path,
        session_id: session.id,
        port: session.port,
    };
    state.terminals.spawn(&app, profile, context)
}

#[tauri::command(rename_all = "camelCase")]
fn write_terminal(state: State<'_, AppState>, terminal_id: String, data: String) -> ZardResult<()> {
    validate_id(&terminal_id, "terminal id")?;
    state.terminals.write(&terminal_id, &data)
}

#[tauri::command(rename_all = "camelCase")]
fn resize_terminal(
    state: State<'_, AppState>,
    terminal_id: String,
    cols: u16,
    rows: u16,
) -> ZardResult<()> {
    validate_id(&terminal_id, "terminal id")?;
    state.terminals.resize(&terminal_id, rows, cols)
}

#[tauri::command(rename_all = "camelCase")]
fn close_terminal(state: State<'_, AppState>, terminal_id: String) -> ZardResult<()> {
    validate_id(&terminal_id, "terminal id")?;
    state.terminals.kill(&terminal_id)
}

#[tauri::command(rename_all = "camelCase")]
fn git_status(state: State<'_, AppState>, session_id: String) -> ZardResult<GitStatus> {
    let (session, project) = project_for_session(&state, &session_id)?;
    git::status(repository_path(&project, &session)?)
}

#[tauri::command(rename_all = "camelCase")]
fn git_diff(
    state: State<'_, AppState>,
    session_id: String,
    path: Option<String>,
    staged: bool,
) -> ZardResult<GitDiff> {
    let (session, project) = project_for_session(&state, &session_id)?;
    git::diff(
        repository_path(&project, &session)?,
        path.as_deref(),
        staged,
    )
}

fn active_operation(status: &GitStatus) -> ZardResult<GitOperation> {
    if status.merging.unwrap_or(false) {
        Ok(GitOperation::Merge)
    } else if status.rebasing.unwrap_or(false) {
        Ok(GitOperation::Rebase)
    } else if status.cherry_picking.unwrap_or(false) {
        Ok(GitOperation::CherryPick)
    } else {
        Err(ZardError::conflict(
            "no merge, rebase, or cherry-pick is in progress",
        ))
    }
}

#[tauri::command(rename_all = "camelCase")]
fn git_action(
    state: State<'_, AppState>,
    session_id: String,
    action: String,
    options: GitActionOptions,
) -> ZardResult<()> {
    let (session, project) = project_for_session(&state, &session_id)?;
    let repository = repository_path(&project, &session)?;
    match action.as_str() {
        "stage" => {
            git::stage(&repository, &options.paths)?;
        }
        "unstage" => {
            git::unstage(&repository, &options.paths)?;
        }
        "commit" => {
            git::commit(
                &repository,
                options
                    .message
                    .as_deref()
                    .ok_or_else(|| ZardError::invalid_argument("commit message is required"))?,
            )?;
        }
        "fetch" => {
            git::fetch(&repository, None)?;
        }
        "pull" => {
            git::pull(&repository, None, None)?;
        }
        "push" => {
            git::push(&repository, None, None, false)?;
        }
        "merge" => {
            git::merge(&repository, required_target(&options)?)?;
        }
        "rebase" => {
            git::rebase(&repository, required_target(&options)?)?;
        }
        "cherry-pick" => {
            git::cherry_pick(&repository, required_target(&options)?)?;
        }
        "continue" => {
            let status = git::status(&repository)?;
            git::continue_operation(&repository, active_operation(&status)?)?;
        }
        "abort" => {
            let status = git::status(&repository)?;
            git::abort_operation(&repository, active_operation(&status)?)?;
        }
        "export" => {
            git::export_patch(
                &repository,
                options
                    .path
                    .as_deref()
                    .ok_or_else(|| ZardError::invalid_argument("export path is required"))?,
                false,
            )?;
        }
        "import" => {
            git::import_patch(
                &repository,
                options
                    .path
                    .as_deref()
                    .ok_or_else(|| ZardError::invalid_argument("import path is required"))?,
                false,
            )?;
        }
        "reset" => {
            let mode = match options.mode.as_deref().unwrap_or("mixed") {
                "soft" => ResetMode::Soft,
                "mixed" => ResetMode::Mixed,
                "hard" => ResetMode::Hard,
                _ => {
                    return Err(ZardError::invalid_argument(
                        "reset mode must be soft, mixed, or hard",
                    ))
                }
            };
            git::reset(
                &repository,
                options.target.as_deref().unwrap_or("HEAD"),
                mode,
            )?;
        }
        _ => {
            return Err(ZardError::new(
                ErrorCode::Unsupported,
                format!("unsupported Git action '{action}'"),
            ))
        }
    }
    Ok(())
}

fn required_target(options: &GitActionOptions) -> ZardResult<&str> {
    options
        .target
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ZardError::invalid_argument("Git target is required"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let app_data_dir = app.path().app_data_dir()?;
            let workspaces_dir = app_data_dir.join("workspaces");
            let clones_dir = app_data_dir.join("clones");
            fs::create_dir_all(&workspaces_dir)?;
            fs::create_dir_all(&clones_dir)?;
            let database =
                Database::open(&app_data_dir).map_err(Box::<dyn std::error::Error>::from)?;
            database
                .reconcile()
                .map_err(Box::<dyn std::error::Error>::from)?;
            app.manage(AppState {
                database,
                terminals: TerminalManager::new(),
                workspaces_dir,
                clones_dir,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            register_project,
            clone_project,
            list_branches,
            create_session,
            delete_session,
            allocate_session_port,
            save_terminal_profile,
            spawn_terminal,
            write_terminal,
            resize_terminal,
            close_terminal,
            git_status,
            git_diff,
            git_action
        ])
        .run(tauri::generate_context!())
        .expect("error while running Zard OS");
}
