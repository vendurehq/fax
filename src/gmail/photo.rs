//! The photo of the account. The OpenID Connect userinfo endpoint of Google gives
//! the URL of the photo with the scope `userinfo.profile`
//! (<https://developers.google.com/identity/openid-connect/openid-connect#obtaininguserprofileinformation>).
//! A second request without a token gets the image. The photo is hostile input:
//! only a PNG or a JPEG from a Google host, with a size limit, goes to GPUI.

use std::io::Read;

use anyhow::{Context, Result, bail, ensure};
use gpui_kit::{Image, ImageFormat};
use serde_json::Value;
use ureq::http::Uri;

use super::Gmail;
use crate::{focus_guard, net, oauth};

const USERINFO: &str = "https://openidconnect.googleapis.com/v1/userinfo";
/// The largest image, in bytes. Google sends a photo of 96 × 96 pixels.
const MAX_BYTES: usize = 256 * 1024;
/// The largest width and height, in pixels.
const MAX_SIDE: u32 = 1024;

impl Gmail {
    /// The photo of the account. `None` when the session does not have the scope of
    /// the photo, or the account has no photo.
    pub fn photo(&self) -> Result<Option<Image>> {
        if cfg!(test) || focus_guard::in_capture() {
            bail!("A test build and a capture send no request");
        }
        let auth = self.auth.as_ref().context("Demo mode has no network")?;
        if !auth.permits(oauth::PROFILE_SCOPE)? {
            return Ok(None);
        }
        let token = auth.access_token()?;
        let request = net::agent()
            .get(USERINFO)
            .header("Authorization", format!("Bearer {token}"));
        let info: Value = net::json(request.call())?;
        let Some(url) = info["picture"].as_str() else {
            return Ok(None);
        };
        ensure!(allowed(url), "The photo is not on a Google host");
        // A redirect could go to another host.
        let response = net::agent()
            .get(url)
            .config()
            .max_redirects(0)
            .build()
            .call()?;
        ensure!(response.status().is_success(), "HTTP {}", response.status());
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(Some(Image::from_bytes(check(&bytes)?, bytes)))
    }
}

/// True for an `https` URL on a host below `googleusercontent.com`, without a user
/// or a port.
fn allowed(url: &str) -> bool {
    let Ok(uri) = url.parse::<Uri>() else {
        return false;
    };
    let Some(authority) = uri.authority() else {
        return false;
    };
    uri.scheme_str() == Some("https")
        && !authority.as_str().contains('@')
        && authority.port().is_none()
        && authority
            .host()
            .to_ascii_lowercase()
            .ends_with(".googleusercontent.com")
}

/// The format of an image that is in the limits.
fn check(bytes: &[u8]) -> Result<ImageFormat> {
    ensure!(bytes.len() <= MAX_BYTES, "The photo is too large");
    let (format, width, height) = size(bytes).context("The photo is not a PNG or a JPEG")?;
    ensure!(
        (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height),
        "The photo is too large"
    );
    Ok(format)
}

/// The format, the width and the height from the header of a PNG or a JPEG.
fn size(bytes: &[u8]) -> Option<(ImageFormat, u32, u32)> {
    let u16_at = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let u32_at = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        return (bytes.get(12..16)? == b"IHDR").then_some((
            ImageFormat::Png,
            u32_at(16)?,
            u32_at(20)?,
        ));
    }
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    // The segments of a JPEG, up to the first start of frame.
    let mut at = 2;
    loop {
        while bytes.get(at..at + 2)? == [0xFF, 0xFF] {
            at += 1;
        }
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let (height, width) = (u16_at(at + 5)?, u16_at(at + 7)?);
            return Some((ImageFormat::Jpeg, width.into(), height.into()));
        }
        let length = usize::from(u16_at(at + 2)?);
        if length < 2 {
            return None;
        }
        at += 2 + length;
    }
}

#[cfg(test)]
mod tests {
    use super::{Gmail, MAX_BYTES, allowed, check};
    use crate::config::Config;
    use crate::oauth::Auth;
    use gpui_kit::ImageFormat;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes
    }

    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        // A start of image, an APP0 segment and a baseline start of frame.
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 11, 8];
        bytes.extend(height.to_be_bytes());
        bytes.extend(width.to_be_bytes());
        bytes
    }

    #[test]
    fn accepts_only_https_on_a_google_host() {
        assert!(allowed("https://lh3.googleusercontent.com/a/photo=s96-c"));
        assert!(allowed("https://LH3.GoogleUserContent.com/a/photo"));
        for url in [
            "http://lh3.googleusercontent.com/a/photo",
            "file:///lh3.googleusercontent.com/a/photo",
            "https://googleusercontent.com/a/photo",
            "https://lh3.googleusercontent.com.example.com/a/photo",
            "https://evilgoogleusercontent.com/a/photo",
            "https://example.com/lh3.googleusercontent.com/a/photo",
            "https://user@lh3.googleusercontent.com/a/photo",
            "https://lh3.googleusercontent.com:8443/a/photo",
            "lh3.googleusercontent.com/a/photo",
            "",
        ] {
            assert!(!allowed(url), "{url}");
        }
    }

    #[test]
    fn accepts_a_png_or_a_jpeg_in_the_limits() {
        assert_eq!(check(&png(96, 96)).unwrap(), ImageFormat::Png);
        assert_eq!(check(&jpeg(96, 96)).unwrap(), ImageFormat::Jpeg);
        assert_eq!(check(&jpeg(1024, 1024)).unwrap(), ImageFormat::Jpeg);
    }

    #[test]
    fn refuses_an_image_over_the_limits() {
        assert!(check(&png(1025, 96)).is_err());
        assert!(check(&jpeg(96, 4000)).is_err());
        assert!(check(&png(0, 96)).is_err());
        let mut large = jpeg(96, 96);
        large.resize(MAX_BYTES + 1, 0);
        assert!(check(&large).is_err());
    }

    #[test]
    fn refuses_another_format() {
        assert!(check(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_err());
        assert!(check(b"GIF89a").is_err());
        assert!(check(&[0xFF, 0xD8, 0xFF]).is_err());
        assert!(check(&[]).is_err());
    }

    #[test]
    fn a_test_build_sends_no_request() {
        let config = Config {
            google_client_id: "client".into(),
            google_client_secret: "secret".into(),
            client_from: crate::config::KeySource::Keychain,
            typesafe_api_key: None,
            jev_key_from: None,
        };
        let gmail = Gmail::new(Auth::new(config, "refresh".into()));
        let error = gmail.photo().unwrap_err().to_string();
        assert!(error.contains("send no request"), "{error}");
    }
}
