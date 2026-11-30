//! Updates. Fax asks the GitHub Releases API of its repository for the
//! latest release, and offers a release that is newer than the running
//! version. See "Updates" in `README.md` and `RELEASING.md`.

use std::time::Duration;

use anyhow::{Result, bail};
use serde::Deserialize;

/// The version of this build, from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The latest release that is not a draft and not a pre-release.
const LATEST: &str = "https://api.github.com/repos/vendurehq/fax/releases/latest";
/// The release page of a version. The app opens only links with this prefix.
const PAGES: &str = "https://github.com/vendurehq/fax/releases/tag/";
/// The time that one check can take.
const TIMEOUT: Duration = Duration::from_secs(15);
/// The automatic check runs at the start and then after this time.
pub const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// A semantic version without a pre-release part: `MAJOR.MINOR.PATCH`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64, u64, u64);

impl Version {
    /// Parse `1.2.3` or `v1.2.3`. Build metadata (`+…`) has no effect on the
    /// order, so it goes. A pre-release (`-…`) gives `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let core = match text.split_once('+') {
            Some((core, build)) if !build.is_empty() => core,
            Some(_) => return None,
            None => text,
        };
        let mut parts = core.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            let leading_zero = part.len() > 1 && part.starts_with('0');
            (digits && !leading_zero).then(|| part.parse::<u64>().ok()).flatten()
        });
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    /// The next minor version. Demo mode offers it.
    pub fn next_minor(self) -> Self {
        Self(self.0, self.1 + 1, 0)
    }

    pub fn running() -> Self {
        Self::parse(VERSION).expect("the version in Cargo.toml is MAJOR.MINOR.PATCH")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The fields of a release that Fax reads. The text of the release is hostile
/// input, so Fax does not read it.
#[derive(Deserialize)]
pub struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// A release that is newer than the running version.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: Version,
    /// The release page on GitHub.
    pub page: String,
}

/// The update in `release`, if it is newer than `running`.
pub fn offer(release: Release, running: Version) -> Option<Update> {
    if release.draft || release.prerelease {
        return None;
    }
    let version = Version::parse(&release.tag_name)?;
    // The link opens in the browser, so it must be the page of this tag.
    if release.html_url != format!("{PAGES}{}", release.tag_name) {
        return None;
    }
    (version > running).then_some(Update {
        version,
        page: release.html_url,
    })
}

/// The check failed in a way that the user must not see: the repository is
/// private or has no release (GitHub answers 404).
#[derive(Debug)]
pub struct Quiet;

impl std::fmt::Display for Quiet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no release")
    }
}

impl std::error::Error for Quiet {}

/// A test build and a capture send no request. Demo mode does not call this.
pub fn allowed() -> bool {
    !cfg!(test) && !crate::focus_guard::in_capture()
}

/// The `User-Agent` of each update request: the app name and the version only.
fn user_agent() -> String {
    format!("Fax/{VERSION}")
}

/// Ask GitHub for the latest release. Blocks. The request has no token, no
/// account data and no identifier of the user or the Mac.
pub fn check() -> Result<Option<Update>> {
    if !allowed() {
        bail!("This build sends no update request");
    }
    let response = crate::net::agent()
        .get(LATEST)
        .header("User-Agent", user_agent())
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .config()
        .timeout_global(Some(TIMEOUT))
        .build()
        .call();
    if matches!(&response, Ok(response) if response.status().as_u16() == 404) {
        return Err(Quiet.into());
    }
    let release: Release = crate::net::json(response)?;
    Ok(offer(release, Version::running()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            html_url: format!("{PAGES}{tag}"),
            draft: false,
            prerelease: false,
        }
    }

    #[test]
    fn versions_compare_as_numbers() {
        let v = |text| Version::parse(text).unwrap();
        assert_eq!(v("0.1.0"), Version(0, 1, 0));
        assert_eq!(v("v1.2.3"), Version(1, 2, 3));
        assert_eq!(v("1.2.3+build.7"), Version(1, 2, 3));
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.1.1") > v("0.1.0"));
    }

    #[test]
    fn a_pre_release_or_a_bad_version_does_not_parse() {
        for text in [
            "1.2.3-beta.1",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.x",
            "",
            "v",
            "1..3",
            " 1.2.3",
            "+1.2.3",
            "1.2.3+",
            "99999999999999999999.0.0",
        ] {
            assert_eq!(Version::parse(text), None, "{text:?}");
        }
        assert!(Version::parse(VERSION).is_some());
    }

    #[test]
    fn only_a_newer_full_release_is_offered() {
        let running = Version(0, 2, 0);
        let update = offer(release("v0.3.0"), running).unwrap();
        assert_eq!(update.version, Version(0, 3, 0));
        assert_eq!(update.page, format!("{PAGES}v0.3.0"));
        assert_eq!(offer(release("v0.2.0"), running), None);
        assert_eq!(offer(release("v0.1.9"), running), None);
        assert_eq!(offer(release("v0.3.0-rc.1"), running), None);
        let draft = Release {
            draft: true,
            ..release("v0.3.0")
        };
        assert_eq!(offer(draft, running), None);
        let pre = Release {
            prerelease: true,
            ..release("v0.3.0")
        };
        assert_eq!(offer(pre, running), None);
    }

    #[test]
    fn the_release_page_must_be_the_page_of_its_tag() {
        let running = Version(0, 1, 0);
        for url in [
            "https://example.com/vendurehq/fax/releases/tag/v0.2.0",
            "https://github.com/other/fax/releases/tag/v0.2.0",
            "https://github.com/vendurehq/fax/releases/tag/v0.3.0",
            "http://github.com/vendurehq/fax/releases/tag/v0.2.0",
            "javascript:alert(1)",
        ] {
            let release = Release {
                html_url: url.into(),
                ..release("v0.2.0")
            };
            assert_eq!(offer(release, running), None, "{url}");
        }
    }

    #[test]
    fn the_release_json_of_github_parses_without_its_text() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/vendurehq/fax/releases/tag/v0.2.0",
            "draft": false,
            "prerelease": false,
            "body": "<script>alert(1)</script>",
            "assets": []
        }"#;
        let release: Release = serde_json::from_str(json).unwrap();
        assert!(offer(release, Version(0, 1, 0)).is_some());
    }

    #[test]
    fn a_test_build_sends_no_request_and_names_only_the_app() {
        assert!(!allowed());
        assert!(check().is_err());
        assert_eq!(user_agent(), format!("Fax/{VERSION}"));
    }
}
