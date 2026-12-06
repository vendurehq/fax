//! The signal for new mail: one IMAP connection to Gmail in IDLE mode (RFC 2177).
//! Gmail tells the connection when the inbox changes. The app then starts the same
//! check and sync as the 60-second check (`ui/poll.rs`). IMAP is a signal only:
//! Fax reads no mail through it. It sends no FETCH, SEARCH or STORE.
//!
//! The flow: TLS to `imap.gmail.com:993`, the greeting, `AUTHENTICATE XOAUTH2`,
//! `EXAMINE INBOX` (read-only), then `IDLE`. Before `RENEW`, `DONE` ends the IDLE and a
//! new `IDLE` starts. At a stop, `DONE` and `LOGOUT`.
//!
//! All server text is hostile input. A line has a length limit, a literal has a size
//! limit, and a bad answer ends the connection, never the app. No server text goes to
//! a log: a log line has states, counts and times only.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::focus_guard;

/// Gmail IMAP: implicit TLS on port 993.
const HOST: &str = "imap.gmail.com";
const PORT: u16 = 993;
/// The longest line that Fax reads. The answers of this flow are short.
const MAX_LINE: usize = 8 * 1024;
/// The largest literal (`{n}`) that Fax skips. A larger one ends the connection.
const MAX_LITERAL: usize = 64 * 1024;
/// The time of one IDLE. RFC 2177 says to end it before 29 minutes. Google gives no
/// limit. A shorter time also finds a dead connection sooner.
pub const RENEW: Duration = Duration::from_secs(10 * 60);
/// The read timeout of the socket. After each timeout, Fax looks at the clock and at
/// the stop flag.
const STEP: Duration = Duration::from_secs(30);
/// The longest wait for the answer to a command.
const ANSWER: Duration = Duration::from_secs(30);
/// A gap on the wall clock between two reads that is longer than this is a sleep of
/// the Mac. The connection is then probably dead, so Fax connects again at once.
const WOKE: Duration = Duration::from_secs(90);
/// The longest wait before Fax connects again.
const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// After this time with the state `On`, a lost connection is not a failure in a row.
/// Gmail ends a session when its access token expires (about 1 hour).
const HEALTHY: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// The state of the connection, for the settings row and the pace of the check.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Fax connects, or waits to connect again.
    Connecting,
    /// IDLE runs.
    On,
    /// The sign-in does not have the scope `https://mail.google.com/`.
    SignInAgain,
    /// Gmail refused the sign-in for IMAP, also with a new access token. For example,
    /// an administrator turned IMAP off.
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    State(State),
    /// The inbox changed: a new message (`EXISTS`), a removed message (`EXPUNGE`) or
    /// a flag change (`FETCH`).
    Change,
}

/// The account of the connection.
pub trait Account {
    /// The address for `AUTHENTICATE`.
    fn user(&self) -> &str;
    /// True when the sign-in has the scope of IMAP.
    fn permitted(&self) -> Result<bool>;
    fn token(&self) -> Result<String>;
    /// A new access token after Gmail refused `refused`.
    fn renew(&self, refused: &str) -> Result<String>;
}

/// Why a connection ended. The texts are fixed, so a log line has no server text.
#[derive(Debug, PartialEq)]
enum End {
    Stopped,
    Refused,
    Woke,
    Lost(&'static str),
}

#[derive(Debug, PartialEq)]
enum Status {
    Ok,
    No,
    Bad,
}

#[derive(Debug, PartialEq)]
enum Answer {
    /// A continuation request (`+`).
    Continue,
    Tagged(Status),
}

/// The time from `from` to `to` on the wall clock. Zero when the clock went back.
fn since(from: SystemTime, to: SystemTime) -> Duration {
    to.duration_since(from).unwrap_or_default()
}

fn word(line: &[u8], index: usize) -> Option<&[u8]> {
    line.split(|byte| *byte == b' ').nth(index)
}

/// The status of the tagged answer to `tag`, or `None` for another line.
fn status(line: &[u8], tag: &str) -> Option<Status> {
    if word(line, 0)? != tag.as_bytes() {
        return None;
    }
    let status = word(line, 1)?;
    Some(if status.eq_ignore_ascii_case(b"OK") {
        Status::Ok
    } else if status.eq_ignore_ascii_case(b"NO") {
        Status::No
    } else {
        Status::Bad
    })
}

/// `* <n> EXISTS`, `* <n> EXPUNGE` or `* <n> FETCH ...`.
fn change(line: &[u8]) -> bool {
    let number = word(line, 1).is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit));
    word(line, 0) == Some(b"*")
        && number
        && word(line, 2).is_some_and(|kind| {
            [&b"EXISTS"[..], b"EXPUNGE", b"FETCH"]
                .iter()
                .any(|known| kind.eq_ignore_ascii_case(known))
        })
}

fn bye(line: &[u8]) -> bool {
    word(line, 0) == Some(b"*") && word(line, 1).is_some_and(|w| w.eq_ignore_ascii_case(b"BYE"))
}

/// A literal at the end of a line, `{12}` or `{12+}`: the position of `{` and the size.
fn literal(line: &[u8]) -> Option<(usize, usize)> {
    let open = line.strip_suffix(b"}")?;
    let open = open.strip_suffix(b"+").unwrap_or(open);
    let start = open.iter().rposition(|byte| *byte == b'{')?;
    let digits = &open[start + 1..];
    if digits.is_empty() || digits.len() > 9 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some((start, std::str::from_utf8(digits).ok()?.parse().ok()?))
}

/// One IMAP connection over a stream with a read timeout.
struct Conn<S, C> {
    stream: S,
    clock: C,
    /// Bytes from the server that are not read yet.
    buf: Vec<u8>,
    /// The line so far. A literal splits a line into parts.
    line: Vec<u8>,
    /// Bytes of a literal that are still to skip.
    skip: usize,
    tag: u32,
}

impl<S: Read + Write, C: Fn() -> SystemTime> Conn<S, C> {
    fn new(stream: S, clock: C) -> Self {
        Self {
            stream,
            clock,
            buf: Vec::new(),
            line: Vec::new(),
            skip: 0,
            tag: 0,
        }
    }

    /// The next line without its CRLF and without the bytes of its literals. `None`
    /// when one read of the socket gave no complete line, for example after a read
    /// timeout. Thus a slow server cannot stop the checks of the clock and of the
    /// stop flag.
    fn read_line(&mut self) -> Result<Option<Vec<u8>>, End> {
        let mut read = false;
        loop {
            if self.skip > 0 {
                let skipped = self.skip.min(self.buf.len());
                self.buf.drain(..skipped);
                self.skip -= skipped;
            }
            if self.skip == 0
                && let Some(at) = self.buf.windows(2).position(|pair| pair == b"\r\n")
            {
                self.line.extend(self.buf.drain(..at));
                self.buf.drain(..2);
                if self.line.len() > MAX_LINE {
                    return Err(End::Lost("line"));
                }
                // The line goes on after the bytes of the literal.
                match literal(&self.line) {
                    Some((_, size)) if size > MAX_LITERAL => return Err(End::Lost("literal")),
                    Some((start, size)) => {
                        self.line.truncate(start);
                        self.skip = size;
                    }
                    None => return Ok(Some(std::mem::take(&mut self.line))),
                }
                continue;
            }
            if self.skip == 0 && self.line.len() + self.buf.len() > MAX_LINE {
                return Err(End::Lost("line"));
            }
            if read {
                return Ok(None);
            }
            read = true;
            let mut chunk = [0; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(End::Lost("closed")),
                Ok(read) => self.buf.extend_from_slice(&chunk[..read]),
                Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Ok(None);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Err(End::Lost("network")),
            }
        }
    }

    fn send(&mut self, text: &str) -> Result<(), End> {
        self.stream
            .write_all(text.as_bytes())
            .and_then(|()| self.stream.flush())
            .map_err(|_| End::Lost("network"))
    }

    /// Send a command with a new tag. The tag is the result.
    fn command(&mut self, command: &str) -> Result<String, End> {
        self.tag += 1;
        let tag = format!("f{}", self.tag);
        self.send(&format!("{tag} {command}\r\n"))?;
        Ok(tag)
    }

    /// Read until the tagged answer to `tag` or a continuation request. Each change
    /// before it adds one to `changes`. Other lines do not extend the time limit.
    fn answer(&mut self, tag: &str, changes: &mut u32) -> Result<Answer, End> {
        let start = (self.clock)();
        loop {
            if let Some(line) = self.read_line()? {
                if line.starts_with(b"+") {
                    return Ok(Answer::Continue);
                }
                if let Some(status) = status(&line, tag) {
                    return Ok(Answer::Tagged(status));
                }
                if bye(&line) {
                    return Err(End::Lost("bye"));
                }
                if change(&line) {
                    *changes += 1;
                }
            }
            if since(start, (self.clock)()) >= ANSWER {
                return Err(End::Lost("timeout"));
            }
        }
    }

    fn greeting(&mut self) -> Result<(), End> {
        let start = (self.clock)();
        loop {
            match self.read_line()? {
                None if since(start, (self.clock)()) >= ANSWER => return Err(End::Lost("timeout")),
                None => {}
                Some(line) if word(&line, 0) == Some(b"*") && word(&line, 1).is_some_and(|w| w.eq_ignore_ascii_case(b"OK")) => {
                    return Ok(());
                }
                Some(_) => return Err(End::Lost("greeting")),
            }
        }
    }

    /// `AUTHENTICATE XOAUTH2` with the initial response (SASL-IR). False when Gmail
    /// refused the token. After a refusal, Gmail sends an error as a continuation
    /// request, and the client must send an empty line.
    fn authenticate(&mut self, user: &str, token: &str) -> Result<bool, End> {
        let response = STANDARD.encode(format!("user={user}\x01auth=Bearer {token}\x01\x01"));
        let tag = self.command(&format!("AUTHENTICATE XOAUTH2 {response}"))?;
        let mut challenged = false;
        let mut ignored = 0;
        loop {
            match self.answer(&tag, &mut ignored)? {
                Answer::Continue if challenged => return Err(End::Lost("protocol")),
                Answer::Continue => {
                    challenged = true;
                    self.send("\r\n")?;
                }
                Answer::Tagged(Status::Ok) => return Ok(true),
                Answer::Tagged(Status::No) => return Ok(false),
                Answer::Tagged(Status::Bad) => return Err(End::Lost("auth")),
            }
        }
    }

    /// The tagged OK for `tag`. A continuation request or another status ends the
    /// connection with `reason`.
    fn expect_ok(&mut self, tag: &str, reason: &'static str, changes: &mut u32) -> Result<(), End> {
        match self.answer(tag, changes)? {
            Answer::Tagged(Status::Ok) => Ok(()),
            _ => Err(End::Lost(reason)),
        }
    }

    /// The session after the connect: greeting, sign-in, EXAMINE and IDLE rounds until
    /// a stop or an error. `on` gets the time when IDLE started.
    fn session(
        &mut self,
        account: &impl Account,
        stop: &AtomicBool,
        on: &mut Option<SystemTime>,
        events: &mut impl FnMut(Event),
    ) -> End {
        match self.run_session(account, stop, on, events) {
            Ok(()) => End::Stopped,
            Err(end) => end,
        }
    }

    fn run_session(
        &mut self,
        account: &impl Account,
        stop: &AtomicBool,
        on: &mut Option<SystemTime>,
        events: &mut impl FnMut(Event),
    ) -> Result<(), End> {
        self.greeting()?;
        let token = account.token().map_err(|_| End::Lost("token"))?;
        if !self.authenticate(account.user(), &token)? {
            // The token can be expired. A new one gets one more try.
            let token = account.renew(&token).map_err(|_| End::Lost("token"))?;
            if !self.authenticate(account.user(), &token)? {
                return Err(End::Refused);
            }
        }
        let tag = self.command("EXAMINE INBOX")?;
        // The counts of EXAMINE are the state of the inbox, not changes.
        self.expect_ok(&tag, "examine", &mut 0)?;
        *on = Some((self.clock)());
        events(Event::State(State::On));
        eprintln!("fax: imap connected mailbox=inbox");
        loop {
            let tag = self.command("IDLE")?;
            let mut changes = 0;
            if self.answer(&tag, &mut changes)? != Answer::Continue {
                return Err(End::Lost("idle"));
            }
            let deadline = (self.clock)() + RENEW;
            let mut last = (self.clock)();
            let stopped = loop {
                if let Some(line) = self.read_line()? {
                    if bye(&line) {
                        return Err(End::Lost("bye"));
                    }
                    if change(&line) {
                        changes += 1;
                    }
                }
                if changes > 0 {
                    events(Event::Change);
                    changes = 0;
                }
                let now = (self.clock)();
                if since(last, now) > WOKE {
                    return Err(End::Woke);
                }
                last = now;
                if stop.load(Ordering::Relaxed) {
                    break true;
                }
                if now >= deadline {
                    break false;
                }
            };
            self.send("DONE\r\n")?;
            self.expect_ok(&tag, "done", &mut changes)?;
            if changes > 0 {
                events(Event::Change);
            }
            if stopped {
                let tag = self.command("LOGOUT")?;
                // The connection ends anyway.
                let _ = self.answer(&tag, &mut 0);
                return Ok(());
            }
        }
    }
}

/// The wait before the next connect after `failures` failures in a row (1 or more):
/// 2 s, 4 s, 8 s and so on, up to 5 minutes.
fn backoff(failures: u32) -> Duration {
    let seconds = 2u64.saturating_pow(failures.clamp(1, 20));
    Duration::from_secs(seconds).min(MAX_BACKOFF)
}

/// Keep the connection until `stop`. A lost connection connects again after a
/// backoff. A sign-in without the scope, or a refused sign-in, ends the loop: then
/// the app goes on with the check each minute.
pub fn run<S: Read + Write>(
    account: &impl Account,
    mut connect: impl FnMut() -> io::Result<S>,
    stop: &AtomicBool,
    clock: impl Fn() -> SystemTime + Copy,
    mut sleep: impl FnMut(Duration),
    mut events: impl FnMut(Event),
) {
    let mut failures = 0u32;
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let mut on = None;
        let end = match account.permitted() {
            Ok(false) => {
                eprintln!("fax: imap off reason=scope");
                events(Event::State(State::SignInAgain));
                return;
            }
            Err(_) => End::Lost("token"),
            Ok(true) => match connect() {
                Err(_) => End::Lost("connect"),
                Ok(stream) => Conn::new(stream, clock).session(account, stop, &mut on, &mut events),
            },
        };
        let uptime = on.map(|on| since(on, clock()));
        if uptime.is_some_and(|uptime| uptime >= HEALTHY) {
            failures = 0;
        }
        let uptime = uptime.map_or("none".into(), |uptime| format!("{}s", uptime.as_secs()));
        let reason = match end {
            End::Stopped => {
                eprintln!("fax: imap disconnected reason=stopped uptime={uptime}");
                return;
            }
            End::Refused => {
                eprintln!("fax: imap off reason=refused");
                events(Event::State(State::Refused));
                return;
            }
            End::Woke => {
                eprintln!("fax: imap disconnected reason=wake uptime={uptime} next=0s");
                failures = 0;
                events(Event::State(State::Connecting));
                continue;
            }
            End::Lost(reason) => reason,
        };
        failures += 1;
        let wait = backoff(failures);
        eprintln!(
            "fax: imap disconnected reason={reason} uptime={uptime} failures={failures} next={}s",
            wait.as_secs()
        );
        events(Event::State(State::Connecting));
        let mut left = wait;
        while !left.is_zero() && !stop.load(Ordering::Relaxed) {
            let step = left.min(Duration::from_secs(1));
            let before = clock();
            sleep(step);
            // The Mac slept during the wait. The network can be different now, so
            // Fax connects again at once.
            if since(before, clock()) > WOKE {
                failures = 0;
                break;
            }
            left -= step;
        }
    }
}

pub type Tls = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

/// The TLS connection to Gmail. The trust roots are those of the Gmail API requests
/// (`ureq` with `webpki-roots`). A test build and a capture open no connection.
pub fn connect() -> io::Result<Tls> {
    if cfg!(test) || focus_guard::in_capture() {
        return Err(io::Error::other("A test build and a capture open no connection"));
    }
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, rustls::Error>> = OnceLock::new();
    let config = CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
            Ok(Arc::new(config))
        })
        .clone()
        .map_err(io::Error::other)?;
    // Try each address, because an IPv6 address can be first on a network without
    // IPv6.
    let mut tcp = Err(io::Error::other("No address"));
    for address in (HOST, PORT).to_socket_addrs()? {
        tcp = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT);
        if tcp.is_ok() {
            break;
        }
    }
    let tcp = tcp?;
    tcp.set_read_timeout(Some(STEP))?;
    tcp.set_write_timeout(Some(ANSWER))?;
    let name = rustls::pki_types::ServerName::try_from(HOST).map_err(io::Error::other)?;
    let tls = rustls::ClientConnection::new(config, name).map_err(io::Error::other)?;
    Ok(rustls::StreamOwned::new(tls, tcp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    /// One step of a scripted server.
    enum Step {
        /// Bytes from the server.
        Data(&'static [u8]),
        /// A read timeout. The clock goes on by this time.
        Timeout(Duration),
        /// Bytes from the server after this time.
        Late(Duration, &'static [u8]),
    }
    use Step::{Data, Late, Timeout};

    thread_local! {
        static NOW: Cell<SystemTime> = Cell::new(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000));
        /// The Mac sleeps for this time during the next wait of the client.
        static NAP: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }

    fn now() -> SystemTime {
        NOW.with(Cell::get)
    }

    fn advance(time: Duration) {
        NOW.with(|now| now.set(now.get() + time));
    }

    /// A fake server: it gives its steps in order and keeps what the client sent. At
    /// the end of the script, the connection closes.
    struct Script {
        steps: VecDeque<Step>,
        sent: Rc<RefCell<Vec<u8>>>,
    }

    impl Read for Script {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.steps.pop_front() {
                None => Ok(0),
                Some(Timeout(time)) => {
                    advance(time);
                    Err(ErrorKind::WouldBlock.into())
                }
                Some(Late(time, bytes)) => {
                    advance(time);
                    self.steps.push_front(Data(bytes));
                    self.read(buf)
                }
                Some(Data(bytes)) => {
                    let read = bytes.len().min(buf.len());
                    buf[..read].copy_from_slice(&bytes[..read]);
                    if read < bytes.len() {
                        self.steps.push_front(Data(&bytes[read..]));
                    }
                    Ok(read)
                }
            }
        }
    }

    impl Write for Script {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.sent.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Fake {
        permitted: bool,
        /// The tokens that `token` and `renew` give, in order.
        tokens: RefCell<VecDeque<&'static str>>,
        renewed: Cell<u32>,
    }

    fn account(tokens: &[&'static str]) -> Fake {
        Fake {
            permitted: true,
            tokens: RefCell::new(tokens.iter().copied().collect()),
            renewed: Cell::new(0),
        }
    }

    impl Account for Fake {
        fn user(&self) -> &str {
            "ada@example.com"
        }
        fn permitted(&self) -> Result<bool> {
            Ok(self.permitted)
        }
        fn token(&self) -> Result<String> {
            Ok(self.tokens.borrow()[0].to_string())
        }
        fn renew(&self, _: &str) -> Result<String> {
            self.renewed.set(self.renewed.get() + 1);
            self.tokens.borrow_mut().pop_front();
            Ok(self.tokens.borrow()[0].to_string())
        }
    }

    const GREETING: &[u8] = b"* OK Gimap ready for requests from 192.0.2.1 x1mb\r\n";
    const AUTH_OK: &[u8] = b"* CAPABILITY IMAP4rev1 IDLE\r\nf1 OK ada@example.com authenticated (Success)\r\n";
    const EXAMINE_OK: &[u8] =
        b"* FLAGS (\\Seen)\r\n* 12 EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 3] UIDs valid.\r\nf2 OK [READ-ONLY] INBOX selected. (Success)\r\n";
    /// The challenge of Gmail after a refused token: base64 of
    /// `{"status":"401","schemes":"bearer","scope":"https://mail.google.com/"}`.
    const CHALLENGE: &[u8] =
        b"+ eyJzdGF0dXMiOiI0MDEiLCJzY2hlbWVzIjoiYmVhcmVyIiwic2NvcGUiOiJodHRwczovL21haWwuZ29vZ2xlLmNvbS8ifQ==\r\n";

    /// The result of `run` over the scripts, one script for each connect.
    struct Outcome {
        events: Vec<Event>,
        sent: Vec<String>,
        sleeps: Vec<Duration>,
        connects: usize,
    }

    fn play(account: &Fake, scripts: Vec<Vec<Step>>, stop_after_changes: Option<usize>) -> Outcome {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut scripts: VecDeque<_> = scripts.into();
        let connects = Cell::new(0);
        let stop = AtomicBool::new(false);
        let mut events = Vec::new();
        let mut sleeps = Vec::new();
        run(
            account,
            || {
                connects.set(connects.get() + 1);
                match scripts.pop_front() {
                    Some(steps) => Ok(Script {
                        steps: steps.into(),
                        sent: sent.clone(),
                    }),
                    None => {
                        // The end of the test.
                        stop.store(true, Ordering::Relaxed);
                        Err(io::Error::other("no network"))
                    }
                }
            },
            &stop,
            now,
            |time| {
                sleeps.push(time);
                advance(time + NAP.take());
            },
            |event| {
                events.push(event);
                let changes = events.iter().filter(|e| **e == Event::Change).count();
                if stop_after_changes.is_some_and(|limit| changes >= limit) {
                    stop.store(true, Ordering::Relaxed);
                }
            },
        );
        let sent = String::from_utf8(sent.take()).unwrap();
        Outcome {
            events,
            sent: sent.lines().map(str::to_string).collect(),
            sleeps,
            connects: connects.get(),
        }
    }

    fn auth_line(token: &str) -> String {
        let response = STANDARD.encode(format!("user=ada@example.com\x01auth=Bearer {token}\x01\x01"));
        format!("f1 AUTHENTICATE XOAUTH2 {response}")
    }

    const ON: Event = Event::State(State::On);
    const CONNECTING: Event = Event::State(State::Connecting);

    #[test]
    fn the_happy_path_signals_a_new_message_and_logs_out_at_the_stop() {
        let account = account(&["token-1"]);
        let outcome = play(
            &account,
            vec![vec![
                Data(GREETING),
                Data(AUTH_OK),
                Data(EXAMINE_OK),
                Data(b"+ idling\r\n"),
                Timeout(STEP),
                Data(b"* 13 EXISTS\r\n"),
                Data(b"f3 OK IDLE terminated (Success)\r\n"),
                Data(b"* BYE LOGOUT Requested\r\nf4 OK 73 good day (Success)\r\n"),
            ]],
            Some(1),
        );
        assert_eq!(outcome.events, [ON, Event::Change]);
        assert_eq!(
            outcome.sent,
            [auth_line("token-1"), "f2 EXAMINE INBOX".into(), "f3 IDLE".into(), "DONE".into(), "f4 LOGOUT".into()]
        );
        assert!(outcome.sleeps.is_empty());
        assert_eq!(outcome.connects, 1);
    }

    #[test]
    fn a_refused_token_gets_one_new_token_then_the_connection_stays_off() {
        let account = account(&["old", "new"]);
        let outcome = play(
            &account,
            vec![vec![
                Data(GREETING),
                Data(CHALLENGE),
                Data(b"f1 NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)\r\n"),
                Data(CHALLENGE),
                Data(b"f2 NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)\r\n"),
            ]],
            None,
        );
        assert_eq!(outcome.events, [Event::State(State::Refused)]);
        assert_eq!(account.renewed.get(), 1);
        let second = auth_line("new").replace("f1 ", "f2 ");
        // After each challenge, the client sends an empty line.
        assert_eq!(outcome.sent, [auth_line("old"), String::new(), second, String::new()]);
        assert_eq!(outcome.connects, 1, "no new connection after a refusal");
    }

    #[test]
    fn an_expired_token_works_after_one_renewal() {
        let account = account(&["expired", "fresh"]);
        let outcome = play(
            &account,
            vec![vec![
                Data(GREETING),
                Data(CHALLENGE),
                Data(b"f1 NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)\r\n"),
                Data(b"f2 OK authenticated\r\n"),
                Data(b"f3 OK [READ-ONLY] INBOX selected.\r\n"),
                Data(b"+ idling\r\n"),
                Data(b"* 4 EXPUNGE\r\n"),
                Data(b"f4 OK IDLE terminated\r\n"),
                Data(b"f5 OK\r\n"),
            ]],
            Some(1),
        );
        assert_eq!(outcome.events, [ON, Event::Change]);
        assert_eq!(outcome.sent[2], auth_line("fresh").replace("f1 ", "f2 "));
    }

    #[test]
    fn imap_off_for_the_account_stays_off_without_a_dialog_state() {
        // An administrator turned IMAP off: Gmail refuses the sign-in without a challenge.
        let account = account(&["token", "token-2"]);
        let outcome = play(
            &account,
            vec![vec![
                Data(GREETING),
                Data(b"f1 NO [ALERT] IMAP access is disabled for your domain. (Failure)\r\n"),
                Data(b"f2 NO [ALERT] IMAP access is disabled for your domain. (Failure)\r\n"),
            ]],
            None,
        );
        assert_eq!(outcome.events, [Event::State(State::Refused)]);
        assert_eq!(outcome.connects, 1);
    }

    #[test]
    fn a_sign_in_without_the_scope_does_not_connect() {
        let mut account = account(&["token"]);
        account.permitted = false;
        let outcome = play(&account, vec![vec![Data(GREETING)]], None);
        assert_eq!(outcome.events, [Event::State(State::SignInAgain)]);
        assert_eq!(outcome.connects, 0);
    }

    #[test]
    fn a_split_line_is_one_change() {
        let account = account(&["token"]);
        let outcome = play(
            &account,
            vec![vec![
                Data(GREETING),
                Data(b"f1 OK\r\n"),
                Data(b"f2 OK\r\n"),
                Data(b"+ idl"),
                Data(b"ing\r"),
                Data(b"\n* 7 EXI"),
                Timeout(STEP),
                Data(b"STS\r\n"),
                Data(b"f3 OK\r\nf4 OK\r\n"),
            ]],
            Some(1),
        );
        assert_eq!(outcome.events, [ON, Event::Change]);
        assert_eq!(outcome.sent.last().map(String::as_str), Some("f4 LOGOUT"));
    }

    #[test]
    fn an_oversized_line_ends_the_connection_and_connects_again_after_a_backoff() {
        static LONG: [u8; MAX_LINE + 10] = [b'a'; MAX_LINE + 10];
        let account = account(&["token"]);
        let outcome = play(
            &account,
            vec![
                vec![Data(GREETING), Data(b"f1 OK\r\n"), Data(b"f2 OK\r\n"), Data(b"+ idling\r\n"), Data(&LONG)],
                vec![Data(&LONG), Data(b"\r\n")],
            ],
            None,
        );
        assert_eq!(outcome.events, [ON, CONNECTING, CONNECTING, CONNECTING]);
        // 2 s after the first failure, 4 s after the second, in steps of 1 s.
        let total: Vec<u64> = outcome.sleeps.iter().map(Duration::as_secs).collect();
        // The third connect ends the test, so its wait does not run.
        assert_eq!(total.iter().sum::<u64>(), 2 + 4);
        assert_eq!(outcome.connects, 3);
    }

    #[test]
    fn idle_starts_again_before_the_limit() {
        let account = account(&["token"]);
        let mut steps = vec![Data(GREETING), Data(b"f1 OK\r\n"), Data(b"f2 OK\r\n"), Data(b"+ idling\r\n")];
        // 10 minutes of silence in steps of 30 s.
        for _ in 0..(RENEW.as_secs() / STEP.as_secs()) {
            steps.push(Timeout(STEP));
        }
        steps.extend([
            Data(b"f3 OK IDLE terminated\r\n"),
            Data(b"+ idling\r\n"),
            Data(b"* 2 FETCH (FLAGS (\\Seen))\r\n"),
            Data(b"f4 OK\r\nf5 OK\r\n"),
        ]);
        let outcome = play(&account, vec![steps], Some(1));
        assert_eq!(outcome.events, [ON, Event::Change]);
        assert_eq!(outcome.sent[1..], ["f2 EXAMINE INBOX", "f3 IDLE", "DONE", "f4 IDLE", "DONE", "f5 LOGOUT"]);
    }

    #[test]
    fn a_wake_from_sleep_connects_again_at_once() {
        let account = account(&["token"]);
        let session = || {
            vec![Data(GREETING), Data(b"f1 OK\r\n"), Data(b"f2 OK\r\n"), Data(b"+ idling\r\n")]
        };
        let mut first = session();
        // The Mac slept for two hours: the wall clock jumps.
        first.push(Timeout(Duration::from_secs(7_200)));
        let mut second = session();
        second.extend([Data(b"* 13 EXISTS\r\n"), Data(b"f3 OK\r\nf4 OK\r\n")]);
        let outcome = play(&account, vec![first, second], Some(1));
        assert_eq!(outcome.events, [ON, CONNECTING, ON, Event::Change]);
        assert!(outcome.sleeps.is_empty(), "no backoff after a wake");
    }

    #[test]
    fn a_lost_connection_after_a_healthy_hour_connects_again_with_a_new_token() {
        // Gmail ends the session when its access token expires.
        let account = account(&["token-1", "token-2"]);
        let mut first = vec![Data(GREETING), Data(b"f1 OK\r\n"), Data(b"f2 OK\r\n"), Data(b"+ idling\r\n")];
        for _ in 0..4 {
            first.push(Timeout(STEP));
        }
        first.push(Data(b"* BYE Session expired, please login again.\r\n"));
        let second = vec![
            Data(GREETING),
            Data(CHALLENGE),
            Data(b"f1 NO\r\n"),
            Data(b"f2 OK\r\n"),
            Data(b"f3 OK\r\n"),
            Data(b"+ idling\r\n"),
            Data(b"* 13 EXISTS\r\n"),
            Data(b"f4 OK\r\nf5 OK\r\n"),
        ];
        let outcome = play(&account, vec![first, second], Some(1));
        assert_eq!(outcome.events, [ON, CONNECTING, ON, Event::Change]);
        // Two minutes with the state On reset the failures, so the wait is 2 s.
        assert_eq!(outcome.sleeps.iter().map(Duration::as_secs).sum::<u64>(), 2);
        assert_eq!(account.renewed.get(), 1);
    }

    #[test]
    fn a_literal_is_skipped_and_bad_input_does_not_panic() {
        let account = account(&["token"]);
        let outcome = play(
            &account,
            vec![vec![
                Data(GREETING),
                Data(b"f1 OK\r\n"),
                Data(b"* LIST () \"/\" {5}\r\nab\r\nc\r\nf2 OK\r\n"),
                Data(b"+ idling\r\n"),
                Data(b"*\r\n* x EXISTS\r\n* 5\r\n\xff\xfe\r\n* 1 RECENT\r\n{999999999}\r\n"),
            ]],
            None,
        );
        // The bad lines are no change. The huge literal ends the connection.
        assert_eq!(outcome.events[..2], [ON, CONNECTING]);
        assert!(!outcome.events.contains(&Event::Change));
    }

    #[test]
    fn a_bad_greeting_and_a_silent_server_end_the_connection() {
        let account = account(&["token"]);
        let mut silent = vec![Data(GREETING), Data(b"f1 OK\r\n")];
        for _ in 0..2 {
            silent.push(Timeout(STEP));
        }
        let outcome = play(&account, vec![vec![Data(b"* BYE go away\r\n")], silent], None);
        assert_eq!(outcome.events, [CONNECTING, CONNECTING, CONNECTING]);
    }

    #[test]
    fn a_slow_line_does_not_stop_the_renewal_of_idle() {
        let account = account(&["token"]);
        let mut steps = vec![Data(GREETING), Data(b"f1 OK\r\n"), Data(b"f2 OK\r\n"), Data(b"+ idling\r\n")];
        // One byte each 30 s, without the end of the line, for more than 10 minutes.
        for _ in 0..25 {
            steps.push(Late(STEP, b"x"));
        }
        let outcome = play(&account, vec![steps], None);
        assert_eq!(outcome.sent[2..4], ["f3 IDLE", "DONE"]);
        assert_eq!(outcome.events[..2], [ON, CONNECTING]);
    }

    #[test]
    fn other_lines_do_not_extend_the_time_for_an_answer() {
        let account = account(&["token"]);
        let mut steps = vec![Data(GREETING), Data(b"f1 OK\r\n")];
        // Untagged lines for 35 s, then the answer to EXAMINE.
        for _ in 0..7 {
            steps.push(Late(Duration::from_secs(5), b"* OK still here\r\n"));
        }
        steps.extend([Data(b"f2 OK\r\n"), Data(b"+ idling\r\n")]);
        let outcome = play(&account, vec![steps], None);
        assert!(!outcome.events.contains(&ON), "{:?}", outcome.events);
        assert!(!outcome.sent.contains(&"f3 IDLE".to_string()));
    }

    #[test]
    fn a_wake_during_the_wait_connects_again_at_once() {
        let account = account(&["token"]);
        let bad = || vec![Data(b"* BYE go away\r\n")];
        NAP.set(Duration::from_secs(7_200));
        let outcome = play(&account, vec![bad(), bad()], None);
        // The first wait (2 s) ends after the sleep of the Mac. The failures start
        // again, so the next wait is 2 s, not 4 s.
        assert_eq!(outcome.sleeps.iter().map(Duration::as_secs).sum::<u64>(), 1 + 2);
        assert_eq!(outcome.connects, 3);
    }

    #[test]
    fn the_backoff_doubles_up_to_five_minutes() {
        let waits: Vec<u64> = (1..=10).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(waits, [2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
        assert_eq!(backoff(u32::MAX), MAX_BACKOFF);
    }

    #[test]
    fn the_parser_reads_only_the_answers_of_this_flow() {
        assert!(change(b"* 3 EXISTS"));
        assert!(change(b"* 3 expunge"));
        assert!(change(b"* 3 FETCH (FLAGS (\\Seen))"));
        assert!(!change(b"* 0 RECENT"));
        assert!(!change(b"* OK Still here"));
        assert!(!change(b"*  EXISTS"));
        assert_eq!(status(b"f2 OK done", "f2"), Some(Status::Ok));
        assert_eq!(status(b"f2 no", "f2"), Some(Status::No));
        assert_eq!(status(b"f21 OK", "f2"), None);
        assert_eq!(literal(b"* LIST () \"/\" {12}"), Some((14, 12)));
        assert_eq!(literal(b"x {3+}"), Some((2, 3)));
        assert_eq!(literal(b"x {}"), None);
        assert_eq!(literal(b"x {99999999999}"), None);
        assert!(bye(b"* BYE"));
    }

    #[test]
    fn a_test_build_opens_no_connection() {
        assert!(connect().is_err());
    }
}
