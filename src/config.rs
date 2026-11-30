use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::Deserialize;

/// The Google OAuth client of this build, if the build has one. `build.rs` makes
/// Cargo build again when the variables change. Fax never prints these values.
const BUILT_IN: (Option<&str>, Option<&str>) = (
    option_env!("FAX_GOOGLE_CLIENT_ID"),
    option_env!("FAX_GOOGLE_CLIENT_SECRET"),
);

/// The Google OAuth client and the Jev key.
#[derive(Clone)]
pub struct Config {
    pub google_client_id: String,
    pub google_client_secret: String,
    /// TypeSafe API key for Jev. Without it, threads stay unsorted.
    pub typesafe_api_key: Option<String>,
    /// Where `typesafe_api_key` comes from. `None` when there is no key.
    pub jev_key_from: Option<KeySource>,
}

/// The source of the Jev key. Fax can remove only a key in the keychain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeySource {
    Env,
    File,
    Keychain,
}

/// The fields of `config.json`. Each one is optional.
#[derive(Default, Deserialize)]
struct File {
    google_client_id: Option<String>,
    google_client_secret: Option<String>,
    typesafe_api_key: Option<String>,
    /// `false` turns the automatic update check off.
    check_for_updates: Option<bool>,
    /// The Undo Send hold in seconds. 0 is off. See `crate::hold`.
    undo_send_seconds: Option<u64>,
}

pub fn dir() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("fax")
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

/// Load the configuration. For the Google client, the environment variables come
/// first, then `config.json`, then the client of this build. The client id and the
/// secret come from the same source. For the Jev key, the environment variable comes
/// first, then `config.json`, then the keychain.
pub fn load() -> Result<Config, String> {
    let env = |name: &str| std::env::var(name).ok();
    // A test build reads no file and no keychain of the user.
    let file = if cfg!(test) {
        File::default()
    } else {
        read(&path())
    };
    resolve(&env, file, BUILT_IN, || {
        keychain().ok()?.get_password().ok()
    })
}

fn read(path: &Path) -> File {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn resolve(
    env: &dyn Fn(&str) -> Option<String>,
    file: File,
    built_in: (Option<&str>, Option<&str>),
    keychain: impl FnOnce() -> Option<String>,
) -> Result<Config, String> {
    let set = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let built_in = (
        set(built_in.0.map(Into::into)),
        set(built_in.1.map(Into::into)),
    );
    let sources = [
        (
            set(env("FAX_GOOGLE_CLIENT_ID")),
            set(env("FAX_GOOGLE_CLIENT_SECRET")),
            "FAX_GOOGLE_CLIENT_ID is set, but FAX_GOOGLE_CLIENT_SECRET is not",
        ),
        (
            set(file.google_client_id),
            set(file.google_client_secret),
            "config.json has a client ID, but no client secret",
        ),
        (
            built_in.0,
            built_in.1,
            "This build has a client ID, but no client secret",
        ),
    ];
    let (google_client_id, google_client_secret) =
        match sources.into_iter().find(|(id, _, _)| id.is_some()) {
            Some((Some(id), Some(secret), _)) => (id, secret),
            Some((_, _, problem)) => return Err(problem.into()),
            None => return Err("No Google OAuth client".into()),
        };
    let (typesafe_api_key, jev_key_from) =
        match (set(env("TYPESAFE_API_KEY")), set(file.typesafe_api_key)) {
            (Some(key), _) => (Some(key), Some(KeySource::Env)),
            (None, Some(key)) => (Some(key), Some(KeySource::File)),
            (None, None) => match set(keychain()) {
                Some(key) => (Some(key), Some(KeySource::Keychain)),
                None => (None, None),
            },
        };
    Ok(Config {
        google_client_id,
        google_client_secret,
        typesafe_api_key,
        jev_key_from,
    })
}

/// Write the Google client to `config.json` of the user. A test build writes no
/// file of the user.
pub fn save_client(id: &str, secret: &str) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_client(&path(), id, secret)
}

/// Whether the automatic update check is on. It is on when `config.json` does not
/// turn it off. A test build reads no file of the user.
pub fn checks_updates() -> bool {
    cfg!(test) || read(&path()).check_for_updates != Some(false)
}

/// Turn the automatic update check on or off in `config.json`. A test build writes
/// no file of the user.
pub fn save_update_check(on: bool) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_fields(&path(), &[("check_for_updates", on.into())])
}

/// The Undo Send hold in seconds, from `config.json`. A test build reads no file
/// of the user and gets the default.
pub fn undo_send_seconds() -> u64 {
    let value = if cfg!(test) { None } else { read(&path()).undo_send_seconds };
    crate::hold::seconds(value)
}

/// Save the Undo Send hold in `config.json`. A test build writes no file of the user.
pub fn save_undo_send(seconds: u64) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_fields(&path(), &[("undo_send_seconds", seconds.into())])
}

fn write_client(path: &Path, id: &str, secret: &str) -> Result<()> {
    write_fields(
        path,
        &[
            ("google_client_id", id.trim().into()),
            ("google_client_secret", secret.trim().into()),
        ],
    )
}

/// Set these fields in the file at `path`, and keep its other fields. Only the user
/// can read the file (mode 0600). The new file replaces the old one in one step.
fn write_fields(path: &Path, values: &[(&str, serde_json::Value)]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut fields = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Map<_, _>>(&text).ok())
        .unwrap_or_default();
    for (name, value) in values {
        fields.insert((*name).into(), value.clone());
    }
    let text = serde_json::to_string_pretty(&fields)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.new");
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// The keychain entry of the Jev key. A test build has none, so that no test can
/// read, write or delete the key of the user.
fn keychain() -> Result<keyring::Entry> {
    if cfg!(test) {
        bail!("A test build has no keychain");
    }
    Ok(keyring::Entry::new("fax", "typesafe-api-key")?)
}

pub fn store_jev_key(key: &str) -> Result<()> {
    keychain()?.set_password(key.trim())?;
    Ok(())
}

pub fn delete_jev_key() -> Result<()> {
    keychain()?.delete_credential()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const NONE: (Option<&str>, Option<&str>) = (None, None);
    const BUILT: (Option<&str>, Option<&str>) = (Some("built-id"), Some("built-secret"));

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    fn file(id: Option<&str>, secret: Option<&str>, key: Option<&str>) -> File {
        File {
            google_client_id: id.map(Into::into),
            google_client_secret: secret.map(Into::into),
            typesafe_api_key: key.map(Into::into),
            check_for_updates: None,
            undo_send_seconds: None,
        }
    }

    fn client(config: &Result<Config, String>) -> (String, String) {
        let config = config.as_ref().unwrap();
        (
            config.google_client_id.clone(),
            config.google_client_secret.clone(),
        )
    }

    fn pair(id: &str, secret: &str) -> (String, String) {
        (id.into(), secret.into())
    }

    #[test]
    fn without_a_client_the_app_needs_setup() {
        let config = resolve(&env(&[]), File::default(), NONE, || None);
        assert_eq!(config.err().unwrap(), "No Google OAuth client");
    }

    #[test]
    fn the_built_in_client_is_the_last_choice() {
        let config = resolve(&env(&[]), File::default(), BUILT, || None);
        assert_eq!(client(&config), pair("built-id", "built-secret"));

        let in_file = file(Some("file-id"), Some("file-secret"), None);
        let config = resolve(&env(&[]), in_file, BUILT, || None);
        assert_eq!(client(&config), pair("file-id", "file-secret"));

        let variables = env(&[
            ("FAX_GOOGLE_CLIENT_ID", "env-id"),
            ("FAX_GOOGLE_CLIENT_SECRET", "env-secret"),
        ]);
        let in_file = file(Some("file-id"), Some("file-secret"), None);
        let config = resolve(&variables, in_file, BUILT, || None);
        assert_eq!(client(&config), pair("env-id", "env-secret"));
    }

    #[test]
    fn the_id_and_the_secret_come_from_one_source() {
        let variables = env(&[("FAX_GOOGLE_CLIENT_ID", "env-id")]);
        let config = resolve(&variables, File::default(), BUILT, || None);
        assert!(
            config
                .err()
                .unwrap()
                .contains("FAX_GOOGLE_CLIENT_SECRET is not")
        );

        let in_file = file(Some("file-id"), None, None);
        let config = resolve(&env(&[]), in_file, BUILT, || None);
        assert!(config.err().unwrap().contains("no client secret"));

        let half = (Some("built-id"), None);
        let config = resolve(&env(&[]), File::default(), half, || None);
        assert!(config.is_err());
    }

    #[test]
    fn an_empty_value_counts_as_no_value() {
        let variables = env(&[
            ("FAX_GOOGLE_CLIENT_ID", ""),
            ("FAX_GOOGLE_CLIENT_SECRET", ""),
            ("TYPESAFE_API_KEY", " "),
        ]);
        let config = resolve(
            &variables,
            file(Some(""), Some(""), Some("")),
            BUILT,
            || None,
        );
        assert_eq!(client(&config), pair("built-id", "built-secret"));
        assert_eq!(config.unwrap().typesafe_api_key, None);
    }

    #[test]
    fn the_jev_key_comes_from_env_then_file_then_keychain() {
        let both = || file(Some("id"), Some("secret"), Some("file-key"));
        let variables = env(&[("TYPESAFE_API_KEY", "env-key")]);
        let config = resolve(&variables, both(), NONE, || panic!("no keychain read")).unwrap();
        assert_eq!(config.typesafe_api_key.as_deref(), Some("env-key"));
        assert_eq!(config.jev_key_from, Some(KeySource::Env));

        let config = resolve(&env(&[]), both(), NONE, || panic!("no keychain read")).unwrap();
        assert_eq!(config.typesafe_api_key.as_deref(), Some("file-key"));
        assert_eq!(config.jev_key_from, Some(KeySource::File));

        let no_key = file(Some("id"), Some("secret"), None);
        let config = resolve(&env(&[]), no_key, NONE, || Some("stored-key".into())).unwrap();
        assert_eq!(config.typesafe_api_key.as_deref(), Some("stored-key"));
        assert_eq!(config.jev_key_from, Some(KeySource::Keychain));

        let no_key = file(Some("id"), Some("secret"), None);
        let config = resolve(&env(&[]), no_key, NONE, || None).unwrap();
        assert_eq!(config.typesafe_api_key, None);
        assert_eq!(config.jev_key_from, None);
    }

    #[test]
    fn a_file_with_only_a_jev_key_is_read() {
        let dir = std::env::temp_dir().join(format!("fax-config-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{ "typesafe_api_key": "file-key" }"#).unwrap();
        let config = resolve(&env(&[]), read(&path), BUILT, || None).unwrap();
        assert_eq!(config.typesafe_api_key.as_deref(), Some("file-key"));
        assert_eq!(config.google_client_id, "built-id");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_client_is_saved_for_the_user_only_and_keeps_the_jev_key() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("fax-config-{}", rand::random::<u64>()));
        let path = dir.join("fax/config.json");
        write_client(&path, " new-id ", "new-secret").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        std::fs::write(
            &path,
            r#"{ "google_client_id": "old", "typesafe_api_key": "file-key" }"#,
        )
        .unwrap();
        write_client(&path, "new-id", "new-secret").unwrap();
        let config = resolve(&env(&[]), read(&path), NONE, || None).unwrap();
        assert_eq!(client(&Ok(config.clone())), pair("new-id", "new-secret"));
        assert_eq!(config.typesafe_api_key.as_deref(), Some("file-key"));
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_update_setting_keeps_the_other_fields() {
        let dir = std::env::temp_dir().join(format!("fax-config-{}", rand::random::<u64>()));
        let path = dir.join("config.json");
        assert_eq!(read(&path).check_for_updates, None);
        write_client(&path, "id", "secret").unwrap();
        write_fields(&path, &[("check_for_updates", false.into())]).unwrap();
        assert_eq!(read(&path).check_for_updates, Some(false));
        let config = resolve(&env(&[]), read(&path), NONE, || None).unwrap();
        assert_eq!(client(&Ok(config)), pair("id", "secret"));
        write_fields(&path, &[("check_for_updates", true.into())]).unwrap();
        assert_eq!(read(&path).check_for_updates, Some(true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_undo_send_setting_keeps_the_other_fields() {
        let dir = std::env::temp_dir().join(format!("fax-config-{}", rand::random::<u64>()));
        let path = dir.join("config.json");
        assert_eq!(read(&path).undo_send_seconds, None);
        write_client(&path, "id", "secret").unwrap();
        write_fields(&path, &[("undo_send_seconds", 0.into())]).unwrap();
        assert_eq!(read(&path).undo_send_seconds, Some(0));
        assert_eq!(crate::hold::seconds(read(&path).undo_send_seconds), 0);
        let config = resolve(&env(&[]), read(&path), NONE, || None).unwrap();
        assert_eq!(client(&Ok(config)), pair("id", "secret"));
        std::fs::write(&path, r#"{ "undo_send_seconds": "ten" }"#).unwrap();
        assert_eq!(read(&path).undo_send_seconds, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_test_build_writes_no_user_file_and_has_no_keychain() {
        assert!(save_update_check(false).is_err());
        assert!(checks_updates());
        assert!(save_undo_send(30).is_err());
        assert_eq!(undo_send_seconds(), 10);
        assert!(save_client("id", "secret").is_err());
        assert!(keychain().is_err());
        assert!(store_jev_key("key").is_err());
        assert!(delete_jev_key().is_err());
    }
}
