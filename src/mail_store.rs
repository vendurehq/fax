//! The local mail store: full threads with their bodies, in a SQLite file next to the
//! configuration, so that a thread opens without a request to Gmail. Attachment bytes
//! and inline image bytes do not go into it. They load on demand. The store also keeps
//! the list of each view that the last sync showed, with the history id of the mailbox
//! for that list, and the threads of the lists with their headers only. So the list
//! shows at the start before Gmail answers.
//!
//! The file is not encrypted. It and its `-wal` and `-shm` files have mode 0600.
//! Sign-out and "Clear local mail" in the settings delete it.
//!
//! The file also keeps the offline queue: the changes that the user made while Gmail
//! was not reachable, in their order (see `ui::offline`). A row has ids, label ids and
//! a time only. It has no subject, no address and no body.
//!
//! The file also keeps the outbox: each message that the user sent while Gmail was
//! not reachable, as its complete RFC 5322 text with its files and inline images,
//! until Gmail accepted the send (see `ui::outbox`).

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use crate::gmail::{AttachmentBody, Op, SPAM, TRASH, Thread, ThreadRef};

/// Above this many bytes of thread data, eviction removes the threads that were
/// opened or stored longest ago.
pub const LIMIT: u64 = 2_000_000_000;
/// The version of the schema. A file with another version is deleted and built again,
/// except a file of version 2 or 3: version 3 only adds the table `queue`, and
/// version 4 only adds the table `outbox`.
const VERSION: i32 = 5;
/// Eviction runs at most once in this many seconds, and at the start.
const EVICT_EVERY: i64 = 24 * 60 * 60;
const FILE: &str = "mail.sqlite";

/// Threads that one eviction transaction deletes at most, so that a write of the app
/// waits only for a short time.
const EVICT_CHUNK: usize = 20;
/// How long a write waits while another connection writes.
const BUSY: std::time::Duration = std::time::Duration::from_secs(2);

/// One row for each thread. `data` is the JSON of `gmail::Thread`, and `size` is its
/// length. `opened` is the time of the last open, or of the first write. The two
/// indexes cover the history ids and the eviction order, so that these queries do not
/// read the large rows.
///
/// `heads` has the threads of the lists without bodies. `lists` has, for each view, the
/// history id of the mailbox at which its list is correct, and the time of the save.
/// `listed` has the thread ids of each list in the order of Gmail.
///
/// `queue` has one row for each request of the offline queue, in the order of `id`.
/// `action` groups the requests of one action on one thread. `method` is `modify`,
/// `trash` or `untrash`. `message` is set for a `modify` of one message. The labels are
/// JSON arrays of label ids. `queued` is the time of the action. `before` is the JSON of
/// `Queued::before`: message ids and label ids.
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS threads (
        account TEXT NOT NULL,
        id TEXT NOT NULL,
        history_id TEXT NOT NULL,
        stored INTEGER NOT NULL,
        opened INTEGER NOT NULL,
        size INTEGER NOT NULL,
        data BLOB NOT NULL,
        PRIMARY KEY (account, id)
    );
    CREATE INDEX IF NOT EXISTS threads_history ON threads (account, id, history_id);
    CREATE INDEX IF NOT EXISTS threads_age ON threads (opened, stored, size, account, id);
    CREATE TABLE IF NOT EXISTS heads (
        account TEXT NOT NULL,
        id TEXT NOT NULL,
        history_id TEXT NOT NULL,
        data BLOB NOT NULL,
        PRIMARY KEY (account, id)
    );
    CREATE TABLE IF NOT EXISTS lists (
        account TEXT NOT NULL,
        view TEXT NOT NULL,
        history_id TEXT NOT NULL,
        saved INTEGER NOT NULL,
        PRIMARY KEY (account, view)
    );
    CREATE TABLE IF NOT EXISTS listed (
        account TEXT NOT NULL,
        view TEXT NOT NULL,
        position INTEGER NOT NULL,
        id TEXT NOT NULL,
        history_id TEXT NOT NULL,
        PRIMARY KEY (account, view, position)
    );
    CREATE INDEX IF NOT EXISTS listed_id ON listed (account, id);
    CREATE TABLE IF NOT EXISTS queue (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        account TEXT NOT NULL,
        action INTEGER NOT NULL,
        thread TEXT NOT NULL,
        message TEXT,
        method TEXT NOT NULL,
        add_labels TEXT NOT NULL,
        remove_labels TEXT NOT NULL,
        queued INTEGER NOT NULL,
        before TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS queue_account ON queue (account, id);
    CREATE TABLE IF NOT EXISTS outbox (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        account TEXT NOT NULL,
        draft TEXT,
        thread TEXT,
        raw BLOB NOT NULL,
        queued INTEGER NOT NULL,
        sending INTEGER NOT NULL,
        refused TEXT,
        edited INTEGER NOT NULL DEFAULT 0,
        expect TEXT
    );
";

/// The requests of one action on one thread that wait for Gmail. `at` is Unix seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Queued {
    pub action: i64,
    pub thread: String,
    pub ops: Vec<Op>,
    pub at: i64,
    /// The label ids of each message of the thread before the action, sorted. Empty
    /// when the app does not know them. Two actions that cancel each other give it back.
    pub before: Vec<(String, Vec<String>)>,
}

/// A message in the outbox. `at` is Unix seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Unsent {
    /// The id of the row. It gives the order.
    pub id: i64,
    /// The id of the Gmail draft of the message, when Fax knows it.
    pub draft: Option<String>,
    /// The thread of an answer.
    pub thread: Option<String>,
    /// The RFC 5322 text with the `X-Fax-Draft` header, the files and the inline images.
    pub raw: String,
    pub at: i64,
    /// A send request started, and Fax does not know if Gmail sent the message.
    pub sending: bool,
    /// The error of Gmail for a message that Gmail refused.
    pub refused: Option<String>,
    /// The user took the message back to the composer. It is not sent until a draft
    /// save of the composer removes it.
    pub edited: bool,
    /// The id of the message of `draft` after the last save of Fax. When the draft has
    /// another message, it changed in another app, and the outbox does not send it.
    pub expect: Option<String>,
}

/// The columns `message`, `method`, `add_labels` and `remove_labels` of `op`.
fn op_columns(op: &Op) -> (Option<&str>, &'static str, String, String) {
    let json = |labels: &[String]| serde_json::to_string(labels).unwrap_or_else(|_| "[]".into());
    match op {
        Op::Labels { add, remove } => (None, "modify", json(add), json(remove)),
        Op::Message { id, add, remove } => (Some(id), "modify", json(add), json(remove)),
        Op::Trash => (None, "trash", "[]".into(), "[]".into()),
        Op::Untrash => (None, "untrash", "[]".into(), "[]".into()),
    }
}

/// The request of a row. `None` for a row that this version cannot read.
fn row_op(message: Option<String>, method: &str, add: &str, remove: &str) -> Option<Op> {
    let labels = |json: &str| serde_json::from_str::<Vec<String>>(json).ok();
    Some(match (method, message) {
        ("modify", None) => Op::Labels { add: labels(add)?, remove: labels(remove)? },
        ("modify", Some(id)) => Op::Message { id, add: labels(add)?, remove: labels(remove)? },
        ("trash", _) => Op::Trash,
        ("untrash", _) => Op::Untrash,
        _ => return None,
    })
}

/// A thread of the store.
pub struct Stored {
    pub thread: Thread,
    /// The history id of Gmail when the thread was stored.
    pub history_id: String,
    /// False when an attachment of the thread had its bytes in the message. The store
    /// keeps no bytes, so the thread must load from Gmail again for them.
    pub complete: bool,
}

pub struct MailStore {
    conn: Connection,
    /// `None` for a store in memory: in demo mode, in a capture and in a test build.
    path: Option<PathBuf>,
    /// Unix seconds of the last eviction.
    evicted: Option<i64>,
    /// The rows that the store wrote.
    #[cfg(test)]
    pub(crate) writes: usize,
    /// The rows of `heads` that the store wrote.
    #[cfg(test)]
    pub(crate) head_writes: usize,
}

/// Unix seconds.
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Gmail history ids are decimal numbers. A newer change has a larger id. An id that is
/// not a number, such as the empty id of local data, is never newer.
fn newer(new: &str, old: &str) -> bool {
    match (new.parse::<u64>(), old.parse::<u64>()) {
        (Ok(new), Ok(old)) => new > old,
        (Ok(_), Err(_)) => true,
        (Err(_), _) => false,
    }
}

/// Each message is in Trash or Spam. No view of Fax except Trash and Spam shows such a
/// thread, so the store does not keep it.
pub fn thrown_away(thread: &Thread) -> bool {
    thread
        .messages
        .iter()
        .all(|m| m.label_ids.iter().any(|l| l == TRASH || l == SPAM))
}

/// The database file and its `-wal` and `-shm` files.
fn files(path: &Path) -> [PathBuf; 3] {
    let with = |end: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        PathBuf::from(name)
    };
    [path.to_path_buf(), with("-wal"), with("-shm")]
}

/// Delete the files. A file that is not there is not an error.
fn remove_files(path: &Path) -> std::io::Result<()> {
    for file in files(path) {
        match std::fs::remove_file(file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// The file has another schema version.
#[derive(Debug)]
struct OtherVersion(i32);

impl std::fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "schema version {}", self.0)
    }
}

impl std::error::Error for OtherVersion {}

/// The file has another schema version, or it is not a database or is corrupt. Only
/// then is it deleted and built again. A lock or an I/O error keeps the file.
fn to_rebuild(error: &anyhow::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    error.is::<OtherVersion>()
        || matches!(
            error.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::SqliteFailure(e, _)) if matches!(e.code, NotADatabase | DatabaseCorrupt)
        )
}

/// The path of the store of the user. A test build and a capture have none.
fn user_path() -> Option<PathBuf> {
    let guarded = cfg!(test) || crate::focus_guard::in_capture();
    (!guarded).then(|| crate::config::dir().join(FILE))
}

/// The actions in the offline queue of the store file of the user, while no store has
/// it open. It opens the file read-only and does not make a file.
pub fn queued_in_file() -> usize {
    let Some(path) = user_path().filter(|path| path.exists()) else {
        return 0;
    };
    Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|conn| conn.query_row("SELECT COUNT(DISTINCT action) FROM queue", [], |row| row.get::<_, i64>(0)))
        .map_or(0, |count| count as usize)
}

/// The messages in the outbox of the store file of the user, while no store has it
/// open. It opens the file read-only and does not make a file.
pub fn unsent_in_file() -> usize {
    let Some(path) = user_path().filter(|path| path.exists()) else {
        return 0;
    };
    Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|conn| conn.query_row("SELECT COUNT(*) FROM outbox", [], |row| row.get::<_, i64>(0)))
        .map_or(0, |count| count as usize)
}

/// Delete the store file of the user while no store has it open: after a sign-out
/// that kept it, the settings can still clear it.
pub fn delete_file() -> std::io::Result<()> {
    user_path().map_or(Ok(()), |path| remove_files(&path))
}

/// Above `limit` bytes of thread data, remove the threads that were opened or stored
/// longest ago, until the data is at `limit` or below, in short transactions. The result
/// is the threads and the bytes removed. The file does not get smaller: SQLite uses the
/// free pages again.
fn evict(conn: &mut Connection, limit: u64) -> (usize, u64) {
    let result = (|| -> rusqlite::Result<(usize, u64)> {
        let total: i64 = conn.query_row("SELECT COALESCE(SUM(size), 0) FROM threads", [], |row| row.get(0))?;
        let (mut total, mut removed, mut bytes) = (total as u64, 0, 0);
        while total > limit {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let oldest: Vec<(String, String, i64)> = tx
                .prepare("SELECT account, id, size FROM threads ORDER BY opened, stored LIMIT ?1")?
                .query_map([EVICT_CHUNK as i64], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            if oldest.is_empty() {
                break;
            }
            for (account, id, size) in oldest {
                if total <= limit {
                    break;
                }
                tx.execute("DELETE FROM threads WHERE account = ?1 AND id = ?2", params![account, id])?;
                total = total.saturating_sub(size as u64);
                removed += 1;
                bytes += size as u64;
            }
            tx.commit()?;
        }
        Ok((removed, bytes))
    })();
    result.unwrap_or_else(|error| {
        eprintln!("fax: local mail store not evicted: {error}");
        (0, 0)
    })
}

/// An eviction of the store file at `path`.
pub struct Eviction {
    path: PathBuf,
}

impl Eviction {
    /// Evict on a connection of its own. It blocks, so run it on a background thread.
    pub fn run(self) {
        let started = std::time::Instant::now();
        let (removed, bytes) = match Connection::open(&self.path).and_then(|conn| {
            conn.busy_timeout(BUSY)?;
            Ok(conn)
        }) {
            Ok(mut conn) => evict(&mut conn, LIMIT),
            Err(error) => {
                eprintln!("fax: local mail store not evicted: {error}");
                return;
            }
        };
        eprintln!(
            "fax: evict removed={removed} bytes={bytes} total={:.2}s",
            started.elapsed().as_secs_f64()
        );
    }
}

/// The bytes of the store file of the user and of its `-wal` and `-shm` files.
pub fn file_size() -> u64 {
    user_path().map_or(0, |path| {
        files(&path)
            .iter()
            .filter_map(|file| std::fs::metadata(file).ok())
            .map(|metadata| metadata.len())
            .sum()
    })
}

/// Open the file at `path`. A file of another schema version is an error.
fn connect(path: &Path) -> Result<Connection> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // SQLite gives the `-wal` and `-shm` files the mode of the database file.
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    let conn = Connection::open(path)?;
    let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if !matches!(version, 0 | 2 | 3 | 4 | VERSION) {
        return Err(OtherVersion(version).into());
    }
    // Version 4 has the outbox without `expect`.
    if version == 4 {
        conn.execute_batch("ALTER TABLE outbox ADD COLUMN expect TEXT;")?;
    }
    setup(&conn)?;
    // A file from before can have another mode.
    for file in files(path).iter().filter(|file| file.exists()) {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(conn)
}

fn setup(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY)?;
    let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
    conn.execute_batch(SCHEMA)?;
    conn.pragma_update(None, "user_version", VERSION)
}

/// The thread without the bytes of its attachments.
fn without_bytes(thread: &Thread) -> Thread {
    let mut thread = thread.clone();
    for attachment in thread.messages.iter_mut().flat_map(|m| &mut m.attachments) {
        if let AttachmentBody::Data(bytes) = &mut attachment.body {
            bytes.clear();
        }
    }
    thread
}

/// The thread without bodies and without attachment bytes, for the list.
fn headers_only(thread: &Thread) -> Thread {
    let mut thread = without_bytes(thread);
    for message in &mut thread.messages {
        message.body.clear();
        message.html = None;
    }
    thread
}

impl MailStore {
    /// A store that writes no file.
    pub fn memory() -> Self {
        let conn = Connection::open_in_memory().expect("SQLite opens a database in memory");
        setup(&conn).expect("SQLite sets up a database in memory");
        Self::with(conn, None)
    }

    fn with(conn: Connection, path: Option<PathBuf>) -> Self {
        Self {
            conn,
            path,
            evicted: None,
            #[cfg(test)]
            writes: 0,
            #[cfg(test)]
            head_writes: 0,
        }
    }

    /// The store of the user. A test build and a capture get a store in memory, so that
    /// they open no file of the user.
    pub fn open() -> Self {
        user_path().map_or_else(Self::memory, Self::at)
    }

    /// Open the file at `path`. A file of another schema version, or a file that is not a
    /// database, is deleted and built again. When the file does not open, the store is
    /// in memory and the file stays.
    pub(crate) fn at(path: PathBuf) -> Self {
        let conn = connect(&path).or_else(|error| {
            if !to_rebuild(&error) {
                return Err(error);
            }
            remove_files(&path)?;
            connect(&path)
        });
        match conn {
            Ok(conn) => Self::with(conn, Some(path)),
            Err(error) => {
                eprintln!("fax: local mail store not opened: {error}");
                Self::memory()
            }
        }
    }

    /// The stored thread `id` of `account`.
    pub fn get(&self, account: &str, id: &str) -> Option<Stored> {
        let (history_id, data): (String, Vec<u8>) = self
            .conn
            .query_row(
                "SELECT history_id, data FROM threads WHERE account = ?1 AND id = ?2",
                params![account, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .ok()??;
        let thread: Thread = serde_json::from_slice(&data).ok()?;
        let complete = !thread
            .messages
            .iter()
            .flat_map(|m| &m.attachments)
            .any(|a| matches!(&a.body, AttachmentBody::Data(bytes) if bytes.is_empty()));
        Some(Stored {
            thread,
            history_id,
            complete,
        })
    }

    /// The listed threads that the store does not have with their listed history id.
    pub fn missing<'a>(&self, account: &str, listed: &'a [ThreadRef]) -> Vec<&'a ThreadRef> {
        let Ok(mut query) = self
            .conn
            .prepare_cached("SELECT history_id FROM threads WHERE account = ?1 AND id = ?2")
        else {
            return Vec::new();
        };
        listed
            .iter()
            .filter(|r| {
                let old: Option<String> = query
                    .query_row(params![account, r.id], |row| row.get(0))
                    .optional()
                    .ok()
                    .flatten();
                old.is_none_or(|old| newer(&r.history_id, &old))
            })
            .collect()
    }

    /// Store threads with their bodies, in one transaction. A thread that the store has
    /// with the same or a newer history id is not written. The result is the bytes written.
    pub fn put(&mut self, account: &str, threads: &[(&Thread, &str)]) -> u64 {
        let result = (|| -> rusqlite::Result<(u64, usize)> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let (mut bytes, mut rows) = (0, 0);
            for (thread, history_id) in threads {
                let old: Option<String> = tx
                    .query_row(
                        "SELECT history_id FROM threads WHERE account = ?1 AND id = ?2",
                        params![account, thread.id],
                        |row| row.get(0),
                    )
                    .optional()?;
                // Only data that Gmail gave with its history id goes in.
                let valid = history_id.parse::<u64>().is_ok();
                if !valid || old.is_some_and(|old| !newer(history_id, &old)) {
                    continue;
                }
                let Ok(data) = serde_json::to_vec(&without_bytes(thread)) else {
                    continue;
                };
                tx.execute(
                    "INSERT INTO threads (account, id, history_id, data, size, stored, opened)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
                     ON CONFLICT (account, id) DO UPDATE SET
                         history_id = excluded.history_id, data = excluded.data,
                         size = excluded.size, stored = excluded.stored",
                    params![account, thread.id, history_id, data, data.len() as i64, now()],
                )?;
                bytes += data.len() as u64;
                rows += 1;
            }
            tx.commit()?;
            Ok((bytes, rows))
        })();
        match result {
            Ok((bytes, _rows)) => {
                #[cfg(test)]
                {
                    self.writes += _rows;
                }
                bytes
            }
            Err(error) => {
                eprintln!("fax: local mail store not written: {error}");
                0
            }
        }
    }

    /// A sync loaded the headers of a stored thread with a newer history id. When the
    /// thread has the same messages, only labels changed: the stored thread takes them.
    /// A new message makes the stored bodies older, and they stay as they are.
    pub fn relabel(&mut self, account: &str, thread: &Thread, history_id: &str) {
        let Some(Stored {
            thread: mut stored,
            history_id: old,
            ..
        }) = self.get(account, &thread.id)
        else {
            return;
        };
        let same = stored.messages.len() == thread.messages.len()
            && stored.messages.iter().zip(&thread.messages).all(|(a, b)| a.id == b.id);
        if !same || !newer(history_id, &old) {
            return;
        }
        for (message, new) in stored.messages.iter_mut().zip(&thread.messages) {
            message.label_ids = new.label_ids.clone();
            message.unread = new.unread;
        }
        let Ok(data) = serde_json::to_vec(&stored) else {
            return;
        };
        match self.conn.execute(
            "UPDATE threads SET history_id = ?3, data = ?4, size = ?5 WHERE account = ?1 AND id = ?2",
            params![account, thread.id, history_id, data, data.len() as i64],
        ) {
            Ok(_rows) => {
                #[cfg(test)]
                {
                    self.writes += _rows;
                }
            }
            Err(error) => eprintln!("fax: local mail store not written: {error}"),
        }
    }

    /// Remove threads that Gmail no longer has, or that are in Trash or Spam.
    pub fn remove(&mut self, account: &str, ids: &[&str]) {
        let result = (|| -> rusqlite::Result<()> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for id in ids {
                tx.execute(
                    "DELETE FROM threads WHERE account = ?1 AND id = ?2",
                    params![account, id],
                )?;
                tx.execute("DELETE FROM heads WHERE account = ?1 AND id = ?2", params![account, id])?;
            }
            tx.commit()
        })();
        if let Err(error) = result {
            eprintln!("fax: local mail store not written: {error}");
        }
    }

    /// Store the headers of threads for the lists, in one transaction. A thread that the
    /// store has with the same or a newer history id is not written.
    pub fn put_heads(&mut self, account: &str, threads: &[(&Thread, &str)]) {
        let result = (|| -> rusqlite::Result<usize> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut rows = 0;
            for (thread, history_id) in threads {
                let old: Option<String> = tx
                    .query_row(
                        "SELECT history_id FROM heads WHERE account = ?1 AND id = ?2",
                        params![account, thread.id],
                        |row| row.get(0),
                    )
                    .optional()?;
                let valid = history_id.parse::<u64>().is_ok();
                if !valid || old.is_some_and(|old| !newer(history_id, &old)) {
                    continue;
                }
                let Ok(data) = serde_json::to_vec(&headers_only(thread)) else {
                    continue;
                };
                tx.execute(
                    "INSERT INTO heads (account, id, history_id, data) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (account, id) DO UPDATE SET
                         history_id = excluded.history_id, data = excluded.data",
                    params![account, thread.id, history_id, data],
                )?;
                rows += 1;
            }
            tx.commit()?;
            Ok(rows)
        })();
        match result {
            Ok(_rows) => {
                #[cfg(test)]
                {
                    self.head_writes += _rows;
                }
            }
            Err(error) => eprintln!("fax: local mail store not written: {error}"),
        }
    }

    /// The stored headers of the listed threads, with their history ids. A thread that
    /// the store does not have is left out.
    pub fn heads(&self, account: &str, listed: &[ThreadRef]) -> Vec<(Thread, String)> {
        let Ok(mut query) = self
            .conn
            .prepare_cached("SELECT history_id, data FROM heads WHERE account = ?1 AND id = ?2")
        else {
            return Vec::new();
        };
        listed
            .iter()
            .filter_map(|r| {
                let (history_id, data): (String, Vec<u8>) = query
                    .query_row(params![account, r.id], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
                    .ok()??;
                Some((serde_json::from_slice(&data).ok()?, history_id))
            })
            .collect()
    }

    /// Keep the list of `view` and the history id of the mailbox at which it is
    /// correct, in one transaction. A list that did not change is not written. The
    /// headers of threads that no list has go.
    pub fn put_list(&mut self, account: &str, view: &str, listed: &[ThreadRef], history_id: &str) {
        if self.list(account, view).is_some_and(|(old, id)| old == listed && id == history_id) {
            return;
        }
        let result = (|| -> rusqlite::Result<()> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM listed WHERE account = ?1 AND view = ?2",
                params![account, view],
            )?;
            for (position, r) in listed.iter().enumerate() {
                tx.execute(
                    "INSERT INTO listed (account, view, position, id, history_id)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![account, view, position as i64, r.id, r.history_id],
                )?;
            }
            tx.execute(
                "INSERT INTO lists (account, view, history_id, saved) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (account, view) DO UPDATE SET
                     history_id = excluded.history_id, saved = excluded.saved",
                params![account, view, history_id, now()],
            )?;
            tx.execute(
                "DELETE FROM heads WHERE account = ?1
                 AND id NOT IN (SELECT id FROM listed WHERE account = ?1)",
                params![account],
            )?;
            tx.commit()
        })();
        if let Err(error) = result {
            eprintln!("fax: local mail store not written: {error}");
        }
    }

    /// The stored list of `view`, and the history id of the mailbox at which it is
    /// correct. The id is empty when it is not known.
    pub fn list(&self, account: &str, view: &str) -> Option<(Vec<ThreadRef>, String)> {
        let history_id: String = self
            .conn
            .query_row(
                "SELECT history_id FROM lists WHERE account = ?1 AND view = ?2",
                params![account, view],
                |row| row.get(0),
            )
            .optional()
            .ok()??;
        let listed = self
            .conn
            .prepare_cached(
                "SELECT id, history_id FROM listed WHERE account = ?1 AND view = ?2 ORDER BY position",
            )
            .and_then(|mut query| {
                query
                    .query_map(params![account, view], |row| {
                        Ok(ThreadRef { id: row.get(0)?, history_id: row.get(1)? })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .ok()?;
        Some((listed, history_id))
    }

    /// The account that saved a list last: the account that was signed in last.
    pub fn last_account(&self) -> Option<String> {
        self.conn
            .query_row("SELECT account FROM lists ORDER BY saved DESC LIMIT 1", [], |row| row.get(0))
            .optional()
            .ok()?
    }

    /// The user opened the thread at `at` (Unix seconds). Eviction keeps it longer.
    pub fn opened(&mut self, account: &str, id: &str, at: i64) {
        let _ = self.conn.execute(
            "UPDATE threads SET opened = ?3 WHERE account = ?1 AND id = ?2",
            params![account, id, at],
        );
    }

    /// An eviction at the first call, and then at most once in 24 hours. `at` is Unix
    /// seconds. Run the result on a background thread: it has a connection of its own.
    pub fn eviction(&mut self, at: i64) -> Option<Eviction> {
        if self.evicted.is_some_and(|last| at - last < EVICT_EVERY) {
            return None;
        }
        self.evicted = Some(at);
        // A store in memory is small, and another connection cannot see it.
        self.path.clone().map(|path| Eviction { path })
    }

    /// The bytes on disk: the file and its `-wal` and `-shm` files. A store in memory
    /// gives the size of its pages.
    pub fn size(&self) -> u64 {
        match &self.path {
            Some(path) => files(path)
                .iter()
                .filter_map(|file| std::fs::metadata(file).ok())
                .map(|metadata| metadata.len())
                .sum(),
            None => self
                .conn
                .query_row(
                    "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .map_or(0, |size| size as u64),
        }
    }

    /// Add the requests of an action to the end of the offline queue of `account`, in
    /// one transaction. False when the store did not write them.
    pub fn enqueue(&mut self, account: &str, queued: &Queued) -> bool {
        let before = serde_json::to_string(&queued.before).unwrap_or_else(|_| "[]".into());
        let result = (|| -> rusqlite::Result<()> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for op in &queued.ops {
                let (message, method, add, remove) = op_columns(op);
                tx.execute(
                    "INSERT INTO queue (account, action, thread, message, method, add_labels, remove_labels, queued, before)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![account, queued.action, queued.thread, message, method, add, remove, queued.at, before],
                )?;
            }
            tx.commit()
        })();
        result
            .map_err(|error| eprintln!("fax: offline queue not written: {error}"))
            .is_ok()
    }

    /// The offline queue of `account`: its actions in their order.
    pub fn queue(&self, account: &str) -> Vec<Queued> {
        let rows = self
            .conn
            .prepare(
                "SELECT action, thread, message, method, add_labels, remove_labels, queued, before
                 FROM queue WHERE account = ?1 ORDER BY id",
            )
            .and_then(|mut query| {
                query
                    .query_map([account], |row| {
                        let (method, add, remove): (String, String, String) = (row.get(3)?, row.get(4)?, row.get(5)?);
                        let op = row_op(row.get(2)?, &method, &add, &remove);
                        let before = serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or_default();
                        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, op, row.get::<_, i64>(6)?, before))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default();
        let mut queue: Vec<Queued> = Vec::new();
        for (action, thread, op, at, before) in rows {
            match queue.iter_mut().find(|queued| queued.action == action) {
                Some(queued) => queued.ops.extend(op),
                None => queue.push(Queued { action, thread, ops: op.into_iter().collect(), at, before }),
            }
        }
        queue.retain(|queued| !queued.ops.is_empty());
        queue
    }

    /// Remove the requests of `action` from the offline queue of `account`.
    pub fn dequeue(&mut self, account: &str, action: i64) {
        if let Err(error) = self
            .conn
            .execute("DELETE FROM queue WHERE account = ?1 AND action = ?2", params![account, action])
        {
            eprintln!("fax: offline queue not written: {error}");
        }
    }

    /// Add a message to the end of the outbox of `account`. A message with an id of 0
    /// gets a new id. The result is the id, or `None` when the store did not write it.
    pub fn put_unsent(&mut self, account: &str, unsent: &Unsent) -> Option<i64> {
        let id = (unsent.id != 0).then_some(unsent.id);
        let result = self.conn.execute(
            "INSERT INTO outbox (id, account, draft, thread, raw, queued, sending, refused, edited, expect)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                id,
                account,
                unsent.draft,
                unsent.thread,
                unsent.raw.as_bytes(),
                unsent.at,
                unsent.sending,
                unsent.refused,
                unsent.edited,
                unsent.expect
            ],
        );
        match result {
            Ok(_) => Some(self.conn.last_insert_rowid()),
            Err(error) => {
                eprintln!("fax: outbox not written: {error}");
                None
            }
        }
    }

    /// The outbox of `account`, in its order.
    pub fn unsent(&self, account: &str) -> Vec<Unsent> {
        self.conn
            .prepare(
                "SELECT id, draft, thread, raw, queued, sending, refused, edited, expect
                 FROM outbox WHERE account = ?1 ORDER BY id",
            )
            .and_then(|mut query| {
                query
                    .query_map([account], |row| {
                        Ok(Unsent {
                            id: row.get(0)?,
                            draft: row.get(1)?,
                            thread: row.get(2)?,
                            raw: String::from_utf8_lossy(&row.get::<_, Vec<u8>>(3)?).into_owned(),
                            at: row.get(4)?,
                            sending: row.get(5)?,
                            refused: row.get(6)?,
                            edited: row.get(7)?,
                            expect: row.get(8)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_else(|error| {
                eprintln!("fax: outbox not read: {error}");
                Vec::new()
            })
    }

    /// Write the draft id, the send state, the refusal and the edit mark of a message of
    /// the outbox.
    pub fn update_unsent(&mut self, account: &str, unsent: &Unsent) {
        if let Err(error) = self.conn.execute(
            "UPDATE outbox SET draft = ?3, sending = ?4, refused = ?5, edited = ?6 WHERE account = ?1 AND id = ?2",
            params![account, unsent.id, unsent.draft, unsent.sending, unsent.refused, unsent.edited],
        ) {
            eprintln!("fax: outbox not written: {error}");
        }
    }

    /// Remove a message from the outbox of `account`.
    pub fn remove_unsent(&mut self, account: &str, id: i64) {
        if let Err(error) = self
            .conn
            .execute("DELETE FROM outbox WHERE account = ?1 AND id = ?2", params![account, id])
        {
            eprintln!("fax: outbox not written: {error}");
        }
    }

    /// Close the store and delete its files.
    pub fn delete(self) -> std::io::Result<()> {
        let Self { conn, path, .. } = self;
        drop(conn);
        path.map_or(Ok(()), |path| remove_files(&path))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::gmail::{Attachment, Message};

    const ME: &str = "me@example.com";

    /// An empty directory of its own for each test.
    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-mail-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn thread(id: &str, body: &str) -> Thread {
        Thread {
            id: id.into(),
            messages: vec![Message {
                id: format!("{id}-1"),
                from_name: "Ann Lee".into(),
                from_email: "ann@example.com".into(),
                to: ME.into(),
                cc: String::new(),
                bcc: String::new(),
                subject: format!("Subject {id}"),
                date: 1_700_000_000_000,
                snippet: String::new(),
                body: body.into(),
                html: Some(format!("<p>{body}</p><script>alert(1)</script>")),
                unread: false,
                label_ids: vec!["INBOX".into()],
                rfc_id: String::new(),
                references: String::new(),
                reply_to: String::new(),
                attachments: Vec::new(),
                has_attachment: false,
            }],
        }
    }

    #[test]
    fn keeps_a_thread_as_it_was_stored() {
        let mut store = MailStore::memory();
        let a = thread("a", "Hello");
        store.put(ME, &[(&a, "10")]);
        let stored = store.get(ME, "a").unwrap();
        // Mail HTML comes back unchanged. The web view of the mail makes it safe.
        assert_eq!(stored.thread, a);
        assert_eq!(stored.history_id, "10");
        assert!(stored.complete);
        // Another account does not see it.
        assert!(store.get("other@example.com", "a").is_none());
    }

    #[test]
    fn writes_a_thread_once_for_each_history_id() {
        let mut store = MailStore::memory();
        let a = thread("a", "Hello");
        assert!(store.put(ME, &[(&a, "10")]) > 0);
        // The same history id, and an older one, write nothing.
        assert_eq!(store.put(ME, &[(&a, "10")]), 0);
        assert_eq!(store.put(ME, &[(&a, "9")]), 0);
        assert_eq!(store.writes, 1);
        // A label change writes that thread only, and keeps the bodies.
        let b = thread("b", "Other");
        store.put(ME, &[(&b, "10")]);
        let mut headers = thread("a", "");
        headers.messages[0].html = None;
        headers.messages[0].label_ids = vec!["L1".into()];
        store.relabel(ME, &headers, "12");
        assert_eq!(store.writes, 3);
        let stored = store.get(ME, "a").unwrap();
        assert_eq!(stored.history_id, "12");
        assert_eq!(stored.thread.messages[0].label_ids, ["L1"]);
        assert_eq!(stored.thread.messages[0].body, "Hello");
        // The same change again writes nothing.
        store.relabel(ME, &headers, "12");
        assert_eq!(store.writes, 3);
        // A new message is not a label change: the stored bodies stay as they are.
        headers.messages.push(headers.messages[0].clone());
        headers.messages[1].id = "a-2".into();
        store.relabel(ME, &headers, "13");
        assert_eq!(store.writes, 3);
        assert_eq!(store.get(ME, "a").unwrap().history_id, "12");
    }

    #[test]
    fn keeps_no_attachment_bytes() {
        let mut store = MailStore::memory();
        let mut a = thread("a", "Hello");
        a.messages[0].attachments = vec![Attachment {
            part_id: "2".into(),
            name: "logo.png".into(),
            mime_type: "image/png".into(),
            size: 3,
            content_id: Some("logo".into()),
            inline: true,
            body: AttachmentBody::Data(vec![1, 2, 3]),
        }];
        store.put(ME, &[(&a, "10")]);
        let stored = store.get(ME, "a").unwrap();
        assert_eq!(stored.thread.messages[0].attachments[0].body, AttachmentBody::Data(Vec::new()));
        assert!(!stored.complete);
    }

    #[test]
    fn lists_the_threads_that_it_does_not_have() {
        let mut store = MailStore::memory();
        store.put(ME, &[(&thread("a", "x"), "10"), (&thread("b", "x"), "10")]);
        let listed = [
            ThreadRef { id: "a".into(), history_id: "10".into() },
            ThreadRef { id: "b".into(), history_id: "11".into() },
            ThreadRef { id: "c".into(), history_id: "10".into() },
        ];
        let missing: Vec<&str> = store.missing(ME, &listed).iter().map(|r| r.id.as_str()).collect();
        assert_eq!(missing, ["b", "c"]);
        store.remove(ME, &["a"]);
        assert!(store.get(ME, "a").is_none());
    }

    #[test]
    fn evicts_the_threads_opened_longest_ago() {
        let mut store = MailStore::memory();
        let body = "x".repeat(1000);
        for id in ["a", "b", "c", "d"] {
            store.put(ME, &[(&thread(id, &body), "1")]);
        }
        store.opened(ME, "a", 400);
        store.opened(ME, "b", 100);
        store.opened(ME, "c", 300);
        store.opened(ME, "d", 200);
        let size = |store: &MailStore, id: &str| {
            serde_json::to_vec(&store.get(ME, id).unwrap().thread).unwrap().len() as u64
        };
        let one = size(&store, "a");
        // Room for two threads: "b" and "d" go.
        assert_eq!(evict(&mut store.conn, 2 * one + one / 2), (2, 2 * one));
        let kept: Vec<bool> = ["a", "b", "c", "d"].iter().map(|id| store.get(ME, id).is_some()).collect();
        assert_eq!(kept, [true, false, true, false]);
        // Below the limit, nothing goes.
        assert_eq!(evict(&mut store.conn, LIMIT), (0, 0));
    }

    #[test]
    fn evicts_at_the_start_and_then_once_a_day_on_its_own_connection() {
        let dir = directory("evict");
        let path = dir.join(FILE);
        let mut store = MailStore::at(path.clone());
        let eviction = store.eviction(1_000).expect("the first call evicts");
        assert_eq!(eviction.path, path);
        // The other connection works while the store stays open.
        store.put(ME, &[(&thread("a", "Hello"), "1")]);
        eviction.run();
        assert!(store.get(ME, "a").is_some());
        assert!(store.eviction(1_000 + EVICT_EVERY - 1).is_none());
        assert!(store.eviction(1_000 + EVICT_EVERY).is_some());
        // A store in memory has no file for another connection.
        assert!(MailStore::memory().eviction(1_000).is_none());

        // A write of the app waits while the other connection writes, and does not fail.
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let commit = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            other.execute_batch("COMMIT").unwrap();
        });
        assert!(store.put(ME, &[(&thread("b", "Hello"), "1")]) > 0);
        commit.join().unwrap();
    }

    #[test]
    fn the_files_have_mode_0600_and_delete_removes_them() {
        let dir = directory("mode");
        let path = dir.join(FILE);
        let mut store = MailStore::at(path.clone());
        store.put(ME, &[(&thread("a", "Hello"), "1")]);
        let mode: String = store.conn.pragma_query_value(None, "journal_mode", |row| row.get(0)).unwrap();
        assert_eq!(mode, "wal");
        assert!(store.size() > 0);
        for file in files(&path) {
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", file.display());
        }
        // The data stays after a restart.
        drop(store);
        let store = MailStore::at(path.clone());
        assert!(store.get(ME, "a").is_some());
        store.delete().unwrap();
        for file in files(&path) {
            assert!(!file.exists(), "{}", file.display());
        }
        // The directory stays.
        assert!(dir.exists());
    }

    #[test]
    fn builds_a_file_of_another_version_again() {
        let dir = directory("version");
        let path = dir.join(FILE);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE threads (old TEXT); PRAGMA user_version = 99;").unwrap();
        }
        let mut store = MailStore::at(path.clone());
        assert_eq!(store.path.as_deref(), Some(path.as_path()));
        store.put(ME, &[(&thread("a", "Hello"), "1")]);
        assert!(store.get(ME, "a").is_some());
        let version: i32 = store.conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, VERSION);
        // A broken file is built again too.
        drop(store);
        std::fs::write(&path, "not a database").unwrap();
        let store = MailStore::at(path.clone());
        assert_eq!(store.path.as_deref(), Some(path.as_path()));
        assert!(store.get(ME, "a").is_none());
    }

    #[test]
    fn a_test_build_opens_no_file() {
        let store = MailStore::open();
        assert!(store.path.is_none());
        assert!(user_path().is_none());
        assert_eq!(file_size(), 0);
        delete_file().unwrap();
    }

    #[test]
    fn data_without_a_history_id_never_replaces_a_stored_thread() {
        let mut store = MailStore::memory();
        let mut a = thread("a", "Gmail");
        store.put(ME, &[(&a, "10")]);
        a.messages[0].body = "Local".into();
        assert_eq!(store.put(ME, &[(&a, "")]), 0);
        assert_eq!(store.put(ME, &[(&thread("b", "Local"), "")]), 0);
        assert_eq!(store.get(ME, "a").unwrap().thread.messages[0].body, "Gmail");
        assert!(store.get(ME, "b").is_none());
        store.relabel(ME, &a, "");
        assert_eq!(store.get(ME, "a").unwrap().history_id, "10");
    }

    #[test]
    fn a_file_that_does_not_open_stays() {
        use std::os::unix::fs::PermissionsExt;
        let dir = directory("locked");
        let path = dir.join(FILE);
        MailStore::at(path.clone()).put(ME, &[(&thread("a", "Hello"), "1")]);
        // A file that the user cannot read is an I/O error, not a broken database.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let store = MailStore::at(path.clone());
        assert!(store.path.is_none());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(MailStore::at(path).get(ME, "a").is_some());
    }

    fn refs(ids: &[(&str, &str)]) -> Vec<ThreadRef> {
        ids.iter()
            .map(|(id, history_id)| ThreadRef { id: id.to_string(), history_id: history_id.to_string() })
            .collect()
    }

    #[test]
    fn keeps_the_list_of_a_view_with_the_headers_of_its_threads() {
        let mut store = MailStore::memory();
        assert!(store.last_account().is_none());
        let (a, b) = (thread("a", "Body a"), thread("b", "Body b"));
        store.put_heads(ME, &[(&a, "10"), (&b, "11")]);
        assert_eq!(store.head_writes, 2);
        // The same history id writes nothing, and data without one does not go in.
        store.put_heads(ME, &[(&a, "10"), (&thread("c", "x"), "")]);
        assert_eq!(store.head_writes, 2);
        let list = refs(&[("b", "11"), ("a", "10")]);
        store.put_list(ME, "INBOX", &list, "50");
        assert_eq!(store.list(ME, "INBOX"), Some((list.clone(), "50".into())));
        assert_eq!(store.last_account().as_deref(), Some(ME));
        // The headers keep no bodies.
        let heads = store.heads(ME, &list);
        let ids: Vec<&str> = heads.iter().map(|(t, _)| t.id.as_str()).collect();
        assert_eq!(ids, ["b", "a"]);
        assert_eq!(heads[1].1, "10");
        assert!(heads[1].0.messages[0].body.is_empty() && heads[1].0.messages[0].html.is_none());
        assert_eq!(heads[1].0.messages[0].subject, "Subject a");
        // Another account sees nothing.
        assert!(store.list("other@example.com", "INBOX").is_none());
        assert!(store.heads("other@example.com", &list).is_empty());
        // A new list keeps the headers of its threads only.
        store.put_list(ME, "INBOX", &refs(&[("b", "11")]), "51");
        assert!(store.heads(ME, &list).iter().all(|(t, _)| t.id == "b"));
        // A thread that leaves the store leaves the lists data too.
        store.remove(ME, &["b"]);
        assert!(store.heads(ME, &list).is_empty());
    }

    #[test]
    fn builds_a_file_of_version_1_again() {
        let dir = directory("version-1");
        let path = dir.join(FILE);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE threads (account TEXT, id TEXT, history_id TEXT, stored INTEGER,
                 opened INTEGER, size INTEGER, data BLOB, PRIMARY KEY (account, id));
                 INSERT INTO threads VALUES ('me@example.com', 'a', '1', 0, 0, 2, '{}');
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        let mut store = MailStore::at(path.clone());
        assert_eq!(store.path.as_deref(), Some(path.as_path()));
        assert!(store.get(ME, "a").is_none());
        store.put_list(ME, "INBOX", &refs(&[("a", "1")]), "5");
        assert!(store.list(ME, "INBOX").is_some());
    }

    fn queued(action: i64, thread: &str, ops: Vec<Op>) -> Queued {
        Queued { action, thread: thread.into(), ops, at: 1_700_000_000, before: Vec::new() }
    }

    #[test]
    fn the_offline_queue_keeps_its_order_and_stays_after_a_restart() {
        let dir = directory("queue");
        let path = dir.join(FILE);
        let mut store = MailStore::at(path.clone());
        let restore = Queued {
            before: vec![("a-1".into(), vec!["IMPORTANT".into(), "TRASH".into()])],
            ..queued(1, "a", vec![Op::Untrash, Op::labels(&["INBOX"], &[])])
        };
        let star = queued(2, "b", vec![Op::Message { id: "b-1".into(), add: vec!["STARRED".into()], remove: Vec::new() }]);
        let trash = queued(3, "a", vec![Op::Trash]);
        for action in [&restore, &star, &trash] {
            assert!(store.enqueue(ME, action));
        }
        assert!(store.queue("other@example.com").is_empty());
        drop(store);
        let mut store = MailStore::at(path.clone());
        assert_eq!(store.queue(ME), [restore.clone(), star, trash.clone()]);
        store.dequeue(ME, 2);
        assert_eq!(store.queue(ME), [restore, trash]);
        // A row has ids, label ids, the method and the time only.
        let columns: Vec<String> = store
            .conn
            .prepare("SELECT name FROM pragma_table_info('queue')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            columns,
            ["id", "account", "action", "thread", "message", "method", "add_labels", "remove_labels", "queued", "before"]
        );
        for file in files(&path) {
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", file.display());
        }
        // A test build reads no file of the user.
        assert_eq!(queued_in_file(), 0);
    }

    #[test]
    fn a_file_of_version_2_gets_the_queue_and_keeps_its_mail() {
        let dir = directory("version-2");
        let path = dir.join(FILE);
        MailStore::at(path.clone()).put(ME, &[(&thread("a", "Hello"), "1")]);
        // The file as version 2 made it: without the queue.
        Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TABLE queue; PRAGMA user_version = 2;")
            .unwrap();
        let mut store = MailStore::at(path.clone());
        assert!(store.get(ME, "a").is_some(), "the mail stays");
        assert!(store.enqueue(ME, &queued(1, "a", vec![Op::Trash])));
        assert_eq!(store.queue(ME).len(), 1);
        let version: i32 = store.conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, VERSION);
    }

    fn unsent(raw: &str) -> Unsent {
        Unsent {
            id: 0,
            draft: None,
            thread: Some("t1".into()),
            raw: raw.into(),
            at: 1_700_000_000,
            sending: false,
            refused: None,
            edited: false,
            expect: Some("m-1".into()),
        }
    }

    #[test]
    fn the_outbox_keeps_the_whole_message_in_its_order_after_a_restart() {
        let dir = directory("outbox");
        let path = dir.join(FILE);
        let mut store = MailStore::at(path.clone());
        // The message with a file, as Fax writes it.
        let raw = "To: ann@example.com\r\nSubject: Plan\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
                   --b\r\nContent-Type: text/plain\r\n\r\nHello\r\n--b\r\nContent-Type: image/png\r\n\
                   Content-Transfer-Encoding: base64\r\n\r\nAQID\r\n--b--\r\n";
        let first = store.put_unsent(ME, &unsent(raw)).unwrap();
        let second = store.put_unsent(ME, &unsent("Subject: Two\r\n\r\nText")).unwrap();
        assert!(first < second);
        assert!(store.unsent("other@example.com").is_empty());
        let mut changed = store.unsent(ME)[0].clone();
        changed.draft = Some("r-1".into());
        changed.sending = true;
        changed.refused = Some("HTTP 400".into());
        changed.edited = true;
        store.update_unsent(ME, &changed);
        drop(store);
        let mut store = MailStore::at(path.clone());
        let kept = store.unsent(ME);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], changed);
        assert_eq!(kept[0].raw, raw);
        assert_eq!(kept[1].raw, "Subject: Two\r\n\r\nText");
        for file in files(&path) {
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", file.display());
        }
        store.remove_unsent(ME, first);
        assert_eq!(store.unsent(ME).len(), 1);
        // A row with an id keeps it, so that a new store has the same order.
        let mut fresh = MailStore::memory();
        assert_eq!(fresh.put_unsent(ME, &Unsent { id: 7, ..unsent("x") }), Some(7));
        // A test build reads no file of the user.
        assert_eq!(unsent_in_file(), 0);
    }

    #[test]
    fn a_file_of_version_3_gets_the_outbox_and_keeps_its_queue() {
        let dir = directory("version-3");
        let path = dir.join(FILE);
        {
            let mut store = MailStore::at(path.clone());
            store.put(ME, &[(&thread("a", "Hello"), "1")]);
            assert!(store.enqueue(ME, &queued(1, "a", vec![Op::Trash])));
        }
        Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TABLE outbox; PRAGMA user_version = 3;")
            .unwrap();
        let mut store = MailStore::at(path.clone());
        assert!(store.get(ME, "a").is_some(), "the mail stays");
        assert_eq!(store.queue(ME).len(), 1, "the queue stays");
        assert!(store.put_unsent(ME, &unsent("x")).is_some());
        let version: i32 = store.conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, VERSION);
    }

    #[test]
    fn a_file_of_version_4_gets_the_expected_message_of_the_outbox() {
        let dir = directory("version-4");
        let path = dir.join(FILE);
        {
            let mut store = MailStore::at(path.clone());
            store.put_unsent(ME, &unsent("x"));
        }
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "ALTER TABLE outbox DROP COLUMN expect; PRAGMA user_version = 4;",
            )
            .unwrap();
        let mut store = MailStore::at(path.clone());
        assert_eq!(store.unsent(ME).len(), 1, "the outbox stays");
        assert_eq!(store.unsent(ME)[0].expect, None);
        assert!(store.put_unsent(ME, &unsent("y")).is_some());
        assert_eq!(store.unsent(ME)[1].expect.as_deref(), Some("m-1"));
        let version: i32 = store.conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, VERSION);
    }

    #[test]
    fn a_failed_delete_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = directory("undeletable");
        let path = dir.join(FILE);
        let store = MailStore::at(path.clone());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = store.delete();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert!(path.exists());
    }
}
