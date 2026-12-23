//! API keys in the operating system's credential store.
//!
//! Keys are stored under the service `app.offrecord` with the provider id as
//! the account (`xai`, `openai`, `anthropic`...). For development the CLI also
//! accepts the providers' usual environment variables.
//!
//! On macOS, reading a key's secret makes the system ask the user for the
//! keychain password whenever the app's code signature is not one the item
//! trusts, which is every new build of an unsigned app. So whether a key
//! exists is answered from the item's attributes, which never asks, and a key
//! is read only when a request needs it, then kept in memory for the rest of
//! the process.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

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

/// The store can tell whether a key exists without reading it (the macOS
/// keychain). Other stores, and the test mock, answer by reading the key.
static PRESENCE_BY_SEARCH: AtomicBool = AtomicBool::new(false);

/// The tests' in-memory store is in use, and keys come from it alone.
static MOCKED: AtomicBool = AtomicBool::new(false);

/// Keys read or saved by this process, so each is read from the store at
/// most once. Another process changing a key (the CLI) is seen after a
/// restart.
static CACHE: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn cached(provider: &str) -> Option<String> {
    CACHE.lock().expect("key cache").get(provider).cloned()
}

fn remember(provider: &str, key: Option<&str>) {
    let mut cache = CACHE.lock().expect("key cache");
    match key {
        Some(key) => cache.insert(provider.to_string(), key.to_string()),
        None => cache.remove(provider),
    };
}

/// Installs the platform credential store (once per process).
pub fn init() -> Result<(), SecretsError> {
    INIT.get_or_init(|| install_platform_store().map_err(|e| e.to_string()))
        .clone()
        .map_err(SecretsError::Store)
}

#[cfg(target_os = "macos")]
fn install_platform_store() -> keyring_core::Result<()> {
    keyring_core::set_default_store(apple_native_keyring_store::keychain::Store::new()?);
    // Its search loads item attributes only, never the secret.
    PRESENCE_BY_SEARCH.store(true, Ordering::Relaxed);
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
/// tests share it instead of wiping each other's keys. From then on keys in the
/// environment don't count: with a developer's real key there, a test whose
/// mocked provider fails would go on to the real service of the next one.
pub fn init_mock() {
    static MOCK: std::sync::Once = std::sync::Once::new();
    MOCK.call_once(|| {
        MOCKED.store(true, Ordering::Relaxed);
        let _ = INIT.set(Ok(()));
        keyring_core::set_default_store(keyring_core::mock::Store::new().expect("mock store"));
    });
}

fn entry(provider: &str) -> Result<Entry, SecretsError> {
    init()?;
    Ok(Entry::new(SERVICE, provider)?)
}

pub fn set_api_key(provider: &str, key: &str) -> Result<(), SecretsError> {
    let key = key.trim();
    entry(provider)?.set_password(key)?;
    remember(provider, Some(key));
    Ok(())
}

pub fn delete_api_key(provider: &str) -> Result<(), SecretsError> {
    remember(provider, None);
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

fn env_key(provider: &str) -> Option<String> {
    if MOCKED.load(Ordering::Relaxed) {
        return None;
    }
    env_vars(provider)
        .into_iter()
        .find_map(|v| std::env::var(v).ok().filter(|k| !k.trim().is_empty()))
}

/// The stored key for `provider`, falling back to environment variables.
/// Reads the store at most once per process; on macOS the first read of a
/// new unsigned build asks for the keychain password, so call this only
/// when a request needs the key (see [`has_api_key`]).
pub fn get_api_key(provider: &str) -> Result<Option<String>, SecretsError> {
    if let Some(key) = cached(provider) {
        return Ok(Some(key));
    }
    match entry(provider).and_then(|e| e.get_password().map_err(SecretsError::from)) {
        Ok(key) if !key.is_empty() => {
            remember(provider, Some(&key));
            return Ok(Some(key));
        }
        Ok(_) | Err(SecretsError::Keyring(Error::NoEntry)) => {}
        Err(e) => {
            tracing::warn!(provider, "keychain lookup failed: {e}");
        }
    }
    Ok(env_key(provider))
}

/// Whether a key is stored for `provider` in the macOS keychain, answered
/// from the item's attributes so the user is never asked for a password.
fn stored_without_reading(provider: &str) -> Result<bool, SecretsError> {
    init()?;
    let spec = HashMap::from([("service", SERVICE), ("user", provider)]);
    Ok(Entry::search(&spec)?.iter().any(|e| {
        e.get_specifiers()
            .is_some_and(|(service, user)| service == SERVICE && user == provider)
    }))
}

/// Whether a key is available for `provider` (stored or in the environment),
/// for deciding which providers can be used. Never reads a stored key on
/// macOS, so it never asks for the keychain password.
pub fn has_api_key(provider: &str) -> bool {
    if cached(provider).is_some() {
        return true;
    }
    // Installing the store is what tells whether it can be searched. Without
    // it, work that goes on right after a launch read the key to see if there
    // is one, and macOS asked for the password.
    let _ = init();
    if !PRESENCE_BY_SEARCH.load(Ordering::Relaxed) {
        return get_api_key(provider).ok().flatten().is_some();
    }
    let stored = stored_without_reading(provider).unwrap_or_else(|e| {
        tracing::warn!(provider, "keychain search failed: {e}");
        false
    });
    stored || env_key(provider).is_some()
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::providers::PROVIDERS;

    const KEYS_IN_ENV: &str = "OFFRECORD_TEST_KEYS_IN_ENV";

    /// A process of its own: the test below starts this binary again with
    /// keys in the environment, which a running process can't safely change.
    /// Without them (a normal test run) it does nothing.
    #[test]
    fn process_with_keys_in_its_environment() {
        if std::env::var_os(KEYS_IN_ENV).is_none() {
            return;
        }
        // Outside of tests they count.
        assert_eq!(env_key("openai").as_deref(), Some("made-up"));
        init_mock();
        for p in PROVIDERS {
            assert!(!has_api_key(p.id), "{}", p.id);
            assert_eq!(get_api_key(p.id).unwrap(), None, "{}", p.id);
        }
    }

    #[test]
    fn tests_never_use_keys_from_the_environment() {
        let vars = PROVIDERS.iter().flat_map(|p| env_vars(p.id));
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "secrets::tests::process_with_keys_in_its_environment",
            ])
            .env(KEYS_IN_ENV, "1")
            .envs(vars.map(|v| (v, "made-up")))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{said}");
        // Not a name that matches no test.
        assert!(said.contains("1 passed"), "{said}");
    }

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

    #[test]
    fn presence_follows_saving_and_deleting() {
        init_mock();
        assert!(!has_api_key("presence-test"));
        set_api_key("presence-test", "sk-1").unwrap();
        assert!(has_api_key("presence-test"));
        // Served from memory after the first read.
        assert_eq!(cached("presence-test").as_deref(), Some("sk-1"));
        set_api_key("presence-test", "sk-2").unwrap();
        assert_eq!(
            get_api_key("presence-test").unwrap().as_deref(),
            Some("sk-2")
        );
        delete_api_key("presence-test").unwrap();
        assert!(!has_api_key("presence-test"));
        assert_eq!(cached("presence-test"), None);
    }
}
