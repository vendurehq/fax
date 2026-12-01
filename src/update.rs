//! Updates. Fax asks the GitHub Releases API of its repository for the
//! latest release, and offers a release that is newer than the running
//! version. See "Updates" in `README.md` and `RELEASING.md`.

pub mod archive;
pub mod sign;

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// The version of this build, from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The latest release that is not a draft and not a pre-release.
const LATEST: &str = "https://api.github.com/repos/vendurehq/fax/releases/latest";
/// The release page of a version. The app opens only links with this prefix.
const PAGES: &str = "https://github.com/vendurehq/fax/releases/tag/";
/// The files of a release. The app downloads only from this prefix.
const DOWNLOADS: &str = "https://github.com/vendurehq/fax/releases/download/";
pub const ARCHIVE: &str = "Fax.tar.gz";
pub const SIGNATURE: &str = "Fax.tar.gz.sig";
/// The maximum size of a download.
const ARCHIVE_LIMIT: u64 = 150 * 1024 * 1024;
const SIGNATURE_LIMIT: u64 = 1024;
/// The time that one check can take.
const TIMEOUT: Duration = Duration::from_secs(15);
/// The time that one download can take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The public key of the release key, as 64 hex characters. `build.rs` refuses a
/// key in another form. A build without it offers no install.
const PUBLIC_KEY: Option<&str> = option_env!("FAX_UPDATE_PUBLIC_KEY");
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
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// A release that is newer than the running version.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: Version,
    /// The tag without its `v`, as the release key signs it.
    pub signed_version: String,
    /// The release page on GitHub.
    pub page: String,
    /// The URLs of the archive and of its signature, when the release has both.
    pub files: Option<(String, String)>,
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
    let url = |name: &str| {
        let url = format!("{DOWNLOADS}{}/{name}", release.tag_name);
        release
            .assets
            .iter()
            .any(|asset| asset.name == name && asset.browser_download_url == url)
            .then_some(url)
    };
    let files = url(ARCHIVE).zip(url(SIGNATURE));
    let signed_version = release.tag_name.strip_prefix('v').unwrap_or(&release.tag_name);
    (version > running).then(|| Update {
        version,
        signed_version: signed_version.to_string(),
        page: release.html_url.clone(),
        files,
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

/// The public key of this build, or `None` without a key.
pub fn public_key() -> Option<[u8; 32]> {
    PUBLIC_KEY.and_then(sign::parse_key)
}

/// The app bundle of an executable at `Fax.app/Contents/MacOS/Fax`.
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let named = macos.file_name()? == "MacOS" && contents.file_name()? == "Contents";
    (named && app.extension()? == "app").then(|| app.to_path_buf())
}

/// The bundle that an update replaces, or the reason why Fax cannot replace it.
/// Then the notice offers the release page only.
pub fn target() -> Result<PathBuf, &'static str> {
    if public_key().is_none() {
        return Err("This build has no update key.");
    }
    let exe = std::env::current_exe().map_err(|_| "Fax cannot find its app.")?;
    let app = bundle_of(&exe).ok_or("Fax does not run from an app bundle.")?;
    // App Translocation runs a downloaded app from a read-only copy.
    if app.to_string_lossy().contains("/AppTranslocation/") {
        return Err("Fax runs from a read-only place. Move it to Applications.");
    }
    let parent = app.parent().ok_or("Fax cannot find its folder.")?;
    if !writable(parent) || !writable(&app) {
        return Err("Fax cannot write to its folder.");
    }
    Ok(app)
}

fn writable(path: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: a NUL-terminated path that lives for the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

/// Download, verify and put in the new version. Blocks. Returns the path of the
/// app for the restart. A test build and a capture do nothing. Each failure
/// keeps the running version in place.
///
/// Fax writes the download and the new app itself, so they get no
/// `com.apple.quarantine` attribute. Fax never sets or removes that attribute
/// on a file.
pub fn install(update: &Update) -> Result<PathBuf> {
    if !allowed() {
        bail!("This build installs no update");
    }
    if update.version <= Version::running() {
        bail!("Fax {} is not newer than this version", update.version);
    }
    let key = public_key().context("This build has no update key")?;
    let app = target().map_err(anyhow::Error::msg)?;
    let Some((archive_url, signature_url)) = &update.files else {
        bail!("The release has no signed archive");
    };
    let download = private_dir(&std::env::temp_dir())?;
    let result = (|| {
        let archive = fetch(archive_url, &download.join(ARCHIVE), ARCHIVE_LIMIT)?;
        let signature = fetch(signature_url, &download.join(SIGNATURE), SIGNATURE_LIMIT)?;
        let signature = String::from_utf8(signature).unwrap_or_default();
        if !sign::verify(&key, &update.signed_version, &archive, &signature) {
            bail!("The signature of the update is not valid");
        }
        let parent = app.parent().context("Fax cannot find its folder")?;
        remove_stale(parent);
        let staging = private_dir(parent)?;
        let result = put_in(&app, &staging, &archive, &update.signed_version);
        let _ = fs::remove_dir_all(&staging);
        result
    })();
    let _ = fs::remove_dir_all(&download);
    result.map(|()| app)
}

/// Extract `archive` into `staging`, check the new app and replace `app` with it.
fn put_in(app: &Path, staging: &Path, archive: &[u8], version: &str) -> Result<()> {
    let new = archive::extract(archive, staging)?;
    let (new_version, new_id) = archive::bundle_info(&new)?;
    let (_, id) = archive::bundle_info(app)?;
    if new_version != version {
        bail!("The update has version {new_version}, not {version}");
    }
    if new_id != id {
        bail!("The update has another bundle id");
    }
    check_code_signature(app, &new)?;
    replace(app, &new)
}

/// A new directory with a random name and mode 0700. It fails if the name exists.
fn private_dir(parent: &Path) -> Result<PathBuf> {
    let dir = parent.join(format!(".fax-update-{:016x}", rand::random::<u64>()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("Fax cannot write to {}", parent.display()))?;
    Ok(dir)
}

/// Remove the staging directories of earlier runs: directories, not links, that
/// this user owns.
fn remove_stale(parent: &Path) {
    // SAFETY: no arguments, no failure.
    let me = unsafe { libc::geteuid() };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(".fax-update-");
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if ours && meta.is_dir() && meta.uid() == me {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Download `url` into the new file `path`, at most `limit` bytes, and give the bytes.
fn fetch(url: &str, path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut response = crate::net::agent()
        .get(url)
        .header("User-Agent", user_agent())
        .config()
        .timeout_global(Some(DOWNLOAD_TIMEOUT))
        .build()
        .call()?;
    if response.status().as_u16() != 200 {
        bail!("The download failed: HTTP {}", response.status().as_u16());
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let mut reader = response.body_mut().with_config().limit(limit).reader();
    io::copy(&mut reader, &mut file).context("The download failed or is too large")?;
    Ok(fs::read(path)?)
}

/// The macOS check of the new app: an intact bundle with a valid signature.
/// The trust in an update comes from the release signature, not from this
/// check. A release has an ad-hoc signature and no Team ID. Only a build with a
/// Developer ID signature has a Team ID, and then the new app must have it too.
fn check_code_signature(app: &Path, new: &Path) -> Result<()> {
    let shown = Command::new("/usr/bin/codesign")
        .args(["-d", "--verbose=2"])
        .arg(app)
        .output()?;
    let team = team_id(&String::from_utf8_lossy(&shown.stderr));
    let mut verify = Command::new("/usr/bin/codesign");
    verify.args(["--verify", "--strict", "--deep"]);
    if let Some(team) = &team {
        verify.arg(format!(
            "-R=anchor apple generic and certificate leaf[subject.OU] = \"{team}\""
        ));
    }
    if !verify.arg(new).output()?.status.success() {
        bail!("macOS does not accept the code signature of the update");
    }
    Ok(())
}

/// The Team ID in the output of `codesign -d`. Only 10 letters and digits.
fn team_id(output: &str) -> Option<String> {
    let team = output
        .lines()
        .find_map(|line| line.strip_prefix("TeamIdentifier="))?
        .trim();
    let valid = team.len() == 10 && team.bytes().all(|b| b.is_ascii_alphanumeric());
    valid.then(|| team.to_string())
}

/// Put the bundle at `new` in the place of `app`. Where the volume can, the two
/// swap in one step, and `new` then holds the old app. Else the old app moves
/// next to `new` and comes back when the second step fails.
fn replace(app: &Path, new: &Path) -> Result<()> {
    match swap(new, app) {
        Ok(()) => Ok(()),
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) => {
            move_in(app, new)
        }
        Err(error) => Err(error.into()),
    }
}

fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let c = |path: &Path| std::ffi::CString::new(path.as_os_str().as_encoded_bytes());
    let (a, b) = (c(a)?, c(b)?);
    // SAFETY: two NUL-terminated paths that live for the call.
    let status = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    if status == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn move_in(app: &Path, new: &Path) -> Result<()> {
    let old = new.with_file_name("Fax-old.app");
    fs::rename(app, &old)?;
    if let Err(error) = fs::rename(new, app) {
        fs::rename(&old, app).context("Fax could not put the old version back")?;
        return Err(error.into());
    }
    Ok(())
}

/// Start the app at `app` after this process ends, or after 30 s. The pid and the
/// path go to the shell as arguments, never into the script.
pub fn relaunch(app: &Path) -> Result<()> {
    if !allowed() {
        bail!("This build starts no process");
    }
    const WAIT: &str = "i=0; while kill -0 \"$1\" 2>/dev/null && [ $i -lt 150 ]; do \
                        sleep 0.2; i=$((i + 1)); done; exec /usr/bin/open \"$2\"";
    Command::new("/bin/sh")
        .args(["-c", WAIT, "sh"])
        .arg(std::process::id().to_string())
        .arg(app)
        .spawn()?;
    Ok(())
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
            assets: [ARCHIVE, SIGNATURE]
                .iter()
                .map(|name| Asset {
                    name: name.to_string(),
                    browser_download_url: format!("{DOWNLOADS}{tag}/{name}"),
                })
                .collect(),
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fax-update-test-{name}-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A folder with a file `Contents/id` that says which version it is.
    fn bundle(path: &Path, text: &str) {
        fs::create_dir_all(path.join("Contents")).unwrap();
        fs::write(path.join("Contents/id"), text).unwrap();
    }

    fn text(path: &Path) -> String {
        fs::read_to_string(path.join("Contents/id")).unwrap()
    }

    #[test]
    fn the_files_of_a_release_must_be_its_own_downloads() {
        let update = offer(release("v0.3.0"), Version(0, 2, 0)).unwrap();
        assert_eq!(update.signed_version, "0.3.0");
        let (archive, signature) = update.files.unwrap();
        assert_eq!(archive, format!("{DOWNLOADS}v0.3.0/Fax.tar.gz"));
        assert_eq!(signature, format!("{DOWNLOADS}v0.3.0/Fax.tar.gz.sig"));

        let mut other = release("v0.3.0");
        other.assets[0].browser_download_url = "https://example.com/Fax.tar.gz".into();
        assert_eq!(offer(other, Version(0, 2, 0)).unwrap().files, None);
        let mut old = release("v0.3.0");
        old.assets[0].browser_download_url = format!("{DOWNLOADS}v0.1.0/Fax.tar.gz");
        assert_eq!(offer(old, Version(0, 2, 0)).unwrap().files, None);
        let mut unsigned = release("v0.3.0");
        unsigned.assets.pop();
        assert_eq!(offer(unsigned, Version(0, 2, 0)).unwrap().files, None);
    }

    #[test]
    fn the_bundle_comes_from_the_path_of_the_binary() {
        let app = bundle_of(Path::new("/Applications/Fax.app/Contents/MacOS/Fax"));
        assert_eq!(app, Some(PathBuf::from("/Applications/Fax.app")));
        assert_eq!(bundle_of(Path::new("/repo/target/release/fax-mail")), None);
        assert_eq!(bundle_of(Path::new("/x/Fax/Contents/MacOS/Fax")), None);
    }

    #[test]
    fn a_test_build_installs_nothing_and_starts_nothing() {
        let update = offer(release("v99.0.0"), Version::running()).unwrap();
        assert!(install(&update).is_err());
        assert!(relaunch(Path::new("/Applications/Fax.app")).is_err());
    }

    #[test]
    fn the_swap_puts_the_new_app_in_place_and_keeps_the_old_one() {
        let dir = temp("swap");
        let (app, staging) = (dir.join("Fax.app"), dir.join(".fax-update-1"));
        bundle(&app, "old");
        fs::create_dir(&staging).unwrap();
        bundle(&staging.join("Fax.app"), "new");
        replace(&app, &staging.join("Fax.app")).unwrap();
        assert_eq!(text(&app), "new");
        assert_eq!(text(&staging.join("Fax.app")), "old");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_move_without_a_swap_restores_the_old_app_on_a_failure() {
        let dir = temp("move");
        let (app, staging) = (dir.join("Fax.app"), dir.join(".fax-update-1"));
        bundle(&app, "old");
        fs::create_dir(&staging).unwrap();
        bundle(&staging.join("Fax.app"), "new");
        move_in(&app, &staging.join("Fax.app")).unwrap();
        assert_eq!(text(&app), "new");
        assert_eq!(text(&staging.join("Fax-old.app")), "old");

        // The new app is gone, so the second step fails.
        fs::remove_dir_all(&staging).unwrap();
        fs::create_dir(&staging).unwrap();
        assert!(move_in(&app, &staging.join("Fax.app")).is_err());
        assert_eq!(text(&app), "new");
        assert!(!staging.join("Fax-old.app").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn put_in_checks_the_version_and_the_id_before_the_swap() {
        use archive::build;
        let dir = temp("put-in");
        let app = dir.join("Fax.app");
        bundle(&app, "old");
        fs::write(app.join("Contents/Info.plist"), build::PLIST.replace("0.2.0", "0.1.0")).unwrap();

        let staging = private_dir(&dir).unwrap();
        let error = put_in(&app, &staging, &build::app(), "0.3.0").unwrap_err();
        assert!(error.to_string().contains("not 0.3.0"), "{error}");
        assert_eq!(text(&app), "old");

        let staging = private_dir(&dir).unwrap();
        fs::write(app.join("Contents/Info.plist"), build::PLIST.replace("io.vendure.fax", "io.example.other")).unwrap();
        let error = put_in(&app, &staging, &build::app(), "0.2.0").unwrap_err();
        assert!(error.to_string().contains("bundle id"), "{error}");
        assert_eq!(text(&app), "old");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn staging_directories_are_private_and_stale_ones_go() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("staging");
        let staging = private_dir(&dir).unwrap();
        assert_eq!(fs::metadata(&staging).unwrap().permissions().mode() & 0o777, 0o700);
        // A link with the name of a staging directory stays, and so does its target.
        let target = dir.join("keep");
        fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(".fax-update-link")).unwrap();
        fs::write(dir.join(".fax-update-file"), "x").unwrap();
        remove_stale(&dir);
        assert!(!staging.exists());
        assert!(target.exists());
        assert!(fs::symlink_metadata(dir.join(".fax-update-link")).is_ok());
        assert!(dir.join(".fax-update-file").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_team_id_is_read_only_when_it_is_valid() {
        let output = "Executable=/A/Fax\nTeamIdentifier=ABCDE12345\nSealed Resources=none";
        assert_eq!(team_id(output).as_deref(), Some("ABCDE12345"));
        assert_eq!(team_id("TeamIdentifier=not set"), None);
        assert_eq!(team_id("TeamIdentifier=AB\"CDE1234"), None);
        assert_eq!(team_id("Signature=adhoc"), None);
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
            "assets": [{ "name": "Fax.tar.gz", "browser_download_url": "https://example.com/x" }]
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
