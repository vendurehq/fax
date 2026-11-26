use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Result, bail};
use serde::de::DeserializeOwned;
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
}
