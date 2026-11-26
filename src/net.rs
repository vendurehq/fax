use std::sync::OnceLock;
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
        .and_then(|value| value.trim().parse().ok())
        .map(Duration::from_secs);
    Ok(Reply {
        status: response.status().as_u16(),
        retry_after,
        body: response.body_mut().read_to_string().unwrap_or_default(),
    })
}

/// Total tries for one request, the first one included.
const TRIES: u32 = 4;
const MAX_DELAY: Duration = Duration::from_secs(30);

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
    delay.max(retry_after.unwrap_or_default()).min(MAX_DELAY)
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
/// when a request that may have run already is safe to send again.
fn retry(
    repeatable: bool,
    mut attempt: impl FnMut() -> Result<Reply>,
    mut sleep: impl FnMut(Duration),
    mut jitter: impl FnMut() -> f64,
) -> Result<Reply> {
    let mut retries = 0;
    loop {
        let reply = attempt()?;
        if (200..300).contains(&reply.status) {
            return Ok(reply);
        }
        let again = match classify(reply.status, &reply.body) {
            Retry::NotAccepted => true,
            Retry::ServerError => repeatable,
            Retry::No => false,
        };
        retries += 1;
        if !again || retries >= TRIES {
            bail!("{}", error_text(&reply));
        }
        sleep(backoff(retries - 1, reply.retry_after, jitter()));
    }
}

pub fn call(repeatable: bool, attempt: impl FnMut() -> Result<Reply>) -> Result<Reply> {
    retry(repeatable, attempt, std::thread::sleep, rand::random::<f64>)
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
    fn honors_retry_after_up_to_a_limit() {
        let seconds = |n| Duration::from_secs(n);
        assert_eq!(backoff(0, Some(seconds(7)), 0.0), seconds(7));
        // A shorter value than the backoff changes nothing.
        assert_eq!(backoff(2, Some(seconds(1)), 0.0), seconds(4));
        assert_eq!(backoff(0, Some(seconds(600)), 0.0), MAX_DELAY);
    }

    /// Runs `retry` on a list of replies. Returns the result, the waits and the tries.
    fn run(replies: Vec<Reply>, repeatable: bool) -> (Result<Reply>, Vec<Duration>, usize) {
        let mut replies = replies.into_iter();
        let mut waits = Vec::new();
        let mut tries = 0;
        let result = retry(
            repeatable,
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
}
