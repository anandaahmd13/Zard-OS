use crate::{
    db::{render_template, TemplateContext},
    error::{ErrorCode, ZardError, ZardResult},
    models::{SpawnTerminalResult, TerminalExitEvent, TerminalOutputEvent, TerminalProfile},
    validation::{canonical_existing_dir, parse_command_line},
};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize, PtySystem};
use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fmt::Display,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, Weak},
    thread,
};
use tauri::{AppHandle, Emitter, Runtime};
use uuid::Uuid;

pub const TERMINAL_OUTPUT_EVENT: &str = "terminal-output";
pub const TERMINAL_EXIT_EVENT: &str = "terminal-exit";

const DEFAULT_ROWS: u16 = 24;
const DEFAULT_COLS: u16 = 80;

/// Owns all live pseudo-terminals. The child process itself belongs to its wait
/// thread; the manager retains a cloned killer so waiting never blocks input,
/// resize, or close operations.
#[derive(Clone, Default)]
pub struct TerminalManager {
    inner: Arc<ManagerInner>,
}

#[derive(Default)]
struct ManagerInner {
    terminals: Mutex<HashMap<String, Arc<ActiveTerminal>>>,
}

struct ActiveTerminal {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

impl Drop for ManagerInner {
    fn drop(&mut self) {
        // Best effort during application teardown. Normal close requests are
        // completed by the wait thread and produce a terminal-exit event.
        if let Ok(terminals) = self.terminals.lock() {
            for terminal in terminals.values() {
                if let Ok(mut killer) = terminal.killer.lock() {
                    let _ = killer.kill();
                }
            }
        }
    }
}

impl TerminalManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        profile: TerminalProfile,
        context: TemplateContext,
    ) -> ZardResult<SpawnTerminalResult> {
        self.spawn_with_size(app, profile, context, DEFAULT_ROWS, DEFAULT_COLS)
    }

    /// Spawns the selected executable directly. Every argument remains a
    /// separate argv entry; this method never constructs `shell -c`, `cmd /C`,
    /// or an equivalent concatenated command line.
    pub fn spawn_with_size<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        profile: TerminalProfile,
        context: TemplateContext,
        rows: u16,
        cols: u16,
    ) -> ZardResult<SpawnTerminalResult> {
        let rows = valid_dimension(rows, "rows")?;
        let cols = valid_dimension(cols, "cols")?;
        let terminal_id = Uuid::new_v4().to_string();
        let cwd = profile_cwd(&profile, &context)?;
        let (mut command, initial_input) = profile_command(&profile, &context)?;
        command.cwd(cwd.as_os_str());

        for (key, value) in profile.env.as_ref().into_iter().flatten() {
            validate_env_key(key)?;
            let value = expand_template(value, &context)?;
            validate_no_nul(&value, "terminal environment value")?;
            command.env(key, value);
        }
        if let Some(port) = context.port {
            command.env("PORT", port.to_string());
        }

        let pair = native_pty_system()
            .openpty(pty_size(rows, cols))
            .map_err(|error| terminal_error("open a pseudo-terminal", error))?;
        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| terminal_error("spawn the terminal process", error))?;
        let mut killer = child.clone_killer();
        drop(pair.slave);

        let mut reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                let _ = killer.kill();
                let _ = child.wait();
                return Err(terminal_error("open the terminal output stream", error));
            }
        };
        let mut writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                let _ = killer.kill();
                let _ = child.wait();
                return Err(terminal_error("open the terminal input stream", error));
            }
        };

        // A command attached to a shell profile is interactive input. Sending it
        // after spawn avoids embedding it in a shell-launch argument and keeps
        // executable arguments distinct.
        if let Some(mut input) = initial_input {
            if !input.ends_with('\n') && !input.ends_with('\r') {
                input.push_str("\r\n");
            }
            if let Err(error) = writer
                .write_all(input.as_bytes())
                .and_then(|_| writer.flush())
            {
                let _ = killer.kill();
                let _ = child.wait();
                return Err(terminal_error("write the terminal command template", error));
            }
        }

        let active = Arc::new(ActiveTerminal {
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(killer),
        });

        if let Err(error) = lock(&self.inner.terminals, "terminal registry")
            .map(|mut terminals| terminals.insert(terminal_id.clone(), Arc::clone(&active)))
        {
            if let Ok(mut killer) = active.killer.lock() {
                let _ = killer.kill();
            }
            let _ = child.wait();
            return Err(error);
        }

        let reader_app = app.clone();
        let reader_id = terminal_id.clone();
        thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            let mut pending_utf8 = Vec::new();
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => {
                        emit_decoded_output(&reader_app, &reader_id, &mut pending_utf8, &[], true);
                        break;
                    }
                    Ok(length) => emit_decoded_output(
                        &reader_app,
                        &reader_id,
                        &mut pending_utf8,
                        &buffer[..length],
                        false,
                    ),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        emit_decoded_output(&reader_app, &reader_id, &mut pending_utf8, &[], true);
                        break;
                    }
                }
            }
        });

        let wait_app = app.clone();
        let wait_id = terminal_id.clone();
        let manager = Arc::downgrade(&self.inner);
        let wait_terminal = Arc::clone(&active);
        thread::spawn(move || {
            let (code, signal) = match child.wait() {
                Ok(status) => (Some(status.exit_code()), status.signal().map(str::to_owned)),
                Err(_) => (None, None),
            };

            remove_if_current(&manager, &wait_id, &wait_terminal);
            let _ = wait_app.emit(
                TERMINAL_EXIT_EVENT,
                TerminalExitEvent {
                    terminal_id: wait_id,
                    code,
                    signal,
                },
            );
        });

        Ok(SpawnTerminalResult { terminal_id })
    }

    pub fn write(&self, terminal_id: &str, data: &str) -> ZardResult<()> {
        let terminal = self.get(terminal_id)?;
        let mut writer = lock(&terminal.writer, "terminal input stream")?;
        writer
            .write_all(data.as_bytes())
            .and_then(|_| writer.flush())
            .map_err(|error| terminal_error("write to the terminal", error))
    }

    pub fn resize(&self, terminal_id: &str, rows: u16, cols: u16) -> ZardResult<()> {
        let rows = valid_dimension(rows, "rows")?;
        let cols = valid_dimension(cols, "cols")?;
        let terminal = self.get(terminal_id)?;
        let master = lock(&terminal.master, "terminal PTY")?;
        master
            .resize(pty_size(rows, cols))
            .map_err(|error| terminal_error("resize the terminal", error))
    }

    /// Requests termination. The wait thread removes the entry and emits the
    /// same terminal-exit event used for a natural process exit.
    pub fn kill(&self, terminal_id: &str) -> ZardResult<()> {
        let terminal = self.get(terminal_id)?;
        let mut killer = lock(&terminal.killer, "terminal process handle")?;
        killer
            .kill()
            .map_err(|error| terminal_error("terminate the terminal process", error))
    }

    fn get(&self, terminal_id: &str) -> ZardResult<Arc<ActiveTerminal>> {
        lock(&self.inner.terminals, "terminal registry")?
            .get(terminal_id)
            .cloned()
            .ok_or_else(|| ZardError::not_found("terminal", terminal_id))
    }
}

/// Expands project/session/port placeholders using the shared database template
/// rules. Windows path separators and unrelated environment placeholders remain
/// untouched.
pub fn expand_template(template: &str, context: &TemplateContext) -> ZardResult<String> {
    render_template(template, context)
}

fn profile_command(
    profile: &TerminalProfile,
    context: &TemplateContext,
) -> ZardResult<(CommandBuilder, Option<String>)> {
    let shell_profile = profile.kind.eq_ignore_ascii_case("shell");
    let mut command;
    let initial_input;

    if shell_profile {
        command = CommandBuilder::new(default_shell_executable());
        initial_input = profile
            .command
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(|value| expand_template(value, context))
            .transpose()?;
        if let Some(value) = initial_input.as_deref() {
            validate_no_nul(value, "terminal command template")?;
        }
    } else {
        let command_template = profile
            .command
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| default_runtime_executable(&profile.kind))
            .ok_or_else(|| ZardError::invalid_argument("terminal profile command is required"))?;
        let rendered = expand_template(command_template, context)?;
        validate_no_nul(&rendered, "terminal profile command")?;
        let mut argv = parse_command_line(&rendered)?;
        let executable = argv.remove(0);
        validate_no_nul(&executable, "terminal profile executable")?;
        command = CommandBuilder::new(executable);
        command.args(argv);
        initial_input = None;
    }

    for argument in profile.args.as_ref().into_iter().flatten() {
        let argument = expand_template(argument, context)?;
        validate_no_nul(&argument, "terminal profile argument")?;
        command.arg(argument);
    }

    Ok((command, initial_input))
}

fn profile_cwd(profile: &TerminalProfile, context: &TemplateContext) -> ZardResult<PathBuf> {
    let rendered = match profile.working_directory.as_deref() {
        Some(template) if !template.trim().is_empty() => expand_template(template, context)?,
        _ => context.session_path.clone(),
    };
    validate_no_nul(&rendered, "terminal working directory")?;
    let supplied = Path::new(&rendered);
    let resolved = if supplied.is_relative() {
        Path::new(&context.session_path).join(supplied)
    } else {
        supplied.to_path_buf()
    };
    canonical_existing_dir(resolved)
}

fn default_runtime_executable(kind: &str) -> Option<&'static str> {
    if kind.eq_ignore_ascii_case("powershell") || kind.eq_ignore_ascii_case("powerShell") {
        Some(if cfg!(windows) {
            "powershell.exe"
        } else {
            "pwsh"
        })
    } else if kind.eq_ignore_ascii_case("commandPrompt") || kind.eq_ignore_ascii_case("cmd") {
        Some(if cfg!(windows) { "cmd.exe" } else { "sh" })
    } else if kind.eq_ignore_ascii_case("gitBash") {
        Some(if cfg!(windows) { "bash.exe" } else { "bash" })
    } else if kind.eq_ignore_ascii_case("wsl") {
        Some(if cfg!(windows) { "wsl.exe" } else { "sh" })
    } else {
        None
    }
}

fn default_shell_executable() -> OsString {
    if cfg!(windows) {
        env::var_os("ComSpec").unwrap_or_else(|| OsString::from("cmd.exe"))
    } else {
        env::var_os("SHELL").unwrap_or_else(|| OsString::from("/bin/sh"))
    }
}

fn validate_env_key(key: &str) -> ZardResult<()> {
    if key.is_empty() || key.contains('=') || key.contains('\0') {
        return Err(ZardError::invalid_argument(
            "terminal environment keys cannot be empty or contain '=' or NUL",
        ));
    }
    Ok(())
}

fn validate_no_nul(value: &str, label: &str) -> ZardResult<()> {
    if value.contains('\0') {
        Err(ZardError::invalid_argument(format!(
            "{label} cannot contain NUL"
        )))
    } else {
        Ok(())
    }
}

fn valid_dimension(value: u16, name: &str) -> ZardResult<u16> {
    if value == 0 {
        Err(ZardError::invalid_argument(format!(
            "terminal {name} must be greater than zero"
        )))
    } else {
        Ok(value)
    }
}

fn pty_size(rows: u16, cols: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn remove_if_current(
    manager: &Weak<ManagerInner>,
    terminal_id: &str,
    expected: &Arc<ActiveTerminal>,
) {
    let Some(manager) = manager.upgrade() else {
        return;
    };
    {
        let Ok(mut terminals) = manager.terminals.lock() else {
            return;
        };
        let should_remove = terminals
            .get(terminal_id)
            .map(|current| Arc::ptr_eq(current, expected))
            .unwrap_or(false);
        if should_remove {
            terminals.remove(terminal_id);
        }
    }
}

fn emit_decoded_output<R: Runtime>(
    app: &AppHandle<R>,
    terminal_id: &str,
    pending: &mut Vec<u8>,
    bytes: &[u8],
    eof: bool,
) {
    pending.extend_from_slice(bytes);
    let data = decode_utf8(pending, eof);
    if !data.is_empty() {
        let _ = app.emit(
            TERMINAL_OUTPUT_EVENT,
            TerminalOutputEvent {
                terminal_id: terminal_id.to_owned(),
                data,
            },
        );
    }
}

/// Decodes complete UTF-8 while retaining an incomplete trailing code point for
/// the next PTY read. Invalid bytes are represented lossily, as terminal output
/// events must contain strings.
fn decode_utf8(pending: &mut Vec<u8>, eof: bool) -> String {
    if eof {
        return String::from_utf8_lossy(std::mem::take(pending).as_slice()).into_owned();
    }

    let mut output = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(valid) => {
                output.push_str(valid);
                pending.clear();
                break;
            }
            Err(error) => {
                let valid_up_to = error.valid_up_to();
                if valid_up_to > 0 {
                    output.push_str(
                        // `valid_up_to` is guaranteed to end on a UTF-8 boundary.
                        std::str::from_utf8(&pending[..valid_up_to]).unwrap_or_default(),
                    );
                    pending.drain(..valid_up_to);
                }
                match error.error_len() {
                    Some(length) => {
                        output.push('\u{fffd}');
                        pending.drain(..length);
                    }
                    None => break,
                }
            }
        }
    }
    output
}

fn lock<'a, T>(mutex: &'a Mutex<T>, resource: &str) -> ZardResult<MutexGuard<'a, T>> {
    mutex.lock().map_err(|_| {
        ZardError::new(
            ErrorCode::Terminal,
            format!("{resource} is unavailable after an internal synchronization failure"),
        )
    })
}

fn terminal_error(action: &str, error: impl Display) -> ZardError {
    ZardError::new(ErrorCode::Terminal, format!("failed to {action}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(port: Option<u16>) -> TemplateContext {
        TemplateContext {
            project_path: r"C:\source\Zard OS".to_owned(),
            session_path: r"C:\source\Zard OS\.worktrees\one".to_owned(),
            session_id: "session-one".to_owned(),
            port,
        }
    }

    fn profile(command: &str) -> TerminalProfile {
        TerminalProfile {
            id: None,
            session_id: None,
            name: "Test".to_owned(),
            kind: "custom".to_owned(),
            command: Some(command.to_owned()),
            args: Some(vec!["--session={{sessionId}}".to_owned()]),
            working_directory: None,
            env: None,
            secret_env_keys: None,
            secret_env_values: None,
            restore_on_launch: false,
        }
    }

    #[test]
    fn expands_context_without_damaging_windows_paths() {
        assert_eq!(
            expand_template(
                "{{worktreePath}} --project={{projectPath}} --port=${PORT}",
                &context(Some(4317)),
            )
            .unwrap(),
            r"C:\source\Zard OS\.worktrees\one --project=C:\source\Zard OS --port=4317"
        );
    }

    #[test]
    fn requires_port_only_when_template_references_it() {
        assert_eq!(
            expand_template("{{sessionId}}", &context(None)).unwrap(),
            "session-one"
        );
        assert!(expand_template("--port={{port}}", &context(None)).is_err());
    }

    #[test]
    fn direct_command_keeps_arguments_separate() {
        let (command, initial_input) = profile_command(
            &profile("npm run dev -- --name \"Zard OS\""),
            &context(None),
        )
        .unwrap();
        let argv: Vec<_> = command
            .get_argv()
            .iter()
            .map(|value| value.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            [
                "npm",
                "run",
                "dev",
                "--",
                "--name",
                "Zard OS",
                "--session=session-one"
            ]
        );
        assert!(initial_input.is_none());
    }

    #[test]
    fn utf8_decoder_retains_split_code_point() {
        let mut pending = Vec::new();
        assert_eq!(decode_utf8(&mut pending, false), "");
        assert_eq!(decode_utf8_with(&mut pending, &[0xe2, 0x82], false), "");
        assert_eq!(decode_utf8_with(&mut pending, &[0xac], false), "€");
    }

    #[cfg(windows)]
    #[test]
    fn windows_conpty_runs_a_command_and_captures_output() {
        use std::{sync::mpsc, time::Duration};

        let pair = native_pty_system()
            .openpty(pty_size(24, 80))
            .expect("ConPTY should open");
        let command = CommandBuilder::new("cmd.exe");
        let mut child = pair
            .slave
            .spawn_command(command)
            .expect("command should spawn in ConPTY");
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .expect("ConPTY reader should clone");
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut output = String::new();
            let _ = reader.read_to_string(&mut output);
            let _ = sender.send(output);
        });

        let mut writer = pair
            .master
            .take_writer()
            .expect("ConPTY writer should be available");
        writer
            .write_all(b"echo ZARD_PTY_SMOKE\r\nexit\r\n")
            .and_then(|_| writer.flush())
            .expect("commands should be written to ConPTY");
        let status = child.wait().expect("ConPTY child should exit");
        assert_eq!(status.exit_code(), 0);
        drop(writer);
        drop(pair.master);

        let output = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("ConPTY reader should finish after the master closes");
        assert!(output.contains("ZARD_PTY_SMOKE"), "output was {output:?}");
    }

    fn decode_utf8_with(pending: &mut Vec<u8>, bytes: &[u8], eof: bool) -> String {
        pending.extend_from_slice(bytes);
        decode_utf8(pending, eof)
    }
}
