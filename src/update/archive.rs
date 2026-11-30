//! The archive of a release: `Fax.tar.gz`, a ustar archive of `Fax.app`. Each
//! entry is hostile input. The reader writes only regular files and
//! directories below `Fax.app/` in the target directory, and refuses all
//! other entries. `examples/update-key.rs` uses this file too, so the release
//! workflow reads each archive with the same code as the app.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The top directory of the archive.
pub const APP: &str = "Fax.app";
/// The maximum of all file sizes together.
pub const UNPACKED_LIMIT: u64 = 400 * 1024 * 1024;
/// The maximum number of entries.
pub const ENTRY_LIMIT: usize = 10_000;
/// The maximum length of a path in bytes. Ustar allows 255.
const PATH_LIMIT: usize = 255;
const BLOCK: usize = 512;

/// Write the entries of the gzip data `archive` into `into`, which must be an
/// empty directory. Returns the path of `Fax.app` in it.
pub fn extract(archive: &[u8], into: &Path) -> Result<PathBuf> {
    let mut input = flate2::read::GzDecoder::new(archive);
    let mut paths = HashSet::new();
    let mut total = 0u64;
    loop {
        let mut header = [0u8; BLOCK];
        input
            .read_exact(&mut header)
            .context("The archive ends early")?;
        if header.iter().all(|&byte| byte == 0) {
            break;
        }
        let entry = Entry::parse(&header)?;
        if !paths.insert(entry.path.clone()) {
            bail!("The archive has two entries with one path");
        }
        if paths.len() > ENTRY_LIMIT {
            bail!("The archive has more than {ENTRY_LIMIT} entries");
        }
        let target = into.join(&entry.path);
        match entry.kind {
            Kind::Directory => fs::DirBuilder::new()
                .mode(0o755)
                .create(&target)
                .with_context(|| format!("Cannot make {}", entry.path.display()))?,
            Kind::File { size, executable } => {
                total += size;
                if total > UNPACKED_LIMIT {
                    bail!("The archive unpacks to more than {UNPACKED_LIMIT} bytes");
                }
                // The parent must be an entry before it, so that no directory
                // gets a mode that the archive did not give.
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(if executable { 0o755 } else { 0o644 })
                    .open(&target)
                    .with_context(|| format!("Cannot write {}", entry.path.display()))?;
                let copied = io::copy(&mut (&mut input).take(size), &mut file)?;
                if copied != size {
                    bail!("The data of {} is shorter than its size", entry.path.display());
                }
                let padding = (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64;
                io::copy(&mut (&mut input).take(padding), &mut io::sink())?;
            }
        }
    }
    let app = into.join(APP);
    if !paths.contains(Path::new(APP)) || !app.is_dir() {
        bail!("The archive has no {APP} directory");
    }
    Ok(app)
}

enum Kind {
    Directory,
    File { size: u64, executable: bool },
}

struct Entry {
    path: PathBuf,
    kind: Kind,
}

impl Entry {
    fn parse(header: &[u8; BLOCK]) -> Result<Self> {
        if &header[257..262] != b"ustar" {
            bail!("The archive is not a ustar archive");
        }
        let mut sum: u64 = header.iter().map(|&byte| u64::from(byte)).sum();
        // The checksum counts its own field as spaces.
        sum -= header[148..156].iter().map(|&byte| u64::from(byte)).sum::<u64>();
        sum += 8 * u64::from(b' ');
        if octal(&header[148..156])? != sum {
            bail!("An entry of the archive has a bad checksum");
        }
        let text = |field: &[u8]| -> Result<String> {
            let end = field.iter().position(|&byte| byte == 0).unwrap_or(field.len());
            String::from_utf8(field[..end].to_vec()).context("A path in the archive is not UTF-8")
        };
        let (prefix, name) = (text(&header[345..500])?, text(&header[0..100])?);
        let full = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = checked_path(&full)?;
        let kind = match header[156] {
            b'0' | 0 => Kind::File {
                size: octal(&header[124..136])?,
                executable: octal(&header[100..108])? & 0o111 != 0,
            },
            b'5' => Kind::Directory,
            _ => bail!("The archive has a link or a special file: {}", path.display()),
        };
        Ok(Self { path, kind })
    }
}

/// A relative path below `Fax.app`, without `.`, `..` or empty parts. A trailing
/// slash of a directory is allowed.
fn checked_path(path: &str) -> Result<PathBuf> {
    if path.len() > PATH_LIMIT {
        bail!("A path in the archive is too long");
    }
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    let parts: Vec<&str> = trimmed.split('/').collect();
    let bad = |part: &&str| part.is_empty() || *part == "." || *part == "..";
    if parts.first() != Some(&APP) || parts.iter().any(bad) {
        bail!("The archive has a path outside {APP}: {path:?}");
    }
    Ok(parts.iter().collect())
}

/// A number field: octal digits, ended by a NUL or spaces.
fn octal(field: &[u8]) -> Result<u64> {
    let text = std::str::from_utf8(field).unwrap_or("");
    let text = text.trim_matches(|c| c == '\0' || c == ' ');
    u64::from_str_radix(text, 8).context("An entry of the archive has a bad number field")
}

/// The string value of `key` in an XML property list, as `scripts/build-app`
/// writes it. Another format gives `None`.
pub fn plist_string(plist: &str, key: &str) -> Option<String> {
    let after = plist.split_once(&format!("<key>{key}</key>"))?.1.trim_start();
    let value = after.strip_prefix("<string>")?.split_once("</string>")?.0;
    (!value.contains('<') && !value.contains('&')).then(|| value.to_string())
}

/// The version and the bundle id in `Contents/Info.plist` of `app`.
pub fn bundle_info(app: &Path) -> Result<(String, String)> {
    let plist = fs::read_to_string(app.join("Contents/Info.plist"))
        .context("The app has no Info.plist")?;
    match (
        plist_string(&plist, "CFBundleShortVersionString"),
        plist_string(&plist, "CFBundleIdentifier"),
    ) {
        (Some(version), Some(id)) => Ok((version, id)),
        _ => bail!("The Info.plist of the app has no version or no bundle id"),
    }
}

/// Test archives.
#[cfg(test)]
pub mod build {
    use std::io::Write;

    /// A ustar header block. `kind` is the type flag.
    pub fn header(path: &str, size: u64, mode: u32, kind: u8) -> [u8; 512] {
        let mut header = [0u8; 512];
        // A long path goes into the prefix field and the name field, split at
        // its last slash.
        let (prefix, name) = match path.rsplit_once('/') {
            Some((prefix, name)) if path.len() > 100 => (prefix, name),
            _ => ("", path),
        };
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        header[100..108].copy_from_slice(format!("{mode:07o}\0").as_bytes());
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        header[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[156] = kind;
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        header[148..156].copy_from_slice(b"        ");
        let sum: u64 = header.iter().map(|&b| u64::from(b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        header
    }

    /// An entry: a path, its data (`None` for a directory) and its mode.
    pub type Item<'a> = (&'a str, Option<&'a [u8]>, u32);

    /// A tar.gz archive of these entries.
    pub fn archive(items: &[Item]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (path, data, mode) in items {
            match data {
                None => tar.extend_from_slice(&header(path, 0, *mode, b'5')),
                Some(data) => {
                    tar.extend_from_slice(&header(path, data.len() as u64, *mode, b'0'));
                    tar.extend_from_slice(data);
                    tar.resize(tar.len().div_ceil(512) * 512, 0);
                }
            }
        }
        tar.extend_from_slice(&[0u8; 1024]);
        gzip(&tar)
    }

    pub fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    pub const PLIST: &str = "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\n\
        <key>CFBundleIdentifier</key><string>io.vendure.fax</string>\n\
        <key>CFBundleShortVersionString</key><string>0.2.0</string>\n</dict></plist>";

    /// A small app as `scripts/build-app` makes it.
    pub fn app() -> Vec<u8> {
        archive(&[
            ("Fax.app/", None, 0o755),
            ("Fax.app/Contents/", None, 0o755),
            ("Fax.app/Contents/Info.plist", Some(PLIST.as_bytes()), 0o644),
            ("Fax.app/Contents/MacOS/", None, 0o755),
            ("Fax.app/Contents/MacOS/Fax", Some(b"binary"), 0o755),
        ])
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::build::{self, Item};
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fax-archive-{name}-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn refused(name: &str, archive: Vec<u8>, reason: &str) {
        let dir = temp(name);
        let error = extract(&archive, &dir).unwrap_err().to_string();
        assert!(error.contains(reason), "{name}: {error}");
        // Nothing went outside the directory.
        assert!(!dir.parent().unwrap().join("evil").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_good_archive_unpacks_with_its_modes() {
        let dir = temp("good");
        let app = extract(&build::app(), &dir).unwrap();
        assert_eq!(app, dir.join("Fax.app"));
        assert_eq!(fs::read(app.join("Contents/MacOS/Fax")).unwrap(), b"binary");
        assert_eq!(mode(&app.join("Contents/MacOS/Fax")), 0o755);
        assert_eq!(mode(&app.join("Contents/Info.plist")), 0o644);
        assert_eq!(mode(&app.join("Contents")), 0o755);
        let info = bundle_info(&app).unwrap();
        assert_eq!(info, ("0.2.0".into(), "io.vendure.fax".into()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hostile_paths_are_refused() {
        let file = |path: &'static str| -> Vec<u8> {
            let items: [Item; 2] = [("Fax.app/", None, 0o755), (path, Some(b"x"), 0o644)];
            build::archive(&items)
        };
        refused("absolute", file("/tmp/evil"), "outside");
        refused("dotdot", file("Fax.app/../evil"), "outside");
        refused("dot", file("Fax.app/./x"), "outside");
        refused("empty", file("Fax.app//x"), "outside");
        refused("other-top", file("Other.app/x"), "outside");
        refused("top-file", file("evil"), "outside");
        // The longest path that ustar holds: 155 + 1 + 100 bytes.
        let long = format!("Fax.app/{}/{}", "a".repeat(147), "b".repeat(100));
        let items: [Item; 2] = [("Fax.app/", None, 0o755), (&long, Some(b"x"), 0o644)];
        refused("long", build::archive(&items), "too long");
    }

    #[test]
    fn links_and_special_entries_are_refused() {
        for (name, kind) in [("symlink", b'2'), ("hardlink", b'1'), ("device", b'3'), ("pax", b'x')] {
            let mut tar = Vec::new();
            tar.extend_from_slice(&build::header("Fax.app/", 0, 0o755, b'5'));
            tar.extend_from_slice(&build::header("Fax.app/link", 0, 0o777, kind));
            tar.extend_from_slice(&[0u8; 1024]);
            refused(name, build::gzip(&tar), "link or a special file");
        }
    }

    #[test]
    fn a_path_that_is_not_utf8_is_refused() {
        let mut header = build::header("Fax.app/x", 0, 0o644, b'0');
        header[8] = 0xff;
        header[148..156].copy_from_slice(b"        ");
        let sum: u64 = header.iter().map(|&b| u64::from(b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut tar = header.to_vec();
        tar.extend_from_slice(&[0u8; 1024]);
        refused("utf8", build::gzip(&tar), "not UTF-8");
    }

    #[test]
    fn a_duplicate_a_bad_checksum_and_a_short_file_are_refused() {
        let items: [Item; 3] = [
            ("Fax.app/", None, 0o755),
            ("Fax.app/x", Some(b"one"), 0o644),
            ("Fax.app/x", Some(b"two"), 0o644),
        ];
        refused("duplicate", build::archive(&items), "two entries");

        let mut tar = build::header("Fax.app/", 0, 0o755, b'5').to_vec();
        tar[0] = b'G';
        tar.extend_from_slice(&[0u8; 1024]);
        refused("checksum", build::gzip(&tar), "checksum");

        // The size says 100 bytes, and the archive ends after 3.
        let mut tar = build::header("Fax.app/", 0, 0o755, b'5').to_vec();
        tar.extend_from_slice(&build::header("Fax.app/x", 100, 0o644, b'0'));
        tar.extend_from_slice(b"abc");
        refused("short", build::gzip(&tar), "shorter than its size");

        refused("no-end", build::gzip(&build::header("Fax.app/", 0, 0o755, b'5')), "ends early");
        refused("not-gzip", b"not an archive".to_vec(), "ends early");
    }

    #[test]
    fn the_limits_hold() {
        // The size field says more than the limit. No data is needed to refuse it.
        let mut tar = build::header("Fax.app/", 0, 0o755, b'5').to_vec();
        tar.extend_from_slice(&build::header("Fax.app/big", UNPACKED_LIMIT + 1, 0o644, b'0'));
        refused("unpacked", build::gzip(&tar), "unpacks to more");

        let mut tar = build::header("Fax.app/", 0, 0o755, b'5').to_vec();
        for index in 0..ENTRY_LIMIT {
            tar.extend_from_slice(&build::header(&format!("Fax.app/{index}"), 0, 0o755, b'5'));
        }
        tar.extend_from_slice(&[0u8; 1024]);
        refused("count", build::gzip(&tar), "more than");
    }

    #[test]
    fn an_archive_without_the_app_or_with_a_file_before_its_folder_is_refused() {
        let items: [Item; 1] = [("Fax.app/x", Some(b"x"), 0o644)];
        refused("no-parent", build::archive(&items), "Cannot write");
        refused("empty", build::gzip(&[0u8; 1024]), "no Fax.app");
    }

    #[test]
    fn the_plist_reader_takes_only_plain_strings() {
        assert_eq!(plist_string(build::PLIST, "CFBundleShortVersionString").as_deref(), Some("0.2.0"));
        assert_eq!(plist_string(build::PLIST, "CFBundleName"), None);
        let odd = "<key>CFBundleIdentifier</key><integer>1</integer>";
        assert_eq!(plist_string(odd, "CFBundleIdentifier"), None);
        let entity = "<key>A</key><string>a&amp;b</string>";
        assert_eq!(plist_string(entity, "A"), None);
    }

    /// The Info.plist of `scripts/build-app` has document types with nested keys
    /// after the version and the bundle id. The update reads the values at the top.
    #[test]
    fn the_plist_reader_takes_the_info_plist_of_build_app() {
        let script = include_str!("../../scripts/build-app");
        let plist = script
            .split_once("Info.plist\" <<EOF\n")
            .and_then(|(_, rest)| rest.split_once("\nEOF\n"))
            .unwrap()
            .0
            .replace("$bundle_id", "io.vendure.fax")
            .replace("$version", "0.2.0");
        assert!(plist.contains("<string>faxsetup</string>"));
        assert_eq!(plist_string(&plist, "CFBundleShortVersionString").as_deref(), Some("0.2.0"));
        assert_eq!(plist_string(&plist, "CFBundleIdentifier").as_deref(), Some("io.vendure.fax"));
    }
}
