//! Google OAuth for installed apps: loopback redirect with PKCE.
//! The refresh token is kept in the system keychain.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::net;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// `gmail.modify`: read, label, archive and send. It does not permit permanent
/// deletion. `gmail.settings.basic`: create a Gmail filter for a smart filter. A
/// token without one of them needs a new sign-in.
const REQUIRED: [&str; 2] = [
    "https://www.googleapis.com/auth/gmail.modify",
    "https://www.googleapis.com/auth/gmail.settings.basic",
];
/// The scope of the photo. A sign-in from before Fax asked for it does not have it.
/// Then the photo is missing, and the sign-in stays.
pub const PROFILE_SCOPE: &str = "https://www.googleapis.com/auth/userinfo.profile";
/// The scope of IMAP. Fax uses IMAP only for the signal of new mail (see
/// `imap_idle`). A sign-in from before Fax asked for it does not have it. Then the
/// check each minute stays, and the sign-in stays. `gmail.modify` stays in the
/// list: the Gmail API calls use it, and a user can grant it without this scope.
pub const MAIL_SCOPE: &str = "https://mail.google.com/";
/// The scope of the answers to calendar invites (`calendar`). A sign-in from
/// before Fax asked for it does not have it. Then the invite card shows the event
/// without the answer buttons, and the sign-in stays.
pub const CALENDAR_SCOPE: &str = "https://www.googleapis.com/auth/calendar.events";
/// The error when a stored token has fewer scopes than Fax asks for now.
pub const NEW_PERMISSION: &str = "Fax needs a new permission. Sign in again.";

/// The scopes that a sign-in asks for, with spaces between them.
fn scope() -> String {
    format!("{} {PROFILE_SCOPE} {MAIL_SCOPE} {CALENDAR_SCOPE}", REQUIRED.join(" "))
}
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

/// The keychain entry of the refresh token. A test build has none, so that no test
/// can read, write or delete the token of the user.
fn keychain() -> Result<keyring::Entry> {
    if cfg!(test) {
        bail!("A test build has no keychain");
    }
    Ok(keyring::Entry::new("fax", "google-refresh-token")?)
}

pub fn stored_refresh_token() -> Option<String> {
    keychain().ok()?.get_password().ok()
}

pub fn sign_out() {
    if let Ok(entry) = keychain() {
        let _ = entry.delete_credential();
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
    /// The granted scopes, with spaces between them.
    #[serde(default)]
    scope: Option<String>,
}

/// A token that lacks a required scope of Fax needs a new sign-in. A token whose
/// answer has no scopes passes, and a request without the scope fails on its own.
fn check_scope(granted: Option<&str>) -> Result<()> {
    let Some(granted) = granted else {
        return Ok(());
    };
    if REQUIRED.iter().all(|scope| granted.split_whitespace().any(|g| g == *scope)) {
        Ok(())
    } else {
        bail!(NEW_PERMISSION)
    }
}

pub struct Login {
    listener: TcpListener,
    verifier: String,
    state: String,
    redirect_uri: String,
    /// Open this URL in the browser.
    pub url: String,
}

fn random_token() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

pub fn begin_login(config: &Config) -> Result<Login> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let redirect_uri = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    let verifier = random_token();
    let state = random_token();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = format!(
        "{AUTH_URL}?response_type=code&access_type=offline&prompt=consent\
         &code_challenge_method=S256&client_id={}&redirect_uri={}&scope={}\
         &code_challenge={challenge}&state={state}",
        net::encode(&config.google_client_id),
        net::encode(&redirect_uri),
        net::encode(&scope()),
    );
    Ok(Login {
        listener,
        verifier,
        state,
        redirect_uri,
        url,
    })
}

impl Login {
    /// Blocks until the browser returns to the loopback address, then
    /// exchanges the code and stores the refresh token.
    pub fn finish(self, config: &Config) -> Result<String> {
        // Poll, so that an abandoned sign-in does not hold a thread forever.
        self.listener.set_nonblocking(true)?;
        let deadline = Instant::now() + LOGIN_TIMEOUT;
        let code = loop {
            let mut stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if Instant::now() > deadline {
                        bail!("Sign-in timed out");
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            stream.set_nonblocking(false)?;
            let mut request_line = String::new();
            BufReader::new(&stream).read_line(&mut request_line)?;
            let target = request_line.split_whitespace().nth(1).unwrap_or_default();
            let query = target.split_once('?').map(|(_, q)| q).unwrap_or_default();
            let param = |name: &str| {
                query
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| net::decode(value))
            };
            let outcome = match (param("code"), param("error")) {
                (Some(code), _) if param("state").as_deref() == Some(&self.state) => Ok(code),
                (Some(_), _) => Err(anyhow!("OAuth state mismatch")),
                (None, Some(error)) => Err(anyhow!("Google refused the sign-in: {error}")),
                // Browsers also ask for /favicon.ico.
                (None, None) => {
                    let _ =
                        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                    continue;
                }
            };
            let page = if outcome.is_ok() {
                "Fax is signed in. You can close this tab."
            } else {
                "Sign-in failed. Go back to Fax and try again."
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{page}",
                page.len()
            );
            break outcome?;
        };

        let tokens: TokenResponse = net::json(net::agent().post(TOKEN_URL).send_form([
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &self.verifier),
            ("redirect_uri", &self.redirect_uri),
            ("client_id", &config.google_client_id),
            ("client_secret", &config.google_client_secret),
        ]))?;
        let refresh_token = tokens
            .refresh_token
            .context("Google returned no refresh token")?;
        keychain()?.set_password(&refresh_token)?;
        Ok(refresh_token)
    }
}

/// An access token. Its age comes from the wall clock: on macOS, `Instant` stops
/// while the computer sleeps, but the token expires at Google.
struct Access {
    token: String,
    issued: SystemTime,
    lifetime: Duration,
}

/// True while a token from `issued` with `lifetime` is valid at `now`. If the clock
/// went back, the age is not known, so the token is not valid.
fn valid(issued: SystemTime, lifetime: Duration, now: SystemTime) -> bool {
    now.duration_since(issued).is_ok_and(|age| age < lifetime)
}

pub struct Auth {
    config: Config,
    refresh_token: String,
    access: Mutex<Option<Access>>,
    /// The scopes of the last access token.
    scope: Mutex<String>,
}

impl Auth {
    pub fn new(config: Config, refresh_token: String) -> Self {
        Self {
            config,
            refresh_token,
            access: Mutex::new(None),
            scope: Mutex::default(),
        }
    }

    pub fn access_token(&self) -> Result<String> {
        let mut access = self.access.lock().unwrap();
        if let Some(cached) = access.as_ref()
            && valid(cached.issued, cached.lifetime, SystemTime::now())
        {
            return Ok(cached.token.clone());
        }
        if cfg!(test) {
            bail!("A test build sends no request");
        }
        let response = net::agent().post(TOKEN_URL).send_form([
            ("grant_type", "refresh_token"),
            ("refresh_token", &self.refresh_token),
            ("client_id", &self.config.google_client_id),
            ("client_secret", &self.config.google_client_secret),
        ]);
        let tokens: TokenResponse = match net::json(response) {
            Ok(tokens) => tokens,
            Err(error) if error.to_string().contains("invalid_grant") => {
                bail!("Google revoked the session. Sign in again.")
            }
            Err(error) => return Err(error),
        };
        check_scope(tokens.scope.as_deref())?;
        // Refresh one minute early.
        *access = Some(Access {
            token: tokens.access_token.clone(),
            issued: SystemTime::now(),
            lifetime: Duration::from_secs(tokens.expires_in.saturating_sub(60)),
        });
        *self.scope.lock().unwrap() = tokens.scope.unwrap_or_default();
        Ok(tokens.access_token)
    }

    /// A new access token after Gmail refused `refused` (HTTP 401). If another
    /// thread got a new token already, that token stays.
    pub fn renew(&self, refused: &str) -> Result<String> {
        let mut access = self.access.lock().unwrap();
        if access.as_ref().is_some_and(|cached| cached.token == refused) {
            *access = None;
        }
        drop(access);
        self.access_token()
    }

    /// True when the session has `scope`.
    pub fn permits(&self, scope: &str) -> Result<bool> {
        self.access_token()?;
        Ok(granted(&self.scope.lock().unwrap(), scope))
    }
}

fn granted(scopes: &str, scope: &str) -> bool {
    scopes.split_whitespace().any(|granted| granted == scope)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_token_without_a_scope_of_fax_needs_a_new_sign_in() {
        let old = "https://www.googleapis.com/auth/gmail.modify";
        let error = super::check_scope(Some(old)).unwrap_err().to_string();
        assert_eq!(error, super::NEW_PERMISSION);
        assert!(error.contains("Sign in again"));
        let both = "https://www.googleapis.com/auth/gmail.settings.basic \
                    https://www.googleapis.com/auth/gmail.modify";
        // The scope of the photo is not required: a sign-in without it stays.
        assert!(super::check_scope(Some(both)).is_ok());
        let photo = format!("{both} {}", super::PROFILE_SCOPE);
        assert!(super::check_scope(Some(&photo)).is_ok());
        let photo_only = format!("{old} {}", super::PROFILE_SCOPE);
        assert!(super::check_scope(Some(&photo_only)).is_err());
        // Google sends the scopes with each token. Without them, Fax tries the request.
        assert!(super::check_scope(None).is_ok());
    }

    #[test]
    fn a_sign_in_asks_for_five_scopes_and_no_other() {
        assert_eq!(
            super::scope(),
            "https://www.googleapis.com/auth/gmail.modify \
             https://www.googleapis.com/auth/gmail.settings.basic \
             https://www.googleapis.com/auth/userinfo.profile \
             https://mail.google.com/ \
             https://www.googleapis.com/auth/calendar.events"
        );
    }

    #[test]
    fn an_old_sign_in_does_not_have_the_calendar_scope_and_stays() {
        let old = "https://www.googleapis.com/auth/gmail.modify \
                   https://www.googleapis.com/auth/gmail.settings.basic \
                   https://mail.google.com/";
        assert!(super::check_scope(Some(old)).is_ok());
        assert!(!super::granted(old, super::CALENDAR_SCOPE));
        let new = format!("{old} {}", super::CALENDAR_SCOPE);
        assert!(super::granted(&new, super::CALENDAR_SCOPE));
        // The calendar scope alone does not replace the scopes of the Gmail API.
        assert!(super::check_scope(Some(super::CALENDAR_SCOPE)).is_err());
    }

    #[test]
    fn an_old_sign_in_does_not_have_the_scope_of_imap_and_stays() {
        let old = "https://www.googleapis.com/auth/gmail.modify \
                   https://www.googleapis.com/auth/gmail.settings.basic";
        assert!(super::check_scope(Some(old)).is_ok());
        assert!(!super::granted(old, super::MAIL_SCOPE));
        let new = format!("{old} {}", super::MAIL_SCOPE);
        assert!(super::granted(&new, super::MAIL_SCOPE));
        // The scope of IMAP alone does not replace the scopes of the Gmail API.
        assert!(super::check_scope(Some(super::MAIL_SCOPE)).is_err());
    }

    #[test]
    fn a_test_build_has_no_keychain() {
        assert!(super::keychain().is_err());
        assert_eq!(super::stored_refresh_token(), None);
        // This deletes nothing.
        super::sign_out();
    }

    #[test]
    fn a_token_expires_on_the_wall_clock() {
        use std::time::{Duration, SystemTime};
        let issued = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let hour = Duration::from_secs(3_540);
        assert!(super::valid(issued, hour, issued));
        assert!(super::valid(issued, hour, issued + Duration::from_secs(600)));
        // The computer slept for two hours. The monotonic clock did not move, but the wall clock did.
        assert!(!super::valid(issued, hour, issued + Duration::from_secs(7_200)));
        // The clock went back. Fax cannot know the age of the token, so it gets a new one.
        assert!(!super::valid(issued, hour, issued - Duration::from_secs(1)));
    }

    fn signed_in(token: &str, issued: std::time::SystemTime) -> super::Auth {
        let config = crate::config::Config {
            google_client_id: "client".into(),
            google_client_secret: "secret".into(),
            client_from: crate::config::KeySource::Keychain,
            typesafe_api_key: None,
            jev_key_from: None,
        };
        let auth = super::Auth::new(config, "refresh".into());
        *auth.access.lock().unwrap() = Some(super::Access {
            token: token.into(),
            issued,
            lifetime: std::time::Duration::from_secs(3_540),
        });
        auth
    }

    #[test]
    fn a_token_from_before_a_sleep_is_not_used() {
        use std::time::{Duration, SystemTime};
        let now = SystemTime::now();
        assert_eq!(signed_in("fresh", now).access_token().unwrap(), "fresh");
        // A test build gets no new token, so the error shows that Fax asked for one.
        let slept = signed_in("old", now - Duration::from_secs(7_200));
        assert_eq!(
            slept.access_token().unwrap_err().to_string(),
            "A test build sends no request"
        );
    }

    #[test]
    fn a_refused_token_is_dropped() {
        let auth = signed_in("refused", std::time::SystemTime::now());
        assert!(auth.renew("refused").is_err());
        assert!(auth.access.lock().unwrap().is_none());
        // Another thread got a new token already. It stays.
        let auth = signed_in("new", std::time::SystemTime::now());
        assert_eq!(auth.renew("refused").unwrap(), "new");
    }

    #[test]
    fn an_old_sign_in_does_not_have_the_profile_scope() {
        let old = "https://www.googleapis.com/auth/gmail.modify";
        assert!(!super::granted(old, super::PROFILE_SCOPE));
        assert!(!super::granted("", super::PROFILE_SCOPE));
        let new = format!("{old} {}", super::PROFILE_SCOPE);
        assert!(super::granted(&new, super::PROFILE_SCOPE));
    }
}
