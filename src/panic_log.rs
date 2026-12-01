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
//! An unwind that gets to a function that cannot unwind, such as the
//! `extern "C"` event handler of GPUI, stops the app. The standard library
//! then calls the hook for the place `library/core/src/panicking.rs`, and the
//! entry ends with `abort`. Two causes are possible:
//!
//! - A Rust panic. The hook ran for it first, so the entry below the `abort`
//!   entry is the place of the panic.
//! - An Objective-C exception, from AppKit or WebKit. No Rust panic comes
//!   before it, and the `abort` entry is the only entry. The entry then also
//!   has the name of the exception, such as `exception=NSRangeException`. The
//!   reason text of the exception is not in the log, because it can hold data.
//!   The uncaught exception handler of Foundation does not run for such an
//!   exception: the unwind stops at the Rust function first.

use std::cell::Cell;
use std::ffi::{CStr, c_char};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject};

/// The file keeps this number of entries.
const KEEP: usize = 5;

/// The message of the panic of the standard library when an unwind gets to a
/// function that cannot unwind. The hook compares the message with it, and
/// writes no message.
const CANNOT_UNWIND: &str = "panic in a function that cannot unwind";

/// A test writes the log to the file in this variable, and only then.
#[cfg(test)]
const TEST_FILE: &str = "FAX_TEST_PANIC_LOG";

type Preprocessor = unsafe extern "C" fn(*mut AnyObject) -> *mut AnyObject;

unsafe extern "C" {
    /// The Objective-C runtime calls the preprocessor for each exception
    /// that a thread throws, before the unwind starts.
    fn objc_setExceptionPreprocessor(preprocessor: Preprocessor) -> Option<Preprocessor>;
}

/// The preprocessor that was there before `install`.
static PREVIOUS: OnceLock<Option<Preprocessor>> = OnceLock::new();

thread_local! {
    /// The name of the last Objective-C exception of the thread after its
    /// last Rust panic. AppKit also throws and catches exceptions in normal
    /// work, so the hook uses the name only for an `abort` entry.
    static EXCEPTION: Cell<Option<String>> = const { Cell::new(None) };
}

/// Install the hook. It writes the entry, then calls the hook that was
/// there before, which prints the panic to stderr. Also keep the name of
/// each Objective-C exception for the hook.
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        record(info);
        previous(info);
    }));
    // SAFETY: `preprocess` keeps the contract of a preprocessor: it returns
    // the exception that it gets.
    PREVIOUS.get_or_init(|| unsafe { objc_setExceptionPreprocessor(preprocess) });
}

unsafe extern "C" fn preprocess(exception: *mut AnyObject) -> *mut AnyObject {
    // SAFETY: the runtime gives the object that a thread throws.
    let name = unsafe { exception_name(exception) };
    let _ = EXCEPTION.try_with(|last| last.set(name));
    match PREVIOUS.get().copied().flatten() {
        // SAFETY: the preprocessor before this one, with the same contract.
        Some(previous) => unsafe { previous(exception) },
        None => exception,
    }
}

/// The name of an `NSException`, with safe characters only. A thrown object
/// of another class has no name.
unsafe fn exception_name(exception: *mut AnyObject) -> Option<String> {
    let class = AnyClass::get(c"NSException")?;
    if exception.is_null() {
        return None;
    }
    // SAFETY: `exception` is an object. `name` is an `NSString` or nil, and
    // `UTF8String` is valid while the exception lives.
    unsafe {
        let is_exception: bool = msg_send![exception, isKindOfClass: class];
        if !is_exception {
            return None;
        }
        let name: *mut AnyObject = msg_send![exception, name];
        if name.is_null() {
            return None;
        }
        let utf8: *const c_char = msg_send![name, UTF8String];
        (!utf8.is_null()).then(|| self::name(&CStr::from_ptr(utf8).to_string_lossy()))
    }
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

#[cfg(not(test))]
fn path() -> Option<PathBuf> {
    Some(crate::config::dir().join("panic.log"))
}

#[cfg(test)]
fn path() -> Option<PathBuf> {
    std::env::var_os(TEST_FILE).map(PathBuf::from)
}

fn entry(info: &PanicHookInfo) -> String {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let (file, line, column) = info
        .location()
        .map_or(("unknown", 0, 0), |at| (at.file(), at.line(), at.column()));
    let thread = std::thread::current();
    let entry = format_entry(time, file, line, column, thread.name().unwrap_or("unnamed"));
    // A Rust panic clears the name: an abort after it comes from the panic.
    let exception = EXCEPTION.try_with(Cell::take).ok().flatten();
    if info.payload_as_str() != Some(CANNOT_UNWIND) {
        return entry;
    }
    match exception {
        Some(name) => format!("{entry} abort exception={name}"),
        None => format!("{entry} abort"),
    }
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

/// A name, such as of a thread, with letters, digits, `.`, `-` and `_` only.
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

    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    use super::{KEEP, TEST_FILE, format_entry, install, name, path, source, write};

    /// Run the test `test` again in a child process with the hook. The hook
    /// writes to a file in a temporary folder, and the child stops with an
    /// abort. The result is the log, the newest entry first.
    fn log_of_child(test: &str) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("fax-panic-child-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("panic.log");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("panic_log::tests::{test}"), "--nocapture", "--test-threads=1"])
            .env(TEST_FILE, &file)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "the child stops");
        let log = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        log.lines().map(str::to_string).collect()
    }

    #[test]
    fn an_exception_that_stops_the_app_has_its_name_in_the_log() {
        if std::env::var_os(TEST_FILE).is_some() {
            // As GPUI's event handler: a function that cannot unwind.
            extern "C" fn handler() {
                unsafe {
                    let array: *mut AnyObject = msg_send![class!(NSArray), array];
                    let _: *mut AnyObject = msg_send![array, objectAtIndex: std::hint::black_box(5usize)];
                }
            }
            install();
            handler();
        }
        let log = log_of_child("an_exception_that_stops_the_app_has_its_name_in_the_log");
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].contains(" library/core/src/panicking.rs:"), "{log:?}");
        assert!(log[0].ends_with(" abort exception=NSRangeException"), "{log:?}");
    }

    #[test]
    fn a_panic_that_stops_the_app_has_its_place_below_the_abort() {
        if std::env::var_os(TEST_FILE).is_some() {
            extern "C" fn handler() {
                let empty: Vec<u8> = Vec::new();
                let _ = empty[std::hint::black_box(3)];
            }
            install();
            handler();
        }
        let log = log_of_child("a_panic_that_stops_the_app_has_its_place_below_the_abort");
        assert_eq!(log.len(), 2, "{log:?}");
        assert!(log[0].contains(" library/core/src/panicking.rs:"), "{log:?}");
        assert!(log[0].ends_with(" abort"), "{log:?}");
        assert!(log[1].contains(" src/panic_log.rs:"), "{log:?}");
        assert!(!log[1].contains("abort"), "{log:?}");
    }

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
