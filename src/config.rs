use std::path::PathBuf;

use serde::Deserialize;

/// Credentials that the user supplies. Fax does not ship with any.
#[derive(Clone, Deserialize)]
pub struct Config {
    pub google_client_id: String,
    pub google_client_secret: String,
    /// TypeSafe API key for Jev. Without it, threads stay unsorted.
    pub typesafe_api_key: Option<String>,
}

pub fn dir() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("fax")
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

/// Environment variables win over the config file.
pub fn load() -> Result<Config, String> {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let file = std::fs::read_to_string(path())
        .ok()
        .and_then(|text| serde_json::from_str::<Config>(&text).ok());

    let id = env("FAX_GOOGLE_CLIENT_ID").or(file.as_ref().map(|f| f.google_client_id.clone()));
    let secret =
        env("FAX_GOOGLE_CLIENT_SECRET").or(file.as_ref().map(|f| f.google_client_secret.clone()));
    let (Some(google_client_id), Some(google_client_secret)) = (id, secret) else {
        return Err(format!(
            "Add a Google OAuth desktop client to {}",
            path().display()
        ));
    };
    Ok(Config {
        google_client_id,
        google_client_secret,
        typesafe_api_key: env("TYPESAFE_API_KEY").or(file.and_then(|f| f.typesafe_api_key)),
    })
}
