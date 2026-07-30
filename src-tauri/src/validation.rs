use crate::error::{ErrorCode, ZardError, ZardResult};
use std::{
    net::TcpListener,
    path::{Component, Path, PathBuf},
};

pub fn validate_display_name(value: &str, field: &str) -> ZardResult<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 120 || value.chars().any(char::is_control) {
        return Err(ZardError::invalid_argument(format!("invalid {field}")));
    }
    Ok(value.to_owned())
}

pub fn validate_git_ref(value: &str) -> ZardResult<String> {
    let value = value.trim();
    let invalid = value.is_empty()
        || value.len() > 255
        || value.starts_with('-')
        || value.starts_with('.')
        || value.ends_with('.')
        || value.ends_with('/')
        || value.contains("..")
        || value.contains("@{")
        || value.contains("//")
        || value.contains('\\')
        || value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, ':' | '?' | '*' | '['));
    if invalid {
        return Err(ZardError::new(
            ErrorCode::InvalidGitRef,
            "invalid Git ref or revision",
        ));
    }
    Ok(value.to_owned())
}

pub fn validate_branch_name(value: &str) -> ZardResult<String> {
    let value = validate_git_ref(value)?;
    if value == "HEAD" || value.ends_with(".lock") || value.contains(['~', '^']) {
        return Err(ZardError::new(
            ErrorCode::InvalidGitRef,
            "invalid Git branch name",
        ));
    }
    Ok(value)
}

pub fn validate_clone_source(value: &str) -> ZardResult<String> {
    let value = value.trim();
    if value.is_empty() || value.starts_with('-') || value.chars().any(char::is_control) {
        return Err(ZardError::invalid_argument("invalid clone source"));
    }
    Ok(value.to_owned())
}

pub fn canonical_existing_dir(path: impl AsRef<Path>) -> ZardResult<PathBuf> {
    let supplied = path.as_ref();
    let canonical = dunce::canonicalize(supplied)
        .map_err(|e| ZardError::invalid_path(format!("{}: {e}", supplied.display())))?;
    if !canonical.is_dir() {
        return Err(ZardError::invalid_path(format!(
            "{} is not a directory",
            supplied.display()
        )));
    }
    Ok(canonical)
}

pub fn validate_repo_relative_path(value: &str) -> ZardResult<PathBuf> {
    let path = Path::new(value);
    if value.trim().is_empty() || path.is_absolute() {
        return Err(ZardError::invalid_path("path must be repository-relative"));
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                if normalized.as_os_str().is_empty() && part.to_string_lossy().starts_with('-') {
                    return Err(ZardError::invalid_path("path cannot start with '-'"));
                }
                normalized.push(part);
            }
            Component::CurDir => {}
            _ => return Err(ZardError::invalid_path("path traversal is not allowed")),
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(ZardError::invalid_path("path is empty"));
    }
    Ok(normalized)
}

pub fn validate_identifier(value: &str, label: &str) -> ZardResult<()> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(ZardError::invalid_argument(format!("invalid {label}")));
    }
    Ok(())
}

pub fn validate_port(port: u16) -> ZardResult<u16> {
    if port < 1024 {
        Err(ZardError::invalid_argument(
            "port must be between 1024 and 65535",
        ))
    } else {
        Ok(port)
    }
}

pub fn port_is_available(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

pub fn allocate_available_port(used: &[u16], start: u16) -> ZardResult<u16> {
    (start.max(1024)..=u16::MAX)
        .find(|port| !used.contains(port) && port_is_available(*port))
        .ok_or_else(|| ZardError::conflict("no available TCP port was found"))
}

pub fn parse_command_line(value: &str) -> ZardResult<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
        } else if ch == '\\' && quote == Some('"') {
            escaped = true;
        } else if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() && matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if quote.is_none() && ch.is_whitespace() {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if quote.is_some() || escaped {
        return Err(ZardError::invalid_argument(
            "unterminated quote in terminal command",
        ));
    }
    if !current.is_empty() {
        args.push(current);
    }
    if args.is_empty() {
        return Err(ZardError::invalid_argument("terminal command is empty"));
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_refs_and_paths() {
        assert!(validate_git_ref("feature/zard-2").is_ok());
        for value in ["", "-main", "feature bad", "a..b", "a@{b", "a\\b"] {
            assert!(validate_git_ref(value).is_err(), "accepted {value:?}");
        }
        assert!(validate_repo_relative_path("../secret").is_err());
        assert!(validate_repo_relative_path("src/main.rs").is_ok());
    }

    #[test]
    fn allocation_skips_used_port() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        if port < u16::MAX {
            assert_ne!(allocate_available_port(&[port], port).unwrap(), port);
        }
    }

    #[test]
    fn parses_quoted_command_without_shell() {
        assert_eq!(
            parse_command_line("npm run dev -- --name \"Zard OS\"").unwrap(),
            ["npm", "run", "dev", "--", "--name", "Zard OS"]
        );
    }
}
