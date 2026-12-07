//! API keys in the operating system's credential store.
//!
//! Keys are stored under the service `app.offrecord` with the provider id as
//! the account (`xai`, `openai`, `anthropic`...). For development the CLI also
//! accepts the providers' usual environment variables.

use std::sync::OnceLock;

use keyring_core::{Entry, Error};

const SERVICE: &str = "app.offrecord";

#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    #[error("credential store unavailable: {0}")]
    Store(String),
    #[error(transparent)]
    Keyring(#[from] Error),
}

static INIT: OnceLock<Result<(), String>> = OnceLock::new();

/// Installs the platform credential store (once per process).
pub fn init() -> Result<(), SecretsError> {
    INIT.get_or_init(|| install_platform_store().map_err(|e| e.to_string()))
        .clone()
        .map_err(SecretsError::Store)
}

#[cfg(target_os = "macos")]
fn install_platform_store() -> keyring_core::Result<()> {
    keyring_core::set_default_store(apple_native_keyring_store::keychain::Store::new()?);
    Ok(())
}

#[cfg(target_os = "windows")]
fn install_platform_store() -> keyring_core::Result<()> {
    keyring_core::set_default_store(windows_native_keyring_store::Store::new()?);
    Ok(())
}

#[cfg(target_os = "linux")]
fn install_platform_store() -> keyring_core::Result<()> {
    keyring_core::set_default_store(zbus_secret_service_keyring_store::Store::new()?);
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn install_platform_store() -> keyring_core::Result<()> {
    Err(Error::NoStorageAccess(
        "no credential store for this platform".into(),
    ))
}

/// Uses an in-memory store (tests). Installed once per process, so parallel
/// tests share it instead of wiping each other's keys.
pub fn init_mock() {
    static MOCK: std::sync::Once = std::sync::Once::new();
    MOCK.call_once(|| {
        let _ = INIT.set(Ok(()));
        keyring_core::set_default_store(keyring_core::mock::Store::new().expect("mock store"));
    });
}

fn entry(provider: &str) -> Result<Entry, SecretsError> {
    init()?;
    Ok(Entry::new(SERVICE, provider)?)
}

pub fn set_api_key(provider: &str, key: &str) -> Result<(), SecretsError> {
    entry(provider)?.set_password(key.trim())?;
    Ok(())
}

pub fn delete_api_key(provider: &str) -> Result<(), SecretsError> {
    match entry(provider)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Environment variables checked when the keychain has no key (development).
fn env_vars(provider: &str) -> Vec<String> {
    let mut vars = vec![format!(
        "OFFRECORD_{}_API_KEY",
        provider.to_ascii_uppercase()
    )];
    let common = match provider {
        "xai" => Some("XAI_API_KEY"),
        "openai" => Some("OPENAI_API_KEY"),
        "anthropic" => Some("ANTHROPIC_API_KEY"),
        "gemini" => Some("GEMINI_API_KEY"),
        "openrouter" => Some("OPENROUTER_API_KEY"),
        _ => None,
    };
    vars.extend(common.map(String::from));
    vars
}

/// The stored key for `provider`, falling back to environment variables.
pub fn get_api_key(provider: &str) -> Result<Option<String>, SecretsError> {
    match entry(provider).and_then(|e| e.get_password().map_err(SecretsError::from)) {
        Ok(key) if !key.is_empty() => return Ok(Some(key)),
        Ok(_) | Err(SecretsError::Keyring(Error::NoEntry)) => {}
        Err(e) => {
            tracing::warn!(provider, "keychain lookup failed: {e}");
        }
    }
    Ok(env_vars(provider)
        .into_iter()
        .find_map(|v| std::env::var(v).ok().filter(|k| !k.trim().is_empty())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_store_round_trip() {
        init_mock();
        set_api_key("test-provider", "  sk-123 ").unwrap();
        assert_eq!(
            get_api_key("test-provider").unwrap().as_deref(),
            Some("sk-123")
        );
        delete_api_key("test-provider").unwrap();
        delete_api_key("test-provider").unwrap();
        assert_eq!(get_api_key("test-provider").unwrap(), None);
    }
}
