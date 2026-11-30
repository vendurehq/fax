//! The setup file (`.faxsetup`): a Google client, a Jev key, or both, in JSON.
//! An organization gives the same credentials to its members with it. The file
//! never holds a token, an account, a mail address or a path. A file from
//! another person is hostile input, so the parse is strict.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const EXTENSION: &str = "faxsetup";
/// The largest file that Fax reads.
pub const MAX_BYTES: u64 = 16 * 1024;
const VERSION: u32 = 1;
const MAX_ID: usize = 256;
const MAX_SECRET: usize = 256;
const MAX_KEY: usize = 512;

#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    pub id: String,
    pub secret: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SetupFile {
    pub client: Option<Client>,
    pub jev_key: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    google_client: Option<RawClient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    jev_key: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClient {
    id: String,
    secret: String,
}

/// Parse a setup file. The error texts never contain a value of the file.
pub fn parse(bytes: &[u8]) -> Result<SetupFile, String> {
    const NOT_SETUP: &str = "The file is not a Fax setup file.";
    if bytes.len() as u64 > MAX_BYTES {
        return Err("The file is larger than 16 kB.".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| NOT_SETUP.to_string())?;
    // The text of a serde error can contain a value of the file. Only its kind
    // goes into the error.
    let raw: Raw = serde_json::from_str(text).map_err(|error| {
        if error.is_data() && error.to_string().starts_with("unknown field") {
            "The file has a field that Fax does not know.".to_string()
        } else {
            NOT_SETUP.to_string()
        }
    })?;
    if raw.version != VERSION {
        return Err(format!(
            "The file has format version {}. This Fax reads version {VERSION}.",
            raw.version
        ));
    }
    if raw.google_client.is_none() && raw.jev_key.is_none() {
        return Err("The file has no Google client and no Jev key.".into());
    }
    let client = match raw.google_client {
        Some(client) => {
            if client.id.len() > MAX_ID {
                return Err("The client ID in the file is too long.".into());
            }
            if !is_client_id(&client.id) {
                return Err("The client ID in the file is not the ID of a Google OAuth client.".into());
            }
            if client.secret.len() > MAX_SECRET {
                return Err("The client secret in the file is too long.".into());
            }
            if !is_token(&client.secret) {
                return Err(
                    "The client secret in the file has characters that a secret cannot have.".into(),
                );
            }
            Some(Client { id: client.id, secret: client.secret })
        }
        None => None,
    };
    if let Some(key) = &raw.jev_key {
        if key.len() > MAX_KEY {
            return Err("The Jev key in the file is too long.".into());
        }
        if !is_token(key) {
            return Err("The Jev key in the file has characters that a key cannot have.".into());
        }
    }
    Ok(SetupFile { client, jev_key: raw.jev_key })
}

/// Visible ASCII characters only: no space, no control character.
fn is_token(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Whether `id` has the form of the client ID of a Google OAuth client:
/// digits, a dash, a label, then the domain of Google for client IDs. The
/// domain is in parts, so that the binary does not contain a client ID.
pub fn is_client_id(id: &str) -> bool {
    let Some((number, rest)) = id.split_once('-') else {
        return false;
    };
    let mut labels = rest.split('.');
    let label = labels.next().unwrap_or_default();
    !number.is_empty()
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && !label.is_empty()
        && label.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && labels.eq(["apps", "googleusercontent", "com"])
}

/// The JSON text of `file`.
pub fn to_json(file: &SetupFile) -> String {
    let raw = Raw {
        version: VERSION,
        google_client: file.client.as_ref().map(|client| RawClient {
            id: client.id.clone(),
            secret: client.secret.clone(),
        }),
        jev_key: file.jev_key.clone(),
    };
    let mut text = serde_json::to_string_pretty(&raw).expect("strings serialize");
    text.push('\n');
    text
}

/// Read the setup file at `path`. The error texts never contain the path.
pub fn read(path: &Path) -> Result<SetupFile, String> {
    use std::io::Read;

    const NOT_READ: &str = "Fax could not read the file.";
    let file = std::fs::File::open(path).map_err(|_| NOT_READ.to_string())?;
    let metadata = file.metadata().map_err(|_| NOT_READ.to_string())?;
    if !metadata.is_file() {
        return Err(NOT_READ.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| NOT_READ.to_string())?;
    parse(&bytes)
}

/// Write `file` to `path`. Only the user can read the file (mode 0600). The
/// new file replaces the old one in one step and never writes through a
/// symbolic link.
pub fn write(path: &Path, file: &SetupFile) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let temporary = temporary(path);
    let written = (|| {
        // `remove_file` removes a link and not its target. `create_new` fails
        // on a link that comes back.
        let _ = std::fs::remove_file(&temporary);
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        out.write_all(to_json(file).as_bytes())?;
        out.sync_all()?;
        // `rename` replaces a link at `path`, and not its target.
        std::fs::rename(&temporary, path)
    })();
    written.map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        format!("Fax could not write the file ({}).", error.kind())
    })
}

/// The temporary file of a write, in the folder of `path`.
fn temporary(path: &Path) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(".new");
    path.with_file_name(name)
}

/// The last 4 characters of a secret, after dots. A secret with less than 12
/// characters shows no character.
pub fn mask(secret: &str) -> String {
    let count = secret.chars().count();
    if count < 12 {
        return "••••".into();
    }
    let last: String = secret.chars().skip(count - 4).collect();
    format!("••••{last}")
}

/// The path of a `file:` URL, or `None` for another URL.
pub fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    // Percent escapes only. In a URL path, `+` is a plus sign.
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client ID in the form of Google. The suffix is put together at run time,
    /// so that the source has no client ID.
    fn id() -> String {
        format!("123456789012-abc123def.{}", ["apps", "googleusercontent", "com"].join("."))
    }

    fn json(value: serde_json::Value) -> Vec<u8> {
        value.to_string().into_bytes()
    }

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-setup-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_valid_file_gives_the_client_and_the_key() {
        let file = parse(&json(serde_json::json!({
            "version": 1,
            "google_client": { "id": id(), "secret": "demo-secret-1234" },
            "jev_key": "ts_demo_0000000000",
        })))
        .unwrap();
        assert_eq!(
            file.client,
            Some(Client { id: id(), secret: "demo-secret-1234".into() })
        );
        assert_eq!(file.jev_key.as_deref(), Some("ts_demo_0000000000"));

        let only_key = parse(&json(serde_json::json!({ "version": 1, "jev_key": "ts_demo_1" })));
        assert_eq!(only_key.unwrap().client, None);
        let only_client = parse(&json(serde_json::json!({
            "version": 1,
            "google_client": { "id": id(), "secret": "demo-secret" },
        })));
        assert_eq!(only_client.unwrap().jev_key, None);
    }

    #[test]
    fn an_unknown_or_token_like_field_is_an_error_without_its_value() {
        for value in [
            serde_json::json!({ "version": 1, "jev_key": "k1", "refresh_token": "hidden-value" }),
            serde_json::json!({ "version": 1, "jev_key": "k1", "account": "ann@example.com" }),
            serde_json::json!({ "version": 1, "google_client": {
                "id": id(), "secret": "s", "access_token": "hidden-value" } }),
        ] {
            let error = parse(&json(value)).unwrap_err();
            assert!(error.contains("field that Fax does not know"), "{error}");
            assert!(!error.contains("hidden-value") && !error.contains("token"), "{error}");
            assert!(!error.contains("example.com"), "{error}");
        }
    }

    #[test]
    fn a_wrong_type_or_text_shows_no_value() {
        for bytes in [
            json(serde_json::json!({ "version": "hidden-value" })),
            json(serde_json::json!({ "version": 1, "jev_key": 5 })),
            json(serde_json::json!(["hidden-value"])),
            b"hidden-value".to_vec(),
            vec![0xff, 0xfe],
        ] {
            let error = parse(&bytes).unwrap_err();
            assert!(error.contains("not a Fax setup file"), "{error}");
            assert!(!error.contains("hidden-value"), "{error}");
        }
    }

    #[test]
    fn a_wrong_version_is_an_error() {
        let error = parse(&json(serde_json::json!({ "version": 2, "jev_key": "k1" }))).unwrap_err();
        assert_eq!(error, "The file has format version 2. This Fax reads version 1.");
        let error = parse(&json(serde_json::json!({ "jev_key": "k1" }))).unwrap_err();
        assert!(error.contains("not a Fax setup file"), "{error}");
    }

    #[test]
    fn an_empty_file_is_an_error() {
        let error = parse(&json(serde_json::json!({ "version": 1 }))).unwrap_err();
        assert_eq!(error, "The file has no Google client and no Jev key.");
    }

    #[test]
    fn a_value_that_is_too_long_is_an_error() {
        let long_key = "k".repeat(MAX_KEY + 1);
        let error = parse(&json(serde_json::json!({ "version": 1, "jev_key": long_key }))).unwrap_err();
        assert_eq!(error, "The Jev key in the file is too long.");
        assert!(parse(&json(serde_json::json!({ "version": 1, "jev_key": "k".repeat(MAX_KEY) }))).is_ok());

        let long_secret = "s".repeat(MAX_SECRET + 1);
        let error = parse(&json(serde_json::json!({
            "version": 1, "google_client": { "id": id(), "secret": long_secret } })))
        .unwrap_err();
        assert_eq!(error, "The client secret in the file is too long.");

        let long_id = format!("1-{}{}", "a".repeat(MAX_ID), &id()[22..]);
        let error = parse(&json(serde_json::json!({
            "version": 1, "google_client": { "id": long_id, "secret": "s" } })))
        .unwrap_err();
        assert_eq!(error, "The client ID in the file is too long.");
    }

    #[test]
    fn a_file_that_is_too_large_is_an_error() {
        let padding = " ".repeat(MAX_BYTES as usize);
        let bytes = format!(r#"{{ "version": 1, "jev_key": "k1" }}{padding}"#);
        assert_eq!(parse(bytes.as_bytes()).unwrap_err(), "The file is larger than 16 kB.");

        let dir = temp_dir();
        let path = dir.join("big.faxsetup");
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(read(&path).unwrap_err(), "The file is larger than 16 kB.");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_empty_value_or_one_with_spaces_or_controls_is_an_error() {
        for key in ["", " k1", "k1\n", "k\u{7}1", "k\u{e9}1"] {
            let error = parse(&json(serde_json::json!({ "version": 1, "jev_key": key }))).unwrap_err();
            assert_eq!(error, "The Jev key in the file has characters that a key cannot have.");
        }
        let error = parse(&json(serde_json::json!({
            "version": 1, "google_client": { "id": id(), "secret": "" } })))
        .unwrap_err();
        assert_eq!(error, "The client secret in the file has characters that a secret cannot have.");
    }

    #[test]
    fn the_client_id_must_have_the_form_of_google() {
        assert!(is_client_id(&id()));
        for id in [
            "",
            "123456789012-demo.apps.example.com",
            "abc-def.apps.googleusercontent.com.evil",
            "-abc.apps.googleusercontent.com",
            "123-.apps.googleusercontent.com",
            "123-ab_c.apps.googleusercontent.com",
            "123-abc.x.apps.googleusercontent.com",
            "123-abc.apps.googleusercontent.com ",
        ] {
            assert!(!is_client_id(id), "{id}");
        }
        let error = parse(&json(serde_json::json!({
            "version": 1, "google_client": { "id": "123456789012-demo.apps.example.com", "secret": "s" } })))
        .unwrap_err();
        assert_eq!(error, "The client ID in the file is not the ID of a Google OAuth client.");
    }

    #[test]
    fn the_mask_shows_only_the_last_four_characters_of_a_long_secret() {
        assert_eq!(mask("demo-secret-1234"), "••••1234");
        assert_eq!(mask("ts_demo_0000000000"), "••••0000");
        assert_eq!(mask("short-12345"), "••••");
        assert_eq!(mask(""), "••••");
        assert_eq!(mask("ääääääääää\u{e4}xyzw"), "••••xyzw");
    }

    #[test]
    fn the_export_has_only_the_chosen_parts_and_parses_again() {
        let client = Client { id: id(), secret: "demo-secret-1234".into() };
        let both = SetupFile { client: Some(client.clone()), jev_key: Some("ts_demo_1".into()) };
        let text = to_json(&both);
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "version": 1,
                "google_client": { "id": id(), "secret": "demo-secret-1234" },
                "jev_key": "ts_demo_1",
            })
        );
        assert_eq!(parse(text.as_bytes()).unwrap(), both);

        let only_key = SetupFile { client: None, jev_key: Some("ts_demo_1".into()) };
        let value: serde_json::Value = serde_json::from_str(&to_json(&only_key)).unwrap();
        assert_eq!(value, serde_json::json!({ "version": 1, "jev_key": "ts_demo_1" }));

        let only_client = SetupFile { client: Some(client), jev_key: None };
        let text = to_json(&only_client);
        assert!(!text.contains("jev_key"));
        assert_eq!(parse(text.as_bytes()).unwrap(), only_client);
    }

    #[test]
    fn the_export_is_for_the_user_only_and_replaces_a_link_not_its_target() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir();
        let file = SetupFile { client: None, jev_key: Some("ts_demo_1".into()) };
        let path = dir.join("Team.faxsetup");
        write(&path, &file).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(read(&path).unwrap(), file);

        // A link at the place of the file: the write replaces the link, and the
        // target keeps its text.
        let target = dir.join("target.txt");
        std::fs::write(&target, "keep").unwrap();
        let link = dir.join("Link.faxsetup");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write(&link, &file).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert!(!std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(read(&link).unwrap(), file);

        // A link at the place of the temporary file is removed, not followed.
        let trap = dir.join("Trap.faxsetup");
        std::os::unix::fs::symlink(&target, temporary(&trap)).unwrap();
        write(&trap, &file).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_read_error_does_not_show_the_path() {
        let dir = temp_dir();
        let error = read(&dir.join("missing-name.faxsetup")).unwrap_err();
        assert!(!error.contains("missing-name"), "{error}");
        let error = read(&dir).unwrap_err();
        assert!(!error.contains("fax-setup"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_url_gives_its_path() {
        assert_eq!(
            file_path("file:///Users/ann/Team%20Setup.faxsetup"),
            Some(PathBuf::from("/Users/ann/Team Setup.faxsetup"))
        );
        assert_eq!(
            file_path("file://localhost/tmp/a+b.faxsetup"),
            Some(PathBuf::from("/tmp/a+b.faxsetup"))
        );
        assert_eq!(file_path("https://example.com/a.faxsetup"), None);
        assert_eq!(file_path("file://host/a.faxsetup"), None);
    }
}
