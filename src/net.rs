use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Result, bail};
use serde::de::DeserializeOwned;
use serde_json::Value;
use ureq::http::Response;
use ureq::{Agent, Body};

/// Shared agent. It returns 4xx and 5xx responses as values so that
/// `json` can put the response body into the error.
pub fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into()
    })
}

pub fn json<T: DeserializeOwned>(response: Result<Response<Body>, ureq::Error>) -> Result<T> {
    let mut response = response?;
    let status = response.status();
    if !status.is_success() {
        let body = response.body_mut().read_to_string().unwrap_or_default();
        bail!("HTTP {}: {}", status.as_u16(), body.trim());
    }
    Ok(response.body_mut().read_json()?)
}

/// A response with its body read, so that a retry can look at it.
pub struct Reply {
    pub status: u16,
    pub retry_after: Option<Duration>,
    pub body: String,
}

pub fn reply(response: Result<Response<Body>, ureq::Error>) -> Result<Reply> {
    let mut response = response?;
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| parse_retry_after(value, chrono::Utc::now()));
    Ok(Reply {
        status: response.status().as_u16(),
        retry_after,
        body: response.body_mut().read_to_string().unwrap_or_default(),
    })
}

/// `Retry-After` is a number of seconds, or an HTTP date.
fn parse_retry_after(value: &str, now: chrono::DateTime<chrono::Utc>) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    (date.to_utc() - now).to_std().ok()
}

/// Total tries for one request, the first one included.
const TRIES: u32 = 4;

/// How long a request waits for Gmail. The longest wait that `Retry-After` can ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wait {
    /// The user waits for the answer. It fails when Gmail asks for more than 10 s.
    Short,
    /// Background work. It waits for up to 5 min.
    Long,
    /// A view load. A rate limit ends the request at once with `Limited`, so that the
    /// view can show the wait. Server errors get the retries of `Short`.
    Shown,
}

impl Wait {
    fn limit(self) -> Duration {
        match self {
            Wait::Short | Wait::Shown => Duration::from_secs(10),
            Wait::Long => Duration::from_secs(300),
        }
    }
}

/// Gmail limits the requests. The value is the `Retry-After` of the answer.
#[derive(Debug)]
pub struct Limited(pub Option<Duration>);

impl std::fmt::Display for Limited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Gmail limits the requests")
    }
}

impl std::error::Error for Limited {}

/// Counts of the requests of one sync or thread load, for the line on stderr.
#[derive(Default)]
pub struct Tally {
    /// The requests go to the Calendar API, not to Gmail. It names the service in the
    /// line of a rate limit.
    calendar: bool,
    requests: AtomicU32,
    retries: AtomicU32,
    retry_wait: AtomicU64,
    budget_wait: AtomicU64,
}

impl Tally {
    /// The counts of requests to the Calendar API.
    pub fn calendar() -> Self {
        Self { calendar: true, ..Self::default() }
    }

    /// The line on stderr for a rate limit. It has the status, the reason, the
    /// `Retry-After` and the wait mode only.
    fn limit_line(&self, status: u16, reason: &str, after: &str, wait: Wait) -> String {
        let service = if self.calendar { "calendar" } else { "gmail" };
        format!("fax: {service} limit: HTTP {status} {reason} retry_after={after} mode={wait:?}")
    }

    /// A retry that waits for `wait`.
    pub fn retry(&self, wait: Duration) {
        self.retries.fetch_add(1, Ordering::Relaxed);
        self.retry_wait
            .fetch_add(wait.as_millis() as u64, Ordering::Relaxed);
    }

    /// A wait for the quota budget of the app.
    pub fn budget(&self, wait: Duration) {
        self.budget_wait
            .fetch_add(wait.as_millis() as u64, Ordering::Relaxed);
    }

    /// Counts and times only. It never holds mail content.
    pub fn line(&self) -> String {
        let seconds = |ms: &AtomicU64| ms.load(Ordering::Relaxed) as f64 / 1000.0;
        format!(
            "requests={} retries={} retry_wait={:.1}s budget_wait={:.1}s",
            self.requests.load(Ordering::Relaxed),
            self.retries.load(Ordering::Relaxed),
            seconds(&self.retry_wait),
            seconds(&self.budget_wait),
        )
    }
}

/// A request that must not repeat ended in a way that does not tell if Gmail did it:
/// the connection broke, or Gmail answered with a server error.
#[derive(Debug)]
pub struct Unsure(pub String);

impl std::fmt::Display for Unsure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unsure {}

/// The request failed without an HTTP answer: the name of the host did not resolve,
/// the connection did not open, or it broke or timed out. This is how a Mac without a
/// network fails. Gmail may have done a post that failed so (see `Unsure`).
pub fn not_reached(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<ureq::Error>(),
            Some(ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed)
        ) || cause.is::<std::io::Error>()
    })
}

/// Gmail refused the access token (HTTP 401), so it did nothing. The text is the
/// error of the answer.
#[derive(Debug)]
pub struct Unauthorized(pub String);

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unauthorized {}

/// Gmail has no such object (HTTP 404). The text is the error of the answer.
#[derive(Debug)]
pub struct NotFound(pub String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFound {}

#[derive(Debug, PartialEq)]
pub enum Retry {
    No,
    /// Gmail did not accept the request, so a second try cannot do it twice.
    NotAccepted,
    /// Gmail may have done the request before it failed.
    ServerError,
}

/// The first `error.errors[].reason`, and whether any reason or the status says "rate limit".
fn google_error(body: &str) -> Option<(Option<String>, Option<String>, bool)> {
    let error = serde_json::from_str::<Value>(body)
        .ok()?
        .get("error")?
        .clone();
    let reasons: Vec<&str> = error["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["reason"].as_str())
        .collect();
    let limited = reasons
        .iter()
        .any(|reason| matches!(*reason, "rateLimitExceeded" | "userRateLimitExceeded"))
        || error["status"] == "RESOURCE_EXHAUSTED";
    let reason = reasons.first().copied().or(error["status"].as_str());
    Some((
        error["message"].as_str().map(str::to_string),
        reason.map(str::to_string),
        limited,
    ))
}

/// Which failed response of the Gmail API a second try can fix.
pub fn classify(status: u16, body: &str) -> Retry {
    let limited = || google_error(body).is_some_and(|(_, _, limited)| limited);
    match status {
        429 => Retry::NotAccepted,
        403 if limited() => Retry::NotAccepted,
        500 | 502 | 503 => Retry::ServerError,
        _ => Retry::No,
    }
}

/// The wait before retry number `retry` (0 for the first). `jitter` is in `0..1`.
pub fn backoff(retry: u32, retry_after: Option<Duration>, jitter: f64) -> Duration {
    let delay = Duration::from_secs(1 << retry).mul_f64(1.0 + jitter / 2.0);
    delay.max(retry_after.unwrap_or_default())
}

/// `HTTP 403 rateLimitExceeded: Rate Limit Exceeded`. Other bodies go in as text.
pub fn error_text(reply: &Reply) -> String {
    let status = reply.status;
    match google_error(&reply.body) {
        Some((message, reason, _)) => {
            let reason = reason
                .map(|reason| format!(" {reason}"))
                .unwrap_or_default();
            let message = message
                .map(|message| format!(": {message}"))
                .unwrap_or_default();
            format!("HTTP {status}{reason}{message}")
        }
        None => match reply.body.trim() {
            "" => format!("HTTP {status}"),
            body => format!(
                "HTTP {status}: {}",
                body.chars().take(200).collect::<String>()
            ),
        },
    }
}

/// Send a request again after backoff when Gmail asks for it. `repeatable` is true
/// when a request that may have run already is safe to send again. A wait that is
/// longer than `wait` allows ends the request with an error at once.
fn retry(
    repeatable: bool,
    wait: Wait,
    tally: &Tally,
    mut attempt: impl FnMut() -> Result<Reply>,
    mut sleep: impl FnMut(Duration),
    mut jitter: impl FnMut() -> f64,
) -> Result<Reply> {
    let mut retries = 0;
    loop {
        tally.requests.fetch_add(1, Ordering::Relaxed);
        let reply = match attempt() {
            Ok(reply) => reply,
            // The cause stays in the chain, so that `not_reached` can read it.
            Err(error) if !repeatable => {
                let text = error.to_string();
                return Err(error.context(Unsure(text)));
            }
            Err(error) => return Err(error),
        };
        if (200..300).contains(&reply.status) {
            return Ok(reply);
        }
        if reply.status == 401 {
            return Err(Unauthorized(error_text(&reply)).into());
        }
        if reply.status == 404 {
            return Err(NotFound(error_text(&reply)).into());
        }
        let class = classify(reply.status, &reply.body);
        if class == Retry::NotAccepted {
            let reason = google_error(&reply.body)
                .and_then(|(_, reason, _)| reason)
                .unwrap_or_default();
            let after = reply
                .retry_after
                .map_or("none".into(), |after| format!("{}s", after.as_secs()));
            eprintln!("{}", tally.limit_line(reply.status, &reason, &after, wait));
            if wait == Wait::Shown {
                return Err(Limited(reply.retry_after).into());
            }
        }
        let again = match class {
            Retry::NotAccepted => true,
            Retry::ServerError => repeatable,
            Retry::No => false,
        };
        retries += 1;
        if !again || retries >= TRIES {
            let text = error_text(&reply);
            if !repeatable && (500..600).contains(&reply.status) {
                return Err(Unsure(text).into());
            }
            bail!("{text}");
        }
        let delay = backoff(retries - 1, reply.retry_after, jitter());
        if delay > wait.limit() {
            bail!(
                "{}. Gmail asks to wait {} s",
                error_text(&reply),
                delay.as_secs()
            );
        }
        tally.retry(delay);
        sleep(delay);
    }
}

pub fn call(
    repeatable: bool,
    wait: Wait,
    tally: &Tally,
    attempt: impl FnMut() -> Result<Reply>,
) -> Result<Reply> {
    retry(
        repeatable,
        wait,
        tally,
        attempt,
        std::thread::sleep,
        rand::random::<f64>,
    )
}

/// Send a request with `token`. If Gmail refuses the token, Gmail did nothing, so
/// the request goes one more time with the token from `renew`. This is also correct
/// for a request that must not repeat. A second refusal is the error.
pub fn authorized(
    token: String,
    renew: impl FnOnce() -> Result<String>,
    mut send: impl FnMut(&str) -> Result<Reply>,
) -> Result<Reply> {
    match send(&token) {
        Err(error) if error.is::<Unauthorized>() => {
            eprintln!("fax: gmail refused the access token, getting a new one");
            send(&renew()?)
        }
        result => result,
    }
}

/// Percent-encode everything except RFC 3986 unreserved characters.
pub fn encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_and_decode_round_trip() {
        let raw = "http://127.0.0.1:5000/?a=b c&ü";
        assert_eq!(decode(&encode(raw)), raw);
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
        assert_eq!(decode("4%2F0Ab+c"), "4/0Ab c");
    }

    // Error bodies in the shape of the Gmail API documentation, "Resolve errors".
    fn google(code: u16, reason: &str, message: &str) -> String {
        format!(
            r#"{{"error": {{"errors": [{{"domain": "usageLimits", "reason": "{reason}",
            "message": "{message}"}}], "code": {code}, "message": "{message}"}}}}"#
        )
    }

    const RATE_LIMIT: &str = r#"{"error": {"errors": [{"domain": "usageLimits",
        "reason": "rateLimitExceeded", "message": "Rate Limit Exceeded"}],
        "code": 403, "message": "Rate Limit Exceeded"}}"#;

    fn reply_with(status: u16, body: &str) -> Reply {
        Reply {
            status,
            retry_after: None,
            body: body.to_string(),
        }
    }

    #[test]
    fn retries_rate_limits_and_server_errors() {
        let user = google(403, "userRateLimitExceeded", "User Rate Limit Exceeded");
        let exhausted = r#"{"error": {"code": 429, "message": "Quota exceeded",
            "status": "RESOURCE_EXHAUSTED"}}"#;
        let backend = google(500, "backendError", "Backend Error");
        assert_eq!(classify(403, RATE_LIMIT), Retry::NotAccepted);
        assert_eq!(classify(403, &user), Retry::NotAccepted);
        assert_eq!(classify(403, exhausted), Retry::NotAccepted);
        assert_eq!(classify(429, "Too many requests"), Retry::NotAccepted);
        assert_eq!(classify(500, &backend), Retry::ServerError);
        assert_eq!(classify(502, ""), Retry::ServerError);
        assert_eq!(classify(503, ""), Retry::ServerError);
    }

    #[test]
    fn does_not_retry_other_failures() {
        let daily = google(403, "dailyLimitExceeded", "Daily Limit Exceeded");
        let policy = google(
            403,
            "domainPolicy",
            "The domain administrators have disabled Gmail apps.",
        );
        let scope = google(403, "insufficientPermissions", "Insufficient Permission");
        for body in [daily, policy, scope, "not json".to_string(), String::new()] {
            assert_eq!(classify(403, &body), Retry::No, "{body}");
        }
        let invalid = google(401, "authError", "Invalid Credentials");
        assert_eq!(classify(401, &invalid), Retry::No);
        assert_eq!(classify(400, &google(400, "badRequest", "Bad")), Retry::No);
        assert_eq!(classify(404, ""), Retry::No);
        assert_eq!(classify(504, ""), Retry::No);
    }

    #[test]
    fn backs_off_by_doubling() {
        let delays: Vec<_> = (0..3).map(|retry| backoff(retry, None, 0.0)).collect();
        let seconds = |n| Duration::from_secs(n);
        assert_eq!(delays, [seconds(1), seconds(2), seconds(4)]);
        // Jitter adds at most half of the delay.
        assert_eq!(backoff(1, None, 0.5), Duration::from_millis(2500));
        assert!(backoff(2, None, 0.999) < seconds(6));
    }

    #[test]
    fn honors_retry_after() {
        let seconds = |n| Duration::from_secs(n);
        assert_eq!(backoff(0, Some(seconds(7)), 0.0), seconds(7));
        // A shorter value than the backoff changes nothing.
        assert_eq!(backoff(2, Some(seconds(1)), 0.0), seconds(4));
        assert_eq!(backoff(0, Some(seconds(120)), 0.0), seconds(120));
    }

    fn asking_to_wait(seconds: u64) -> Reply {
        Reply {
            retry_after: Some(Duration::from_secs(seconds)),
            ..reply_with(429, "")
        }
    }

    #[test]
    fn a_user_does_not_wait_for_a_long_retry_after() {
        let (result, waits, tries) = run_waiting(
            vec![asking_to_wait(120), reply_with(200, "{}")],
            true,
            Wait::Short,
        );
        assert_eq!(
            result.err().unwrap().to_string(),
            "HTTP 429. Gmail asks to wait 120 s"
        );
        assert_eq!((tries, waits.len()), (1, 0));
        // A short wait is fine.
        let (result, waits, _) = run_waiting(
            vec![asking_to_wait(9), reply_with(200, "{}")],
            true,
            Wait::Short,
        );
        assert!(result.is_ok());
        assert_eq!(waits, [Duration::from_secs(9)]);
    }

    #[test]
    fn background_work_waits_for_the_full_retry_after() {
        let (result, waits, _) = run_waiting(
            vec![
                asking_to_wait(120),
                asking_to_wait(120),
                reply_with(200, "{}"),
            ],
            true,
            Wait::Long,
        );
        assert!(result.is_ok());
        assert_eq!(waits, [Duration::from_secs(120); 2]);
        // It stops, and starts again later, when the wait is very long.
        let (result, waits, _) = run_waiting(vec![asking_to_wait(3_600)], true, Wait::Long);
        assert!(result.is_err());
        assert!(waits.is_empty());
    }

    #[test]
    fn a_missing_object_is_not_found_and_not_tried_again() {
        let (result, _, tries) = run(vec![reply_with(404, "")], true);
        let Err(error) = result else { panic!("a 404 is an error") };
        assert_eq!(error.to_string(), "HTTP 404");
        assert!(error.is::<NotFound>());
        assert_eq!(tries, 1);
    }

    #[test]
    fn a_post_that_may_have_run_says_so() {
        let unsure = |result: Result<Reply>| result.err().unwrap().downcast::<Unsure>().ok();
        // A server error, also a 504 that no retry covers.
        for status in [500, 503, 504] {
            let (result, _, tries) = run(vec![reply_with(status, "")], false);
            assert_eq!(unsure(result).unwrap().0, format!("HTTP {status}"));
            assert_eq!(tries, 1);
        }
        // The connection broke.
        let result = retry(
            false,
            Wait::Long,
            &Tally::default(),
            || bail!("connection reset"),
            |_| {},
            || 0.0,
        );
        assert_eq!(unsure(result).unwrap().0, "connection reset");
        // A post without a network is unsure, and its cause stays readable.
        let result = retry(
            false,
            Wait::Short,
            &Tally::default(),
            || Err(ureq::Error::HostNotFound.into()),
            |_| {},
            || 0.0,
        );
        let error = result.err().unwrap();
        assert!(not_reached(&error));
        assert_eq!(error.to_string(), "host not found");
        assert_eq!(error.downcast::<Unsure>().unwrap().0, "host not found");
        // An answer of Gmail is not a lost connection.
        let (result, _, _) = run(vec![reply_with(400, "")], false);
        assert!(!not_reached(&result.err().unwrap()));
        let (result, _, _) = run(vec![reply_with(503, "")], false);
        assert!(!not_reached(&result.err().unwrap()));
        assert!(!not_reached(&anyhow::anyhow!("Demo mode has no network")));
        // A request that is safe to repeat shows the plain error.
        let result = retry(
            true,
            Wait::Long,
            &Tally::default(),
            || bail!("timeout"),
            |_| {},
            || 0.0,
        );
        assert!(unsure(result).is_none());
        // Gmail did not take a rejected post, so the dialog can say "not sent".
        let (result, _, _) = run(
            vec![reply_with(
                403,
                &google(403, "insufficientPermissions", "Denied"),
            )],
            false,
        );
        assert!(unsure(result).is_none());
        let limited = (0..4).map(|_| reply_with(429, "")).collect();
        let (result, _, _) = run(limited, false);
        assert!(unsure(result).is_none());
    }

    /// Runs `retry` on a list of replies. Returns the result, the waits and the tries.
    fn run(replies: Vec<Reply>, repeatable: bool) -> (Result<Reply>, Vec<Duration>, usize) {
        run_waiting(replies, repeatable, Wait::Long)
    }

    fn run_waiting(
        replies: Vec<Reply>,
        repeatable: bool,
        wait: Wait,
    ) -> (Result<Reply>, Vec<Duration>, usize) {
        let mut replies = replies.into_iter();
        let mut waits = Vec::new();
        let mut tries = 0;
        let result = retry(
            repeatable,
            wait,
            &Tally::default(),
            || {
                tries += 1;
                Ok(replies.next().expect("more tries than replies"))
            },
            |wait| waits.push(wait),
            || 0.0,
        );
        (result, waits, tries)
    }

    #[test]
    fn retries_until_it_works() {
        let (result, waits, tries) = run(
            vec![
                reply_with(403, RATE_LIMIT),
                reply_with(503, ""),
                reply_with(200, "{}"),
            ],
            true,
        );
        assert_eq!(result.unwrap().status, 200);
        assert_eq!(tries, 3);
        assert_eq!(waits, [Duration::from_secs(1), Duration::from_secs(2)]);
    }

    #[test]
    fn stops_after_four_tries() {
        let replies = (0..4).map(|_| reply_with(403, RATE_LIMIT)).collect();
        let (result, waits, tries) = run(replies, true);
        assert_eq!(
            result.err().unwrap().to_string(),
            "HTTP 403 rateLimitExceeded: Rate Limit Exceeded"
        );
        assert_eq!(tries, 4);
        assert_eq!(waits.len(), 3);
        assert_eq!(waits[2], Duration::from_secs(4));
    }

    #[test]
    fn does_not_wait_on_a_permanent_failure() {
        let scope = google(403, "insufficientPermissions", "Insufficient Permission");
        let (result, waits, tries) = run(vec![reply_with(403, &scope)], true);
        assert!(result.is_err());
        assert_eq!((tries, waits.len()), (1, 0));
    }

    #[test]
    fn waits_for_retry_after() {
        let mut limited = reply_with(429, "");
        limited.retry_after = Some(Duration::from_secs(9));
        let (result, waits, _) = run(vec![limited, reply_with(200, "{}")], true);
        assert!(result.is_ok());
        assert_eq!(waits, [Duration::from_secs(9)]);
    }

    #[test]
    fn a_request_that_may_have_run_is_not_sent_twice() {
        // `repeatable` is false for a send. A 503 may come after Gmail sent the mail.
        let (result, _, tries) = run(vec![reply_with(503, "")], false);
        assert!(result.is_err());
        assert_eq!(tries, 1);
        // A rate limit means that Gmail did not take the mail, so a second try is safe.
        let (result, waits, tries) = run(
            vec![
                reply_with(429, ""),
                reply_with(403, RATE_LIMIT),
                reply_with(200, "{}"),
            ],
            false,
        );
        assert!(result.is_ok());
        assert_eq!((tries, waits.len()), (3, 2));
    }

    #[test]
    fn writes_a_short_error() {
        let text = |status, body: &str| error_text(&reply_with(status, body));
        assert_eq!(
            text(403, RATE_LIMIT),
            "HTTP 403 rateLimitExceeded: Rate Limit Exceeded"
        );
        assert_eq!(
            text(500, &google(500, "backendError", "Backend Error")),
            "HTTP 500 backendError: Backend Error"
        );
        let exhausted = r#"{"error": {"code": 429, "message": "Quota exceeded",
            "status": "RESOURCE_EXHAUSTED"}}"#;
        assert_eq!(
            text(429, exhausted),
            "HTTP 429 RESOURCE_EXHAUSTED: Quota exceeded"
        );
        assert_eq!(text(403, r#"{"error": {"code": 403}}"#), "HTTP 403");
    }

    #[test]
    fn keeps_a_body_that_is_not_json() {
        let text = |body: &str| error_text(&reply_with(502, body));
        assert_eq!(text(" Bad Gateway \n"), "HTTP 502: Bad Gateway");
        assert_eq!(text(""), "HTTP 502");
        assert_eq!(text(&"x".repeat(500)).len(), "HTTP 502: ".len() + 200);
    }

    #[test]
    fn reads_retry_after_as_seconds_or_as_a_date() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-26T10:00:00Z")
            .unwrap()
            .to_utc();
        let seconds = |n| Some(Duration::from_secs(n));
        assert_eq!(parse_retry_after("120", now), seconds(120));
        assert_eq!(parse_retry_after(" 7 ", now), seconds(7));
        assert_eq!(
            parse_retry_after("Thu, 26 Nov 2026 10:02:00 GMT", now),
            seconds(120)
        );
        // A date in the past, and text that is neither, mean no wait.
        assert_eq!(
            parse_retry_after("Thu, 26 Nov 2026 09:00:00 GMT", now),
            None
        );
        assert_eq!(parse_retry_after("soon", now), None);
    }

    #[test]
    fn a_view_load_gets_a_rate_limit_at_once() {
        let limited = |result: Result<Reply>| result.err().unwrap().downcast::<Limited>().ok();
        // The view says that Gmail limits the requests, and tries again itself.
        let (result, waits, tries) = run_waiting(
            vec![asking_to_wait(5), reply_with(200, "{}")],
            true,
            Wait::Shown,
        );
        assert_eq!(limited(result).unwrap().0, Some(Duration::from_secs(5)));
        assert_eq!((tries, waits.len()), (1, 0));
        let (result, _, _) = run_waiting(vec![reply_with(403, RATE_LIMIT)], true, Wait::Shown);
        assert_eq!(limited(result).unwrap().0, None);
        // A server error is not a limit. It gets the short retries.
        let (result, waits, _) = run_waiting(
            vec![reply_with(503, ""), reply_with(200, "{}")],
            true,
            Wait::Shown,
        );
        assert!(result.is_ok());
        assert_eq!(waits, [Duration::from_secs(1)]);
    }

    #[test]
    fn a_refused_token_gets_one_more_try_with_a_new_token() {
        let invalid = google(401, "authError", "Invalid Credentials");
        for repeatable in [true, false] {
            let mut sent = Vec::new();
            let mut renewed = 0;
            let result = authorized(
                "old".into(),
                || {
                    renewed += 1;
                    Ok("new".into())
                },
                |token| {
                    sent.push(if token == "old" { "old" } else { "new" });
                    let status = if token == "old" { 401 } else { 200 };
                    run(vec![reply_with(status, &invalid)], repeatable).0
                },
            );
            assert_eq!(result.unwrap().status, 200);
            assert_eq!((sent, renewed), (vec!["old", "new"], 1));
        }
        // A second 401 is the error. The text stays as before.
        let mut tries = 0;
        let result = authorized(
            "old".into(),
            || Ok("new".into()),
            |_| {
                tries += 1;
                run(vec![reply_with(401, &invalid)], false).0
            },
        );
        assert_eq!(tries, 2);
        let error = result.err().unwrap();
        assert_eq!(error.to_string(), "HTTP 401 authError: Invalid Credentials");
        // Gmail refused the request, so it is not a request that may have run.
        assert!(error.downcast::<Unsure>().is_err());
        // A failed renewal is the error, and the request does not go again.
        let mut tries = 0;
        let result = authorized(
            "old".into(),
            || bail!("Google revoked the session. Sign in again."),
            |_| {
                tries += 1;
                Err(Unauthorized("HTTP 401".into()).into())
            },
        );
        assert_eq!(tries, 1);
        assert_eq!(
            result.err().unwrap().to_string(),
            "Google revoked the session. Sign in again."
        );
        // Other failures do not get a new token.
        let result = authorized(
            "old".into(),
            || panic!("no new token"),
            |_| Ok(reply_with(200, "{}")),
        );
        assert!(result.is_ok());
    }

    #[test]
    fn a_calendar_limit_names_calendar_and_a_gmail_limit_names_gmail() {
        let line = |tally: Tally| tally.limit_line(429, "rateLimitExceeded", "3s", Wait::Short);
        assert_eq!(
            line(Tally::default()),
            "fax: gmail limit: HTTP 429 rateLimitExceeded retry_after=3s mode=Short"
        );
        assert_eq!(
            line(Tally::calendar()),
            "fax: calendar limit: HTTP 429 rateLimitExceeded retry_after=3s mode=Short"
        );
    }

    #[test]
    fn counts_the_requests_and_the_waits() {
        let tally = Tally::default();
        let mut replies = vec![
            reply_with(503, ""),
            asking_to_wait(3),
            reply_with(200, "{}"),
        ]
        .into_iter();
        let result = retry(
            true,
            Wait::Long,
            &tally,
            || Ok(replies.next().unwrap()),
            |_| {},
            || 0.0,
        );
        assert!(result.is_ok());
        tally.budget(Duration::from_millis(1_500));
        assert_eq!(
            tally.line(),
            "requests=3 retries=2 retry_wait=4.0s budget_wait=1.5s"
        );
    }
}
