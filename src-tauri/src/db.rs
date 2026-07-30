use crate::error::{ErrorCode, ZardError, ZardResult};
use crate::models::{Project, Session, TerminalProfile};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::Serialize;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use uuid::Uuid;

pub const DATABASE_FILE_NAME: &str = "zard-os.db";
const SCHEMA_VERSION: i64 = 2;
const MIN_USER_PORT: u16 = 1024;

/// SQLite owner suitable for Tauri application state.
///
/// `rusqlite::Connection` is `Send` but not `Sync`; serializing access through
/// this mutex makes `Database` safe to share between command handlers. DTO paths
/// remain strings throughout persistence, so Windows path spelling is not
/// normalized or converted through a lossy `Path` representation.
pub struct Database {
    connection: Mutex<Connection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconciliationReport {
    pub unavailable_projects: usize,
    pub missing_sessions: usize,
    pub released_ports: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateContext {
    pub project_path: String,
    pub session_path: String,
    pub session_id: String,
    pub port: Option<u16>,
}

impl Database {
    /// Opens (or creates) `<app_data_dir>/zard-os.db` and applies additive
    /// schema migrations.
    pub fn open(app_data_dir: impl AsRef<Path>) -> ZardResult<Self> {
        std::fs::create_dir_all(app_data_dir.as_ref())?;
        let connection = Connection::open(app_data_dir.as_ref().join(DATABASE_FILE_NAME))?;
        Self::from_connection(connection)
    }

    #[cfg(test)]
    fn open_in_memory() -> ZardResult<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(connection: Connection) -> ZardResult<Self> {
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;",
        )?;
        migrate(&connection)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn connection(&self) -> ZardResult<MutexGuard<'_, Connection>> {
        self.connection.lock().map_err(|_| {
            ZardError::new(ErrorCode::Internal, "database connection lock was poisoned")
        })
    }

    // Projects

    /// Inserts a project. Any nested sessions are inserted atomically as well;
    /// ordinary project registration normally supplies an empty session list.
    pub fn insert_project(&self, project: &Project) -> ZardResult<Project> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        transaction
            .execute(
                "INSERT INTO projects
                    (id, name, path, is_git, remote_url, is_missing, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0,
                         strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                         strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
                params![
                    project.id,
                    project.name,
                    project.path,
                    project.is_git,
                    project.remote_url,
                ],
            )
            .map_err(map_write_error)?;

        for session in &project.sessions {
            if session.project_id != project.id {
                return Err(ZardError::invalid_argument(format!(
                    "session '{}' belongs to a different project",
                    session.id
                )));
            }
            insert_session_row(&transaction, session)?;
        }
        transaction.commit().map_err(map_write_error)?;
        drop(connection);
        self.get_project(&project.id)
    }

    pub fn get_project(&self, id: &str) -> ZardResult<Project> {
        let connection = self.connection()?;
        let mut project = connection
            .query_row(
                "SELECT id, name, path, is_git, remote_url
                 FROM projects WHERE id = ?1",
                [id],
                map_project,
            )
            .optional()?
            .ok_or_else(|| ZardError::not_found("project", id))?;
        project.sessions = load_sessions(&connection, Some(id))?;
        Ok(project)
    }

    pub fn find_project_by_path(&self, path: &str) -> ZardResult<Option<Project>> {
        let connection = self.connection()?;
        let project = connection
            .query_row(
                "SELECT id, name, path, is_git, remote_url
                 FROM projects WHERE path = ?1 ORDER BY rowid LIMIT 1",
                [path],
                map_project,
            )
            .optional()?;
        match project {
            Some(mut project) => {
                project.sessions = load_sessions(&connection, Some(&project.id))?;
                Ok(Some(project))
            }
            None => Ok(None),
        }
    }

    pub fn list_projects(&self) -> ZardResult<Vec<Project>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT id, name, path, is_git, remote_url
             FROM projects ORDER BY name COLLATE NOCASE, id",
        )?;
        let mut projects = statement
            .query_map([], map_project)?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for project in &mut projects {
            project.sessions = load_sessions(&connection, Some(&project.id))?;
        }
        Ok(projects)
    }

    // Sessions

    pub fn insert_session(&self, session: &Session) -> ZardResult<Session> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        insert_session_row(&transaction, session)?;
        transaction.commit().map_err(map_write_error)?;
        drop(connection);
        self.get_session(&session.id)
    }

    pub fn get_session(&self, id: &str) -> ZardResult<Session> {
        let connection = self.connection()?;
        connection
            .query_row(
                "SELECT id, project_id, name, path, branch, port, status, created_at
                 FROM sessions WHERE id = ?1",
                [id],
                map_session,
            )
            .optional()?
            .ok_or_else(|| ZardError::not_found("session", id))
    }

    pub fn delete_session(&self, id: &str) -> ZardResult<()> {
        let connection = self.connection()?;
        let changed = connection.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
        require_changed(changed, "session", id)
    }

    pub fn list_allocated_ports(&self) -> ZardResult<Vec<u16>> {
        let connection = self.connection()?;
        let mut statement =
            connection.prepare("SELECT port FROM sessions WHERE port IS NOT NULL ORDER BY port")?;
        let ports = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ports)
    }

    // Terminal profiles

    /// Inserts a terminal profile, assigning a UUID when `id` is absent.
    pub fn insert_profile(&self, profile: &TerminalProfile) -> ZardResult<TerminalProfile> {
        let mut saved = profile.clone();
        if saved.id.is_none() {
            saved.id = Some(Uuid::new_v4().to_string());
        }
        let connection = self.connection()?;
        insert_profile_row(&connection, &saved)?;
        Ok(saved)
    }

    pub fn get_profile(&self, id: &str) -> ZardResult<TerminalProfile> {
        let connection = self.connection()?;
        connection
            .query_row(
                "SELECT id, session_id, name, kind, command, args_json,
                        working_directory, env_json, secret_env_keys_json,
                        restore_on_launch
                 FROM terminal_profiles WHERE id = ?1",
                [id],
                map_profile,
            )
            .optional()?
            .ok_or_else(|| ZardError::not_found("terminal profile", id))
    }

    pub fn list_profiles(&self) -> ZardResult<Vec<TerminalProfile>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT id, session_id, name, kind, command, args_json,
                    working_directory, env_json, secret_env_keys_json,
                    restore_on_launch
             FROM terminal_profiles ORDER BY name COLLATE NOCASE, id",
        )?;
        let profiles = statement
            .query_map([], map_profile)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(profiles)
    }

    pub fn update_profile(&self, profile: &TerminalProfile) -> ZardResult<TerminalProfile> {
        let id = profile
            .id
            .as_deref()
            .ok_or_else(|| ZardError::invalid_argument("terminal profile id is required"))?;
        let args_json = encode_optional_json(&profile.args)?;
        let env_json = encode_optional_json(&profile.env)?;
        let secret_env_keys_json = encode_optional_json(&profile.secret_env_keys)?;
        let connection = self.connection()?;
        let changed = connection
            .execute(
                "UPDATE terminal_profiles
                 SET session_id = ?2, name = ?3, kind = ?4, command = ?5,
                     args_json = ?6, working_directory = ?7, env_json = ?8,
                     secret_env_keys_json = ?9, restore_on_launch = ?10,
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                 WHERE id = ?1",
                params![
                    id,
                    profile.session_id,
                    profile.name,
                    profile.kind,
                    profile.command,
                    args_json,
                    profile.working_directory,
                    env_json,
                    secret_env_keys_json,
                    profile.restore_on_launch,
                ],
            )
            .map_err(map_write_error)?;
        require_changed(changed, "terminal profile", id)?;
        Ok(profile.clone())
    }

    /// Upserts a profile for the command/service layer. A missing ID creates a
    /// UUID-backed profile; a supplied unknown ID is inserted with that ID.
    pub fn save_terminal_profile(&self, profile: &TerminalProfile) -> ZardResult<TerminalProfile> {
        match profile.id.as_deref() {
            None => self.insert_profile(profile),
            Some(id) => {
                let connection = self.connection()?;
                let exists = connection
                    .query_row(
                        "SELECT 1 FROM terminal_profiles WHERE id = ?1",
                        [id],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                drop(connection);
                if exists {
                    self.update_profile(profile)
                } else {
                    self.insert_profile(profile)
                }
            }
        }
    }

    /// Marks missing project paths internally, marks missing session paths with
    /// status `missing`, and clears those sessions' ports in one transaction.
    /// Restored project paths have their internal missing marker cleared.
    pub fn reconcile(&self) -> ZardResult<ReconciliationReport> {
        let (projects, sessions) = {
            let connection = self.connection()?;
            let projects = {
                let mut statement = connection.prepare("SELECT id, path FROM projects")?;
                let rows = statement.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let sessions = {
                let mut statement = connection.prepare("SELECT id, path FROM sessions")?;
                let rows = statement.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            (projects, sessions)
        };

        let project_states: Vec<_> = projects
            .into_iter()
            .map(|(id, path)| (id, !Path::new(&path).is_dir()))
            .collect();
        let missing_session_ids: Vec<_> = sessions
            .into_iter()
            .filter_map(|(id, path)| (!Path::new(&path).is_dir()).then_some(id))
            .collect();
        let unavailable_projects = project_states
            .iter()
            .filter(|(_, is_missing)| *is_missing)
            .count();

        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        for (id, is_missing) in project_states {
            transaction.execute(
                "UPDATE projects
                 SET is_missing = ?2,
                     updated_at = CASE WHEN is_missing <> ?2
                         THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') ELSE updated_at END
                 WHERE id = ?1",
                params![id, is_missing],
            )?;
        }

        let mut released_ports = 0;
        for id in &missing_session_ids {
            released_ports += transaction.execute(
                "UPDATE sessions
                 SET status = 'missing', port = NULL,
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                 WHERE id = ?1 AND port IS NOT NULL",
                [id],
            )?;
            transaction.execute(
                "UPDATE sessions
                 SET status = 'missing',
                     updated_at = CASE WHEN status <> 'missing'
                         THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') ELSE updated_at END
                 WHERE id = ?1",
                [id],
            )?;
        }
        transaction.commit()?;

        Ok(ReconciliationReport {
            unavailable_projects,
            missing_sessions: missing_session_ids.len(),
            released_ports,
        })
    }
}

fn migrate(connection: &Connection) -> ZardResult<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS projects (
             id TEXT PRIMARY KEY NOT NULL,
             name TEXT NOT NULL,
             path TEXT NOT NULL,
             is_git INTEGER NOT NULL DEFAULT 0,
             remote_url TEXT,
             is_missing INTEGER NOT NULL DEFAULT 0,
             created_at TEXT NOT NULL DEFAULT '',
             updated_at TEXT NOT NULL DEFAULT ''
         );
         CREATE TABLE IF NOT EXISTS sessions (
             id TEXT PRIMARY KEY NOT NULL,
             project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             path TEXT NOT NULL,
             branch TEXT,
             port INTEGER,
             status TEXT NOT NULL DEFAULT 'stopped',
             created_at TEXT,
             updated_at TEXT NOT NULL DEFAULT ''
         );
         CREATE TABLE IF NOT EXISTS terminal_profiles (
             id TEXT PRIMARY KEY NOT NULL,
             session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
             name TEXT NOT NULL,
             kind TEXT NOT NULL,
             command TEXT,
             args_json TEXT,
             working_directory TEXT,
             env_json TEXT,
             secret_env_keys_json TEXT,
             restore_on_launch INTEGER NOT NULL DEFAULT 0,
             created_at TEXT NOT NULL DEFAULT '',
             updated_at TEXT NOT NULL DEFAULT ''
         );",
    )?;

    // Additive reconciliation for development databases created from older DTOs.
    ensure_column(
        connection,
        "projects",
        "is_git",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(connection, "projects", "remote_url", "TEXT")?;
    ensure_column(
        connection,
        "projects",
        "is_missing",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        connection,
        "projects",
        "created_at",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        connection,
        "projects",
        "updated_at",
        "TEXT NOT NULL DEFAULT ''",
    )?;

    ensure_column(connection, "sessions", "path", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(connection, "sessions", "branch", "TEXT")?;
    ensure_column(connection, "sessions", "port", "INTEGER")?;
    ensure_column(
        connection,
        "sessions",
        "status",
        "TEXT NOT NULL DEFAULT 'stopped'",
    )?;
    ensure_column(connection, "sessions", "created_at", "TEXT")?;
    ensure_column(
        connection,
        "sessions",
        "updated_at",
        "TEXT NOT NULL DEFAULT ''",
    )?;

    ensure_column(connection, "terminal_profiles", "session_id", "TEXT")?;
    ensure_column(
        connection,
        "terminal_profiles",
        "kind",
        "TEXT NOT NULL DEFAULT 'shell'",
    )?;
    ensure_column(connection, "terminal_profiles", "command", "TEXT")?;
    ensure_column(connection, "terminal_profiles", "args_json", "TEXT")?;
    ensure_column(connection, "terminal_profiles", "working_directory", "TEXT")?;
    ensure_column(connection, "terminal_profiles", "env_json", "TEXT")?;
    ensure_column(
        connection,
        "terminal_profiles",
        "secret_env_keys_json",
        "TEXT",
    )?;
    ensure_column(
        connection,
        "terminal_profiles",
        "restore_on_launch",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        connection,
        "terminal_profiles",
        "created_at",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        connection,
        "terminal_profiles",
        "updated_at",
        "TEXT NOT NULL DEFAULT ''",
    )?;

    // Copy values from known earlier column names when those columns exist.
    if has_column(connection, "sessions", "worktree_path")? {
        connection.execute_batch(
            "UPDATE sessions SET path = worktree_path
             WHERE path = '' AND worktree_path IS NOT NULL;",
        )?;
    }
    if has_column(connection, "terminal_profiles", "runtime")? {
        connection.execute_batch(
            "UPDATE terminal_profiles SET kind = runtime
             WHERE (kind = '' OR kind = 'shell') AND runtime IS NOT NULL;",
        )?;
    }
    if has_column(connection, "terminal_profiles", "executable")? {
        connection.execute_batch(
            "UPDATE terminal_profiles SET command = executable
             WHERE command IS NULL AND executable IS NOT NULL;",
        )?;
    }
    if has_column(connection, "terminal_profiles", "cwd_template")? {
        connection.execute_batch(
            "UPDATE terminal_profiles SET working_directory = cwd_template
             WHERE working_directory IS NULL AND cwd_template IS NOT NULL;",
        )?;
    }

    // If an earlier multi-port schema exists, retain one deterministic port per
    // session. Duplicate allocations are then released before the unique index.
    if table_exists(connection, "session_ports")? {
        connection.execute_batch(
            "UPDATE sessions
             SET port = (SELECT MIN(sp.port) FROM session_ports sp WHERE sp.session_id = sessions.id)
             WHERE port IS NULL
               AND EXISTS (SELECT 1 FROM session_ports sp WHERE sp.session_id = sessions.id);",
        )?;
    }
    connection.execute_batch(
        "UPDATE sessions
         SET port = NULL
         WHERE port IS NOT NULL
           AND rowid NOT IN (
               SELECT MIN(rowid) FROM sessions WHERE port IS NOT NULL GROUP BY port
           );
         CREATE INDEX IF NOT EXISTS projects_path_idx ON projects(path);
         CREATE INDEX IF NOT EXISTS sessions_project_idx ON sessions(project_id);
         CREATE INDEX IF NOT EXISTS sessions_path_idx ON sessions(path);
         CREATE UNIQUE INDEX IF NOT EXISTS sessions_port_unique
             ON sessions(port) WHERE port IS NOT NULL;
         CREATE INDEX IF NOT EXISTS terminal_profiles_name_idx
             ON terminal_profiles(name COLLATE NOCASE);
         CREATE INDEX IF NOT EXISTS terminal_profiles_session_idx
             ON terminal_profiles(session_id);",
    )?;
    connection.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

fn table_exists(connection: &Connection, table: &str) -> ZardResult<bool> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn has_column(connection: &Connection, table: &str, column: &str) -> ZardResult<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(columns.iter().any(|existing| existing == column))
}

fn ensure_column(
    connection: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> ZardResult<()> {
    // Identifiers and definitions are internal constants supplied by migrate().
    if !has_column(connection, table, column)? {
        connection.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN {column} {definition}"
        ))?;
    }
    Ok(())
}

fn map_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        path: row.get(2)?,
        is_git: row.get(3)?,
        remote_url: row.get(4)?,
        sessions: Vec::new(),
    })
}

fn map_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: row.get(0)?,
        project_id: row.get(1)?,
        name: row.get(2)?,
        path: row.get(3)?,
        branch: row.get(4)?,
        port: row.get(5)?,
        status: row.get(6)?,
        created_at: row.get(7)?,
    })
}

fn load_sessions(connection: &Connection, project_id: Option<&str>) -> ZardResult<Vec<Session>> {
    let sessions = if let Some(project_id) = project_id {
        let mut statement = connection.prepare(
            "SELECT id, project_id, name, path, branch, port, status, created_at
             FROM sessions WHERE project_id = ?1
             ORDER BY COALESCE(created_at, '') DESC, name COLLATE NOCASE, id",
        )?;
        let rows = statement.query_map([project_id], map_session)?;
        rows.collect::<Result<Vec<_>, _>>()?
    } else {
        let mut statement = connection.prepare(
            "SELECT id, project_id, name, path, branch, port, status, created_at
             FROM sessions
             ORDER BY COALESCE(created_at, '') DESC, name COLLATE NOCASE, id",
        )?;
        let rows = statement.query_map([], map_session)?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    Ok(sessions)
}

fn insert_session_row(transaction: &Transaction<'_>, session: &Session) -> ZardResult<()> {
    validate_port_value(session.port)?;
    let created_at = match &session.created_at {
        Some(value) => value.clone(),
        None => sqlite_now(transaction)?,
    };
    transaction
        .execute(
            "INSERT INTO sessions
                (id, project_id, name, path, branch, port, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                     strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![
                session.id,
                session.project_id,
                session.name,
                session.path,
                session.branch,
                session.port,
                session.status,
                created_at,
            ],
        )
        .map_err(map_write_error)?;
    Ok(())
}

fn map_profile(row: &Row<'_>) -> rusqlite::Result<TerminalProfile> {
    let args_json: Option<String> = row.get(5)?;
    let env_json: Option<String> = row.get(7)?;
    let secret_env_keys_json: Option<String> = row.get(8)?;
    Ok(TerminalProfile {
        id: Some(row.get(0)?),
        session_id: row.get(1)?,
        name: row.get(2)?,
        kind: row.get(3)?,
        command: row.get(4)?,
        args: decode_optional_json(args_json, 5)?,
        working_directory: row.get(6)?,
        env: decode_optional_json(env_json, 7)?,
        secret_env_keys: decode_optional_json(secret_env_keys_json, 8)?,
        secret_env_values: None,
        restore_on_launch: row.get(9)?,
    })
}

fn insert_profile_row(connection: &Connection, profile: &TerminalProfile) -> ZardResult<()> {
    let id = profile
        .id
        .as_deref()
        .ok_or_else(|| ZardError::invalid_argument("terminal profile id is required"))?;
    let args_json = encode_optional_json(&profile.args)?;
    let env_json = encode_optional_json(&profile.env)?;
    let secret_env_keys_json = encode_optional_json(&profile.secret_env_keys)?;
    connection
        .execute(
            "INSERT INTO terminal_profiles
                (id, session_id, name, kind, command, args_json, working_directory,
                 env_json, secret_env_keys_json, restore_on_launch, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                     strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                     strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![
                id,
                profile.session_id,
                profile.name,
                profile.kind,
                profile.command,
                args_json,
                profile.working_directory,
                env_json,
                secret_env_keys_json,
                profile.restore_on_launch,
            ],
        )
        .map_err(map_write_error)?;
    Ok(())
}

fn encode_optional_json<T: Serialize>(value: &Option<T>) -> ZardResult<Option<String>> {
    value
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(Into::into)
}

fn decode_optional_json<T: serde::de::DeserializeOwned>(
    value: Option<String>,
    column: usize,
) -> rusqlite::Result<Option<T>> {
    value
        .map(|json| {
            serde_json::from_str(&json).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    column,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()
}

fn sqlite_now(connection: &Connection) -> ZardResult<String> {
    connection
        .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", [], |row| {
            row.get(0)
        })
        .map_err(Into::into)
}

fn validate_port_value(port: Option<u16>) -> ZardResult<()> {
    if let Some(port) = port {
        if port < MIN_USER_PORT {
            return Err(ZardError::invalid_argument(
                "port must be between 1024 and 65535",
            ));
        }
    }
    Ok(())
}

fn require_changed(changed: usize, entity: &str, id: &str) -> ZardResult<()> {
    if changed == 0 {
        Err(ZardError::not_found(entity, id))
    } else {
        Ok(())
    }
}

fn map_write_error(error: rusqlite::Error) -> ZardError {
    match &error {
        rusqlite::Error::SqliteFailure(details, _)
            if details.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            ZardError::conflict("the database write conflicts with an existing record")
        }
        _ => error.into(),
    }
}

/// Renders terminal placeholders without changing backslashes or other path
/// characters. Supported forms are `{{projectPath}}`, `{{sessionPath}}` (or
/// `{{worktreePath}}`), `{{sessionId}}`, `{{port}}`, and their `${UPPER_CASE}`
/// equivalents. Unrelated shell/environment placeholders are preserved.
pub fn render_template(template: &str, context: &TemplateContext) -> ZardResult<String> {
    let needs_port = template.contains("{{port}}") || template.contains("${PORT}");
    if needs_port && context.port.is_none() {
        return Err(ZardError::invalid_argument(
            "template requires a session port, but none is allocated",
        ));
    }

    let mut rendered = template
        .replace("{{projectPath}}", &context.project_path)
        .replace("{{project_path}}", &context.project_path)
        .replace("${PROJECT_PATH}", &context.project_path)
        .replace("{{sessionPath}}", &context.session_path)
        .replace("{{session_path}}", &context.session_path)
        .replace("{{worktreePath}}", &context.session_path)
        .replace("{{worktree_path}}", &context.session_path)
        .replace("${SESSION_PATH}", &context.session_path)
        .replace("${WORKTREE_PATH}", &context.session_path)
        .replace("{{sessionId}}", &context.session_id)
        .replace("{{session_id}}", &context.session_id)
        .replace("${SESSION_ID}", &context.session_id);
    if let Some(port) = context.port {
        let port = port.to_string();
        rendered = rendered
            .replace("{{port}}", &port)
            .replace("${PORT}", &port);
    }
    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_templates_without_damaging_windows_paths_or_shell_variables() {
        let context = TemplateContext {
            project_path: r"C:\source\Zard OS".to_owned(),
            session_path: r"C:\source\Zard OS\.worktrees\one".to_owned(),
            session_id: "session-one".to_owned(),
            port: Some(4173),
        };
        assert_eq!(
            render_template(
                "cd {{sessionPath}} && serve {{projectPath}} --port=${PORT} %COMSPEC% ${HOME}",
                &context,
            )
            .unwrap(),
            r"cd C:\source\Zard OS\.worktrees\one && serve C:\source\Zard OS --port=4173 %COMSPEC% ${HOME}"
        );
    }

    #[test]
    fn template_requires_a_port_only_when_referenced() {
        let context = TemplateContext {
            project_path: String::new(),
            session_path: String::new(),
            session_id: "session-one".to_owned(),
            port: None,
        };
        assert_eq!(
            render_template("{{sessionId}}", &context).unwrap(),
            "session-one"
        );
        assert!(render_template("--port={{port}}", &context).is_err());
    }

    #[test]
    fn in_memory_schema_opens() {
        Database::open_in_memory().unwrap();
    }

    #[test]
    fn secret_values_are_never_persisted() {
        let database = Database::open_in_memory().unwrap();
        let profile = TerminalProfile {
            id: Some("profile-secret-test".to_owned()),
            session_id: None,
            name: "Secret test".to_owned(),
            kind: "custom".to_owned(),
            command: Some("tool.exe".to_owned()),
            args: None,
            working_directory: None,
            env: None,
            secret_env_keys: Some(vec!["API_TOKEN".to_owned()]),
            secret_env_values: Some(std::collections::BTreeMap::from([(
                "API_TOKEN".to_owned(),
                "must-not-enter-sqlite".to_owned(),
            )])),
            restore_on_launch: false,
        };
        database.insert_profile(&profile).unwrap();

        let loaded = database.get_profile("profile-secret-test").unwrap();
        assert_eq!(loaded.secret_env_keys, Some(vec!["API_TOKEN".to_owned()]));
        assert!(loaded.secret_env_values.is_none());

        let connection = database.connection().unwrap();
        let stored: String = connection
            .query_row(
                "SELECT COALESCE(env_json, '') || COALESCE(secret_env_keys_json, '')
                 FROM terminal_profiles WHERE id = ?1",
                ["profile-secret-test"],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!stored.contains("must-not-enter-sqlite"));
    }
}
