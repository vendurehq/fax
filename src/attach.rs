//! The files of an outgoing message: local files that the user attaches,
//! and the attachments of a forwarded original.
//!
//! A local file is read at send, not at attach. So a file is in memory only
//! while its message is built and sent, and never twice in the composer.
//! Attach records the size and the time of the last change. Send reads the
//! file again only when both are the same, else it refuses the message with
//! a clear error. A file that changed or that is gone gives no broken mail.
//!
//! The path of a file never leaves this module: not into the mail, not into
//! a message for the user and not into stderr. Only the file name goes on.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use anyhow::{Result, anyhow, bail};

use crate::attachments;
use crate::mime;

/// Gmail sends at most 25 MB of attachments in one message. Base64 makes
/// them about 37% larger, which keeps the message below the 35 MiB that
/// `messages.send` takes (`gmail::MAX_MESSAGE`).
pub const MAX_FILES: u64 = 25_000_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A local file, with the time of its last change at attach.
    Path {
        path: PathBuf,
        modified: Option<SystemTime>,
    },
    /// Bytes in memory: a forwarded attachment or a demo file.
    Bytes(Arc<Vec<u8>>),
    /// An attachment of the forwarded original whose bytes load. The ids
    /// are those of its message and of its part.
    Loading { message: String, part: String },
    /// The bytes did not load. The text is the error.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attached {
    /// The file name only. It is never a path.
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub source: Source,
}

impl Attached {
    pub fn bytes(name: &str, mime_type: &str, bytes: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            mime_type: mime_type.into(),
            size: bytes.len() as u64,
            source: Source::Bytes(Arc::new(bytes)),
        }
    }
}

/// A test build reads no file outside the temporary folder of macOS.
fn guard(path: &Path) -> Result<()> {
    if cfg!(test) && !path.starts_with(std::env::temp_dir()) {
        bail!("a test build reads files only in the temporary folder");
    }
    Ok(())
}

/// Why a file cannot be read, without its path.
fn reason(error: &std::io::Error) -> &'static str {
    match error.kind() {
        ErrorKind::NotFound => "it is gone",
        ErrorKind::PermissionDenied => "Fax has no permission to read it",
        _ => "macOS cannot read it",
    }
}

/// The file at `path`, as an attachment. A link, a folder, a file that
/// cannot be read and a file above the limit give an error with the name.
pub fn file(path: &Path) -> Result<Attached> {
    let name = path
        .file_name()
        .map(|name| attachments::safe_name(&name.to_string_lossy()))
        .unwrap_or_else(|| "attachment".into());
    guard(path)?;
    let meta = std::fs::symlink_metadata(path)
        .map_err(|error| anyhow!("{name} is not attached: {}", reason(&error)))?;
    if meta.file_type().is_symlink() {
        bail!("{name} is a link. Attach the file that it points to");
    }
    if meta.is_dir() {
        bail!("{name} is a folder. Fax attaches files only");
    }
    if !meta.is_file() {
        bail!("{name} is not a file");
    }
    if meta.len() > MAX_FILES {
        bail!(
            "{name} has {}. Gmail sends at most {} of files. Share it from Google Drive",
            attachments::size(meta.len()),
            attachments::size(MAX_FILES)
        );
    }
    std::fs::File::open(path)
        .map_err(|error| anyhow!("{name} is not attached: {}", reason(&error)))?;
    Ok(Attached {
        mime_type: mime::type_of(&name).into(),
        name,
        size: meta.len(),
        source: Source::Path {
            path: path.to_path_buf(),
            modified: meta.modified().ok(),
        },
    })
}

/// The bytes of a local file at send. It must be as it was at attach.
fn read(path: &Path, file: &Attached, modified: Option<SystemTime>) -> Result<Vec<u8>> {
    guard(path)?;
    let name = &file.name;
    let changed = || anyhow!("{name} changed after you attached it. Remove it and attach it again");
    let meta = std::fs::symlink_metadata(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => anyhow!("{name} is gone. Remove it or attach it again"),
        _ => anyhow!("{name} cannot be read: {}", reason(&error)),
    })?;
    if !meta.is_file() || meta.len() != file.size || meta.modified().ok() != modified {
        return Err(changed());
    }
    let bytes = std::fs::read(path)
        .map_err(|error| anyhow!("{name} cannot be read: {}", reason(&error)))?;
    if bytes.len() as u64 != file.size {
        return Err(changed());
    }
    Ok(bytes)
}

/// The size of the files together.
pub fn total(files: &[Attached]) -> u64 {
    files.iter().map(|file| file.size).sum()
}

/// Why the message cannot go out with these files yet, or `None`.
pub fn problem(files: &[Attached]) -> Option<String> {
    if let Some(file) = files
        .iter()
        .find(|file| matches!(file.source, Source::Failed(_)))
    {
        return Some(format!("{} did not load. Remove it to send", file.name));
    }
    match files
        .iter()
        .filter(|file| matches!(file.source, Source::Loading { .. }))
        .count()
    {
        0 => {}
        1 => return Some("Loading 1 attachment…".into()),
        n => return Some(format!("Loading {n} attachments…")),
    }
    over_limit(total(files))
}

fn over_limit(total: u64) -> Option<String> {
    (total > MAX_FILES).then(|| {
        format!(
            "The files have {}. Gmail sends at most {}. Remove some, or share them from Google Drive",
            attachments::size(total),
            attachments::size(MAX_FILES)
        )
    })
}

/// The files of the message, for the send. Local files are read now. The
/// images of the quote count for the limit too.
pub fn load(files: &[Attached], inline: &[mime::File]) -> Result<Vec<mime::File>> {
    if let Some(problem) = problem(files) {
        bail!("{problem}");
    }
    let images: u64 = inline.iter().map(|image| image.data.len() as u64).sum();
    if let Some(problem) = over_limit(total(files) + images) {
        bail!("{problem}");
    }
    files
        .iter()
        .map(|file| {
            let data = match &file.source {
                Source::Bytes(bytes) => bytes.clone(),
                Source::Path { path, modified } => Arc::new(read(path, file, *modified)?),
                Source::Loading { .. } | Source::Failed(_) => bail!("{} did not load", file.name),
            };
            Ok(mime::File {
                name: file.name.clone(),
                mime_type: file.mime_type.clone(),
                content_id: None,
                data,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new empty folder in the temporary folder.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-attach-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn attaches_a_file_and_reads_it_at_send() {
        let dir = folder("read");
        let path = dir.join("Übersicht März.pdf");
        std::fs::write(&path, b"%PDF-1.7 demo").unwrap();
        let file = file(&path).unwrap();
        assert_eq!(
            (file.name.as_str(), file.mime_type.as_str(), file.size),
            ("Übersicht März.pdf", "application/pdf", 13)
        );
        let loaded = load(&[file], &[]).unwrap();
        assert_eq!(loaded[0].data.as_slice(), b"%PDF-1.7 demo");
        assert_eq!(loaded[0].name, "Übersicht März.pdf");
    }

    #[test]
    fn refuses_a_file_that_changed_or_is_gone() {
        let dir = folder("changed");
        let path = dir.join("notes.txt");
        std::fs::write(&path, b"one").unwrap();
        let attached = file(&path).unwrap();
        std::fs::write(&path, b"one two").unwrap();
        let error = load(std::slice::from_ref(&attached), &[]).unwrap_err().to_string();
        assert_eq!(error, "notes.txt changed after you attached it. Remove it and attach it again");
        std::fs::remove_file(&path).unwrap();
        let error = load(&[attached], &[]).unwrap_err().to_string();
        assert_eq!(error, "notes.txt is gone. Remove it or attach it again");
    }

    #[test]
    fn refuses_links_folders_and_large_files_with_the_name_only() {
        let dir = folder("refuse");
        let target = dir.join("target.txt");
        std::fs::write(&target, b"x").unwrap();
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let sub = dir.join("Fotos");
        std::fs::create_dir(&sub).unwrap();
        let big = dir.join("film.mov");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_FILES + 1)
            .unwrap();
        let missing = dir.join("missing.pdf");
        let errors: Vec<String> = [&link, &sub, &big, &missing]
            .into_iter()
            .map(|path| file(path).unwrap_err().to_string())
            .collect();
        assert_eq!(
            errors,
            [
                "link.txt is a link. Attach the file that it points to",
                "Fotos is a folder. Fax attaches files only",
                "film.mov has 25.0 MB. Gmail sends at most 25.0 MB of files. Share it from Google Drive",
                "missing.pdf is not attached: it is gone",
            ]
        );
        for error in errors {
            assert!(!error.contains(dir.to_str().unwrap()), "{error}");
        }
    }

    #[test]
    fn refuses_an_unreadable_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("unreadable");
        let path = dir.join("secret.txt");
        std::fs::write(&path, b"x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = file(&path);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        // A process of root can read it anyway.
        if let Err(error) = result {
            assert_eq!(
                error.to_string(),
                "secret.txt is not attached: Fax has no permission to read it"
            );
        }
    }

    #[test]
    fn a_test_build_reads_no_file_outside_the_temporary_folder() {
        let error = file(Path::new("/etc/hosts")).unwrap_err().to_string();
        assert_eq!(error, "a test build reads files only in the temporary folder");
    }

    #[test]
    fn waits_for_forwarded_files_and_keeps_the_limit() {
        let loading = Attached {
            source: Source::Loading {
                message: "m".into(),
                part: "1".into(),
            },
            ..Attached::bytes("plan.pdf", "application/pdf", Vec::new())
        };
        assert_eq!(problem(std::slice::from_ref(&loading)).as_deref(), Some("Loading 1 attachment…"));
        let failed = Attached {
            source: Source::Failed("HTTP 404".into()),
            ..loading
        };
        assert_eq!(
            problem(&[failed]).as_deref(),
            Some("plan.pdf did not load. Remove it to send")
        );
        let big = Attached {
            size: 20_000_000,
            ..Attached::bytes("a.bin", "application/octet-stream", Vec::new())
        };
        assert_eq!(problem(std::slice::from_ref(&big)), None);
        let image = mime::File {
            name: "logo.png".into(),
            mime_type: "image/png".into(),
            content_id: Some("logo".into()),
            data: Arc::new(vec![0; 6_000_000]),
        };
        let error = load(&[big], &[image]).unwrap_err().to_string();
        assert!(error.starts_with("The files have 26.0 MB. Gmail sends at most 25.0 MB."), "{error}");
    }
}
