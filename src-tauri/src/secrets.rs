use crate::error::{ErrorCode, ZardError, ZardResult};
use keyring::Entry;

const SERVICE: &str = "com.zardos.desktop";

fn account(profile_id: &str, key: &str) -> String {
    format!("{profile_id}:{key}")
}

fn entry(profile_id: &str, key: &str) -> ZardResult<Entry> {
    Entry::new(SERVICE, &account(profile_id, key)).map_err(secret_error)
}

pub fn set(profile_id: &str, key: &str, value: &str) -> ZardResult<()> {
    entry(profile_id, key)?
        .set_password(value)
        .map_err(secret_error)
}

pub fn get(profile_id: &str, key: &str) -> ZardResult<String> {
    entry(profile_id, key)?.get_password().map_err(secret_error)
}

pub fn delete(profile_id: &str, key: &str) -> ZardResult<()> {
    match entry(profile_id, key)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(secret_error(error)),
    }
}

fn secret_error(error: keyring::Error) -> ZardError {
    ZardError::new(
        ErrorCode::Internal,
        format!("Windows Credential Manager operation failed: {error}"),
    )
}
