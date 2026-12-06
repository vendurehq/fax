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
    /// Where the client secret comes from. Fax can remove only a client of
    /// `config.json`.
    pub client_from: KeySource,
    /// TypeSafe API key for Jev. Without it, threads stay unsorted.
    pub typesafe_api_key: Option<String>,
    /// Where `typesafe_api_key` comes from. `None` when there is no key.
    pub jev_key_from: Option<KeySource>,
}

/// The source of a secret. Fax can remove only a secret in the keychain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeySource {
    Env,
    File,
    Keychain,
    /// The Google client of this build.
    Build,
}

/// The fields of `config.json`. Each one is optional.
#[derive(Default, Deserialize)]
struct File {
    google_client_id: Option<String>,
    /// Only in a file of an older version. `load` moves it into the keychain.
    google_client_secret: Option<String>,
    typesafe_api_key: Option<String>,
    /// `false` turns the automatic update check off.
    check_for_updates: Option<bool>,
    /// The Undo Send hold in seconds. 0 is off. See `crate::hold`.
    undo_send_seconds: Option<u64>,
    /// `false` keeps the remote images of a mail blocked until a click.
    show_images: Option<bool>,
    /// `false` turns the notifications for new mail off.
    notify_new_mail: Option<bool>,
    /// `false` removes the count of unread inbox threads from the Dock icon.
    dock_badge: Option<bool>,
    /// `true` plays a sound for new mail. See `ui/sound.rs`.
    sound_new_mail: Option<bool>,
    /// `true` plays a sound when a message goes out.
    sound_sent: Option<bool>,
    /// `true` shows notifications only for the mail that Jev puts in "Action required".
    notify_action_only: Option<bool>,
}

/// A secret in the keychain. Tests use a fake, so that no test reaches the
/// keychain of the user.
trait Secret {
    fn get(&self) -> Option<String>;
    fn set(&self, value: &str) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

impl Secret for keyring::Entry {
    fn get(&self) -> Option<String> {
        self.get_password().ok()
    }

    fn set(&self, value: &str) -> Result<()> {
        Ok(self.set_password(value)?)
    }

    /// No entry is not an error.
    fn delete(&self) -> Result<()> {
        match self.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

pub fn dir() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("fax")
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

/// Load the configuration. For the Google client, the environment variables come
/// first, then `config.json` with the secret in the keychain, then the client of
/// this build. The client id and the secret come from the same source. For the Jev
/// key, the environment variable comes first, then `config.json`, then the keychain.
pub fn load() -> Result<Config, String> {
    let env = |name: &str| std::env::var(name).ok();
    // A test build reads no file and no keychain of the user.
    let file = if cfg!(test) {
        File::default()
    } else {
        if let Ok(entry) = client_keychain()
            && migrate(&path(), &entry).is_err()
        {
            eprintln!("fax: the client secret stays in config.json until the next start");
        }
        read(&path())
    };
    resolve(
        &env,
        file,
        BUILT_IN,
        || client_keychain().ok()?.get(),
        || keychain().ok()?.get(),
    )
}

fn read(path: &Path) -> File {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Move the client secret of an older `config.json` into the keychain: write the
/// keychain item, then remove the secret from the file. When a step fails, the
/// file keeps the secret, and the next start tries again.
fn migrate(path: &Path, keychain: &dyn Secret) -> Result<()> {
    let Some(secret) = read(path)
        .google_client_secret
        .filter(|secret| !secret.trim().is_empty())
    else {
        return Ok(());
    };
    keychain.set(secret.trim())?;
    write_fields(path, &[("google_client_secret", None)])
}

fn resolve(
    env: &dyn Fn(&str) -> Option<String>,
    file: File,
    built_in: (Option<&str>, Option<&str>),
    client_secret: impl FnOnce() -> Option<String>,
    keychain: impl FnOnce() -> Option<String>,
) -> Result<Config, String> {
    let set = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let built_in = (
        set(built_in.0.map(Into::into)),
        set(built_in.1.map(Into::into)),
    );
    let file_id = set(file.google_client_id);
    // A secret in the file is from a migration that failed. It comes first.
    let (file_secret, file_from) = match set(file.google_client_secret) {
        Some(secret) => (Some(secret), KeySource::File),
        None if file_id.is_some() => (set(client_secret()), KeySource::Keychain),
        None => (None, KeySource::Keychain),
    };
    let sources = [
        (
            set(env("FAX_GOOGLE_CLIENT_ID")),
            set(env("FAX_GOOGLE_CLIENT_SECRET")),
            KeySource::Env,
            "FAX_GOOGLE_CLIENT_ID is set, but FAX_GOOGLE_CLIENT_SECRET is not",
        ),
        (
            file_id,
            file_secret,
            file_from,
            "config.json has a client ID, but the keychain has no client secret",
        ),
        (
            built_in.0,
            built_in.1,
            KeySource::Build,
            "This build has a client ID, but no client secret",
        ),
    ];
    let (google_client_id, google_client_secret, client_from) =
        match sources.into_iter().find(|(id, ..)| id.is_some()) {
            Some((Some(id), Some(secret), from, _)) => (id, secret, from),
            Some((.., problem)) => return Err(problem.into()),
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
        client_from,
        typesafe_api_key,
        jev_key_from,
    })
}

/// Save the Google client: the secret in the keychain, the id in `config.json` of
/// the user. A test build writes no file and has no keychain.
pub fn save_client(id: &str, secret: &str) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    save_client_to(&path(), &client_keychain()?, id, secret)
}

/// Write the secret, then the id. When the write of the id fails, the keychain
/// gets its old secret again, so that the id and the secret stay one client.
fn save_client_to(path: &Path, keychain: &dyn Secret, id: &str, secret: &str) -> Result<()> {
    let old = keychain.get();
    keychain.set(secret.trim())?;
    if let Err(error) = write_client(path, id) {
        let _ = match old {
            Some(old) => keychain.set(&old),
            None => keychain.delete(),
        };
        return Err(error);
    }
    Ok(())
}

/// Remove the Google client of `config.json` and its secret in the keychain. A
/// test build writes no file and has no keychain.
pub fn remove_client() -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    remove_client_from(&path(), &client_keychain()?)
}

/// Remove the secret first. When that fails, nothing changes.
fn remove_client_from(path: &Path, keychain: &dyn Secret) -> Result<()> {
    keychain.delete()?;
    write_fields(
        path,
        &[("google_client_id", None), ("google_client_secret", None)],
    )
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
    write_fields(&path(), &[("check_for_updates", Some(on.into()))])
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
    write_fields(&path(), &[("undo_send_seconds", Some(seconds.into()))])
}

/// Whether an open mail loads its remote images. It is on when `config.json`
/// does not turn it off. A test build reads no file of the user.
pub fn shows_images() -> bool {
    cfg!(test) || read(&path()).show_images != Some(false)
}

/// Turn the remote images of mail on or off in `config.json`. A test build
/// writes no file of the user.
pub fn save_show_images(on: bool) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_fields(&path(), &[("show_images", Some(on.into()))])
}

/// Whether new mail shows a notification. It is on when `config.json` does not
/// turn it off. A test build reads no file of the user.
pub fn notifies() -> bool {
    cfg!(test) || read(&path()).notify_new_mail != Some(false)
}

/// Turn the notifications for new mail on or off in `config.json`. A test build
/// writes no file of the user.
pub fn save_notify(on: bool) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_fields(&path(), &[("notify_new_mail", Some(on.into()))])
}

/// Whether the Dock icon shows the count of unread inbox threads. It is on when
/// `config.json` does not turn it off. A test build reads no file of the user.
pub fn shows_badge() -> bool {
    cfg!(test) || read(&path()).dock_badge != Some(false)
}

/// Turn the Dock badge on or off in `config.json`. A test build writes no file
/// of the user.
pub fn save_badge(on: bool) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_fields(&path(), &[("dock_badge", Some(on.into()))])
}

/// Whether new mail plays a sound. It is off when `config.json` does not turn it
/// on. A test build reads no file of the user.
pub fn sounds_new_mail() -> bool {
    !cfg!(test) && read(&path()).sound_new_mail == Some(true)
}

/// Turn the sound for new mail on or off in `config.json`. A test build writes
/// no file of the user.
pub fn save_sound_new_mail(on: bool) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_fields(&path(), &[("sound_new_mail", Some(on.into()))])
}

/// Whether a sent message plays a sound. It is off when `config.json` does not
/// turn it on. A test build reads no file of the user.
pub fn sounds_sent() -> bool {
    !cfg!(test) && read(&path()).sound_sent == Some(true)
}

/// Turn the sound for a sent message on or off in `config.json`. A test build
/// writes no file of the user.
pub fn save_sound_sent(on: bool) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_fields(&path(), &[("sound_sent", Some(on.into()))])
}

/// Whether only the mail that Jev puts in "Action required" shows a
/// notification. It is off when `config.json` does not turn it on. A test build
/// reads no file of the user.
pub fn notifies_action_only() -> bool {
    !cfg!(test) && read(&path()).notify_action_only == Some(true)
}

/// Turn the filter "Action required only" on or off in `config.json`. A test
/// build writes no file of the user.
pub fn save_notify_action_only(on: bool) -> Result<()> {
    if cfg!(test) {
        bail!("A test build writes no configuration");
    }
    write_fields(&path(), &[("notify_action_only", Some(on.into()))])
}

/// Write the client id, and remove a client secret of an older version.
fn write_client(path: &Path, id: &str) -> Result<()> {
    write_fields(
        path,
        &[
            ("google_client_id", Some(id.trim().into())),
            ("google_client_secret", None),
        ],
    )
}

/// Set these fields in the file at `path`, or remove a field with `None`, and keep
/// its other fields. Only the user can read the file (mode 0600). The new file
/// replaces the old one in one step.
fn write_fields(path: &Path, values: &[(&str, Option<serde_json::Value>)]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut fields = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Map<_, _>>(&text).ok())
        .unwrap_or_default();
    for (name, value) in values {
        match value {
            Some(value) => fields.insert((*name).into(), value.clone()),
            None => fields.remove(*name),
        };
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

/// The keychain entry of the Google client secret. A test build has none.
fn client_keychain() -> Result<keyring::Entry> {
    if cfg!(test) {
        bail!("A test build has no keychain");
    }
    Ok(keyring::Entry::new("fax", "google-client-secret")?)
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
            show_images: None,
            notify_new_mail: None,
            dock_badge: None,
            sound_new_mail: None,
            sound_sent: None,
            notify_action_only: None,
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
        let config = resolve(&env(&[]), File::default(), NONE, || None, || None);
        assert_eq!(config.err().unwrap(), "No Google OAuth client");
    }

    #[test]
    fn the_built_in_client_is_the_last_choice() {
        let config = resolve(&env(&[]), File::default(), BUILT, || None, || None);
        assert_eq!(client(&config), pair("built-id", "built-secret"));

        let in_file = file(Some("file-id"), Some("file-secret"), None);
        let config = resolve(&env(&[]), in_file, BUILT, || None, || None);
        assert_eq!(client(&config), pair("file-id", "file-secret"));

        let variables = env(&[
            ("FAX_GOOGLE_CLIENT_ID", "env-id"),
            ("FAX_GOOGLE_CLIENT_SECRET", "env-secret"),
        ]);
        let in_file = file(Some("file-id"), Some("file-secret"), None);
        let config = resolve(&variables, in_file, BUILT, || None, || None);
        assert_eq!(client(&config), pair("env-id", "env-secret"));
    }

    #[test]
    fn the_id_and_the_secret_come_from_one_source() {
        let variables = env(&[("FAX_GOOGLE_CLIENT_ID", "env-id")]);
        let config = resolve(&variables, File::default(), BUILT, || None, || None);
        assert!(
            config
                .err()
                .unwrap()
                .contains("FAX_GOOGLE_CLIENT_SECRET is not")
        );

        let in_file = file(Some("file-id"), None, None);
        let config = resolve(&env(&[]), in_file, BUILT, || None, || None);
        assert!(config.err().unwrap().contains("no client secret"));

        let half = (Some("built-id"), None);
        let config = resolve(&env(&[]), File::default(), half, || None, || None);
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
            || None,
        );
        assert_eq!(client(&config), pair("built-id", "built-secret"));
        assert_eq!(config.unwrap().typesafe_api_key, None);
    }

    #[test]
    fn the_jev_key_comes_from_env_then_file_then_keychain() {
        let both = || file(Some("id"), Some("secret"), Some("file-key"));
        let variables = env(&[("TYPESAFE_API_KEY", "env-key")]);
        let config = resolve(&variables, both(), NONE, || None, || panic!("no keychain read")).unwrap();
        assert_eq!(config.typesafe_api_key.as_deref(), Some("env-key"));
        assert_eq!(config.jev_key_from, Some(KeySource::Env));

        let config = resolve(&env(&[]), both(), NONE, || None, || panic!("no keychain read")).unwrap();
        assert_eq!(config.typesafe_api_key.as_deref(), Some("file-key"));
        assert_eq!(config.jev_key_from, Some(KeySource::File));

        let no_key = file(Some("id"), Some("secret"), None);
        let config = resolve(&env(&[]), no_key, NONE, || None, || Some("stored-key".into())).unwrap();
        assert_eq!(config.typesafe_api_key.as_deref(), Some("stored-key"));
        assert_eq!(config.jev_key_from, Some(KeySource::Keychain));

        let no_key = file(Some("id"), Some("secret"), None);
        let config = resolve(&env(&[]), no_key, NONE, || None, || None).unwrap();
        assert_eq!(config.typesafe_api_key, None);
        assert_eq!(config.jev_key_from, None);
    }

    #[test]
    fn a_file_with_only_a_jev_key_is_read() {
        let dir = std::env::temp_dir().join(format!("fax-config-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{ "typesafe_api_key": "file-key" }"#).unwrap();
        let config = resolve(&env(&[]), read(&path), BUILT, || None, || None).unwrap();
        assert_eq!(config.typesafe_api_key.as_deref(), Some("file-key"));
        assert_eq!(config.google_client_id, "built-id");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A keychain item in memory. `fail` makes each write fail.
    #[derive(Default)]
    struct Fake {
        value: std::cell::RefCell<Option<String>>,
        fail: bool,
    }

    impl Secret for Fake {
        fn get(&self) -> Option<String> {
            self.value.borrow().clone()
        }

        fn set(&self, value: &str) -> Result<()> {
            if self.fail {
                bail!("the keychain refused it");
            }
            *self.value.borrow_mut() = Some(value.into());
            Ok(())
        }

        fn delete(&self) -> Result<()> {
            if self.fail {
                bail!("the keychain refused it");
            }
            *self.value.borrow_mut() = None;
            Ok(())
        }
    }

    fn temp_config() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("fax-config-{}", rand::random::<u64>()));
        let path = dir.join("fax/config.json");
        (dir, path)
    }

    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// The client that `load` gives for the file at `path` and this keychain.
    fn loaded(path: &Path, keychain: &Fake) -> Result<Config, String> {
        resolve(&env(&[]), read(path), NONE, || keychain.get(), || None)
    }

    const OLD: &str = r#"{ "google_client_id": "file-id", "google_client_secret": "file-secret",
        "typesafe_api_key": "file-key", "check_for_updates": false, "undo_send_seconds": 20 }"#;

    #[test]
    fn the_client_is_saved_for_the_user_only_and_keeps_the_other_fields() {
        let (dir, path) = temp_config();
        let keychain = Fake::default();
        save_client_to(&path, &keychain, " new-id ", " new-secret ").unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(keychain.get().as_deref(), Some("new-secret"));

        std::fs::write(&path, OLD).unwrap();
        save_client_to(&path, &keychain, "new-id", "new-secret").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("secret"), "{text}");
        let config = loaded(&path, &keychain).unwrap();
        assert_eq!(client(&Ok(config.clone())), pair("new-id", "new-secret"));
        assert_eq!(config.client_from, KeySource::Keychain);
        assert_eq!(config.typesafe_api_key.as_deref(), Some("file-key"));
        assert_eq!(read(&path).check_for_updates, Some(false));
        assert_eq!(read(&path).undo_send_seconds, Some(20));
        assert_eq!(mode(&path), 0o600);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_save_that_fails_keeps_the_old_client() {
        use std::os::unix::fs::PermissionsExt;

        let (dir, path) = temp_config();
        let keychain = Fake::default();
        save_client_to(&path, &keychain, "old-id", "old-secret").unwrap();

        let refused = Fake { fail: true, ..Fake::default() };
        assert!(save_client_to(&path, &refused, "new-id", "new-secret").is_err());
        assert_eq!(client(&loaded(&path, &keychain)), pair("old-id", "old-secret"));

        // The file cannot change: the keychain gets the old secret again.
        let folder = path.parent().unwrap();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert!(save_client_to(&path, &keychain, "new-id", "new-secret").is_err());
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(client(&loaded(&path, &keychain)), pair("old-id", "old-secret"));

        // Without an old secret, the new one goes away.
        let empty = Fake::default();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert!(save_client_to(&path, &empty, "new-id", "new-secret").is_err());
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(empty.get(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_migration_moves_the_secret_into_the_keychain() {
        let (dir, path) = temp_config();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, OLD).unwrap();
        let before = loaded(&path, &Fake::default()).unwrap();
        assert_eq!(before.client_from, KeySource::File);

        let keychain = Fake::default();
        migrate(&path, &keychain).unwrap();
        assert_eq!(keychain.get().as_deref(), Some("file-secret"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("file-secret"), "{text}");
        assert_eq!(mode(&path), 0o600);
        let after = loaded(&path, &keychain).unwrap();
        assert_eq!(client(&Ok(after.clone())), pair("file-id", "file-secret"));
        assert_eq!(after.client_from, KeySource::Keychain);
        assert_eq!(after.typesafe_api_key.as_deref(), Some("file-key"));
        assert_eq!(read(&path).check_for_updates, Some(false));
        assert_eq!(read(&path).undo_send_seconds, Some(20));

        // A second start changes nothing.
        let unchanged = std::fs::read_to_string(&path).unwrap();
        migrate(&path, &keychain).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), unchanged);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_migration_that_fails_keeps_a_usable_client() {
        use std::os::unix::fs::PermissionsExt;

        let (dir, path) = temp_config();
        let folder = path.parent().unwrap();
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(&path, OLD).unwrap();

        // The keychain refuses the secret: the file keeps it.
        let refused = Fake { fail: true, ..Fake::default() };
        assert!(migrate(&path, &refused).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD);
        assert_eq!(client(&loaded(&path, &refused)), pair("file-id", "file-secret"));

        // The keychain has the secret, but the file cannot change: both have it.
        let keychain = Fake::default();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert!(migrate(&path, &keychain).is_err());
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD);
        assert_eq!(keychain.get().as_deref(), Some("file-secret"));
        assert_eq!(client(&loaded(&path, &keychain)), pair("file-id", "file-secret"));

        // The next start completes it.
        migrate(&path, &keychain).unwrap();
        assert_eq!(client(&loaded(&path, &keychain)), pair("file-id", "file-secret"));

        // A file that is not JSON stays as it is.
        std::fs::write(&path, "not json").unwrap();
        migrate(&path, &keychain).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_client_id_without_a_secret_in_the_keychain_needs_setup() {
        let (dir, path) = temp_config();
        save_client_to(&path, &Fake::default(), "file-id", "file-secret").unwrap();
        let error = loaded(&path, &Fake::default()).err().unwrap();
        assert!(error.contains("the keychain has no client secret"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_remove_deletes_the_secret_and_the_id_and_keeps_the_other_fields() {
        let (dir, path) = temp_config();
        let keychain = Fake::default();
        save_client_to(&path, &keychain, "file-id", "file-secret").unwrap();
        write_fields(
            &path,
            &[
                ("typesafe_api_key", Some("file-key".into())),
                ("check_for_updates", Some(false.into())),
                ("undo_send_seconds", Some(20.into())),
            ],
        )
        .unwrap();

        let refused = Fake { fail: true, ..Fake::default() };
        *refused.value.borrow_mut() = Some("file-secret".into());
        assert!(remove_client_from(&path, &refused).is_err());
        assert_eq!(read(&path).google_client_id.as_deref(), Some("file-id"));

        remove_client_from(&path, &keychain).unwrap();
        assert_eq!(keychain.get(), None);
        assert_eq!(loaded(&path, &keychain).err().unwrap(), "No Google OAuth client");
        assert_eq!(read(&path).typesafe_api_key.as_deref(), Some("file-key"));
        assert_eq!(read(&path).check_for_updates, Some(false));
        assert_eq!(read(&path).undo_send_seconds, Some(20));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_source_of_the_client_is_known() {
        let config = resolve(&env(&[]), File::default(), BUILT, || None, || None).unwrap();
        assert_eq!(config.client_from, KeySource::Build);
        let variables = env(&[
            ("FAX_GOOGLE_CLIENT_ID", "env-id"),
            ("FAX_GOOGLE_CLIENT_SECRET", "env-secret"),
        ]);
        let config = resolve(&variables, File::default(), NONE, || None, || None).unwrap();
        assert_eq!(config.client_from, KeySource::Env);
    }

    #[test]
    fn the_update_setting_keeps_the_other_fields() {
        let (dir, path) = temp_config();
        let keychain = Fake::default();
        assert_eq!(read(&path).check_for_updates, None);
        save_client_to(&path, &keychain, "id", "secret").unwrap();
        write_fields(&path, &[("check_for_updates", Some(false.into()))]).unwrap();
        assert_eq!(read(&path).check_for_updates, Some(false));
        assert_eq!(client(&loaded(&path, &keychain)), pair("id", "secret"));
        write_fields(&path, &[("check_for_updates", Some(true.into()))]).unwrap();
        assert_eq!(read(&path).check_for_updates, Some(true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_undo_send_setting_keeps_the_other_fields() {
        let (dir, path) = temp_config();
        let keychain = Fake::default();
        assert_eq!(read(&path).undo_send_seconds, None);
        save_client_to(&path, &keychain, "id", "secret").unwrap();
        write_fields(&path, &[("undo_send_seconds", Some(0.into()))]).unwrap();
        assert_eq!(read(&path).undo_send_seconds, Some(0));
        assert_eq!(crate::hold::seconds(read(&path).undo_send_seconds), 0);
        assert_eq!(client(&loaded(&path, &keychain)), pair("id", "secret"));
        std::fs::write(&path, r#"{ "undo_send_seconds": "ten" }"#).unwrap();
        assert_eq!(read(&path).undo_send_seconds, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn images_show_unless_the_file_turns_them_off() {
        let (dir, path) = temp_config();
        assert_eq!(read(&path).show_images, None);
        write_fields(&path, &[("google_client_id", Some("id".into()))]).unwrap();
        assert_eq!(read(&path).show_images, None);
        write_fields(&path, &[("show_images", Some(false.into()))]).unwrap();
        assert_eq!(read(&path).show_images, Some(false));
        assert_eq!(read(&path).google_client_id.as_deref(), Some("id"));
        write_fields(&path, &[("show_images", Some(true.into()))]).unwrap();
        assert_eq!(read(&path).show_images, Some(true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notifications_and_the_badge_are_on_unless_the_file_turns_them_off() {
        let (dir, path) = temp_config();
        assert_eq!(read(&path).notify_new_mail, None);
        assert_eq!(read(&path).dock_badge, None);
        write_fields(&path, &[("google_client_id", Some("id".into()))]).unwrap();
        write_fields(&path, &[("notify_new_mail", Some(false.into()))]).unwrap();
        write_fields(&path, &[("dock_badge", Some(false.into()))]).unwrap();
        assert_eq!(read(&path).notify_new_mail, Some(false));
        assert_eq!(read(&path).dock_badge, Some(false));
        assert_eq!(read(&path).google_client_id.as_deref(), Some("id"));
        write_fields(&path, &[("dock_badge", Some(true.into()))]).unwrap();
        assert_eq!(read(&path).dock_badge, Some(true));
        assert_eq!(read(&path).notify_new_mail, Some(false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sounds_and_the_action_filter_are_off_unless_the_file_turns_them_on() {
        let (dir, path) = temp_config();
        let file = read(&path);
        assert_eq!((file.sound_new_mail, file.sound_sent, file.notify_action_only), (None, None, None));
        write_fields(&path, &[("dock_badge", Some(false.into()))]).unwrap();
        write_fields(&path, &[("sound_new_mail", Some(true.into()))]).unwrap();
        write_fields(&path, &[("sound_sent", Some(true.into()))]).unwrap();
        write_fields(&path, &[("notify_action_only", Some(true.into()))]).unwrap();
        let file = read(&path);
        assert_eq!(
            (file.sound_new_mail, file.sound_sent, file.notify_action_only),
            (Some(true), Some(true), Some(true))
        );
        assert_eq!(file.dock_badge, Some(false));
        write_fields(&path, &[("sound_sent", Some(false.into()))]).unwrap();
        assert_eq!(read(&path).sound_sent, Some(false));
        assert_eq!(read(&path).sound_new_mail, Some(true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_test_build_writes_no_user_file_and_has_no_keychain() {
        assert!(save_show_images(false).is_err());
        assert!(shows_images());
        assert!(save_notify(false).is_err());
        assert!(notifies());
        assert!(save_badge(false).is_err());
        assert!(shows_badge());
        assert!(save_sound_new_mail(true).is_err());
        assert!(!sounds_new_mail());
        assert!(save_sound_sent(true).is_err());
        assert!(!sounds_sent());
        assert!(save_notify_action_only(true).is_err());
        assert!(!notifies_action_only());
        assert!(save_update_check(false).is_err());
        assert!(checks_updates());
        assert!(save_undo_send(30).is_err());
        assert_eq!(undo_send_seconds(), 10);
        assert!(save_client("id", "secret").is_err());
        assert!(remove_client().is_err());
        assert!(keychain().is_err());
        assert!(client_keychain().is_err());
        assert!(store_jev_key("key").is_err());
        assert!(delete_jev_key().is_err());
    }
}
