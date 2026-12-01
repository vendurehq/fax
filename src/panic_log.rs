//! A small log of panics, for the next crash report.
//!
//! A panic in an input event of the window cannot unwind into AppKit, so
//! macOS stops the app, and the text of the panic on stderr is lost. The
//! hook writes the place of each panic to `panic.log` in the support folder
//! of the app, the newest first.
//!
//! An entry has the time, the version, the source file with line and column,
//! and the name of the thread. It never has the message of the panic: a
//! message can hold mail text (a `str` slice that fails shows the text) or
//! an address (an `unwrap` of an error).
//!
//! A panic that cannot unwind calls the hook two times. The newest entry is
//! then the place in the standard library that stops the app, and the entry
//! below it is the place of the first panic.

use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};

/// The file keeps this number of entries.
const KEEP: usize = 5;

/// Install the hook. It writes the entry, then calls the hook that was
/// there before, which prints the panic to stderr.
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        record(info);
        previous(info);
    }));
}

fn record(info: &PanicHookInfo) {
    // A test and a capture write no file of this Mac.
    if crate::focus_guard::in_capture() {
        return;
    }
    let Some(path) = path() else {
        return;
    };
    let line = entry(info);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    write(&path, &line);
}

fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(crate::config::dir().join("panic.log"))
}

fn entry(info: &PanicHookInfo) -> String {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let (file, line, column) = info
        .location()
        .map_or(("unknown", 0, 0), |at| (at.file(), at.line(), at.column()));
    let thread = std::thread::current();
    format_entry(time, file, line, column, thread.name().unwrap_or("unnamed"))
}

fn format_entry(time: u64, file: &str, line: u32, column: u32, thread: &str) -> String {
    format!(
        "{time} {} {}:{line}:{column} thread={}",
        env!("CARGO_PKG_VERSION"),
        source(file),
        name(thread),
    )
}

/// The path of a source file without the folders of the computer that built
/// it. The files of this crate have a relative path. A file of a dependency
/// or of the standard library has an absolute path, which can contain the
/// name of a user. It keeps its last four parts, such as
/// `gpui-pre-0.3.14/src/elements/list.rs`.
fn source(file: &str) -> String {
    if !file.starts_with('/') {
        return file.to_string();
    }
    let parts: Vec<&str> = file.split('/').filter(|part| !part.is_empty()).collect();
    parts[parts.len().saturating_sub(4)..].join("/")
}

/// The name of a thread, with letters, digits, `.`, `-` and `_` only.
fn name(thread: &str) -> String {
    thread
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(48)
        .collect()
}

/// Put `line` first in the file at `path`, and keep `KEEP` entries. The file
/// has mode 0600. An error stops the write and is ignored.
fn write(path: &Path, line: &str) {
    let mut old = String::new();
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.take(4096).read_to_string(&mut old);
    }
    let mut text = format!("{line}\n");
    for entry in old.lines().take(KEEP - 1) {
        text.push_str(entry);
        text.push('\n');
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path);
    if let Ok(mut file) = file {
        // `mode` applies to a new file only.
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        let _ = file.write_all(text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::{KEEP, format_entry, name, path, source, write};

    #[test]
    fn a_test_build_writes_no_file() {
        assert_eq!(path(), None);
    }

    #[test]
    fn the_newest_entry_is_first_and_the_file_keeps_few() {
        let dir = std::env::temp_dir().join(format!("fax-panic-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("panic.log");
        let _ = std::fs::remove_file(&file);
        for n in 0..KEEP + 2 {
            write(&file, &format!("{n} 0.2.2 src/ui.rs:{n}:1 thread=main"));
        }
        let text = std::fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), KEEP);
        assert_eq!(lines[0], "6 0.2.2 src/ui.rs:6:1 thread=main");
        assert_eq!(lines[KEEP - 1], "2 0.2.2 src/ui.rs:2:1 thread=main");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_existing_file_gets_mode_0600() {
        let dir = std::env::temp_dir().join(format!("fax-panic-mode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("panic.log");
        std::fs::write(&file, "old\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        write(&file, "new");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new\nold\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_source_path_has_no_folder_of_the_build_computer() {
        assert_eq!(source("src/ui.rs"), "src/ui.rs");
        assert_eq!(
            source("/Users/someone/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-pre-0.3.14/src/elements/list.rs"),
            "gpui-pre-0.3.14/src/elements/list.rs"
        );
        assert_eq!(source("/a.rs"), "a.rs");
    }

    #[test]
    fn an_entry_has_the_time_the_version_the_place_and_the_thread() {
        let file = "/Users/someone/.cargo/registry/src/index/gpui-pre-0.3.14/src/elements/list.rs";
        assert_eq!(
            format_entry(1_764_000_000, file, 550, 16, "main"),
            format!(
                "1764000000 {} gpui-pre-0.3.14/src/elements/list.rs:550:16 thread=main",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn a_thread_name_keeps_safe_characters_only() {
        assert_eq!(name("main"), "main");
        assert_eq!(name("a b/c\nd"), "abcd");
    }
}
