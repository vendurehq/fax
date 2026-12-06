//! The local mail store in the app. A thread without bodies in memory opens with the
//! bodies of the store. After a sync, a caching run loads the bodies of the threads of
//! the view that the store does not have, newest first, as background work. The
//! settings show the size of the store and clear it. See `crate::mail_store`.
//!
//! The store also keeps the list of each view with the headers of its threads. At the
//! start, the inbox of the account that signed in last shows from them at once, before
//! `users.getProfile` gives the address. When the address is another one, that list
//! goes and the normal start runs.
//!
//! A fetch takes a ticket (`Fax::ticket`) before it begins, and its data goes into the
//! store only when the ticket is still valid. Clear, the end of the session and a
//! confirmed move to Trash or Spam make the older tickets invalid, so that a late
//! answer cannot put old data back.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use gpui_kit::*;

use super::{Fax, ThreadMeta, actions, icon};
use crate::gmail::{self, BATCH_THREADS, Fetched, Gmail, Op, SPAM, Source, Thread, TRASH};
use crate::mail_store::{self, MailStore, thrown_away};
use crate::net::Tally;
use crate::theme::{self, Palette};

pub(super) struct LocalMail {
    pub(super) store: MailStore,
    /// The id of the caching run. A new run, a view change and the end of the session
    /// change it, and the run that has an older id stops.
    run: Arc<AtomicU64>,
    /// Counts the events that make older tickets invalid.
    tick: u64,
    /// The tick of the last clear or session end. An older ticket writes nothing.
    cleared: u64,
    /// The tick at which a thread went to Trash or Spam. An older ticket does not
    /// write it again.
    gone: HashMap<String, u64>,
    /// The account of the stored list that shows before `users.getProfile` gives the
    /// address of the session.
    pub(super) shown: Option<String>,
    /// The tick at the start of the session.
    session: u64,
}

impl Default for LocalMail {
    fn default() -> Self {
        Self {
            store: MailStore::memory(),
            run: Arc::default(),
            tick: 0,
            cleared: 0,
            gone: HashMap::new(),
            shown: None,
            session: 0,
        }
    }
}

impl LocalMail {
    /// A fetch with `ticket` can write the thread `id`.
    fn valid(&self, ticket: u64, id: &str) -> bool {
        ticket >= self.cleared && self.gone.get(id).is_none_or(|&at| ticket >= at)
    }

    /// Make the tickets before now invalid.
    fn clear(&mut self) {
        self.tick += 1;
        self.cleared = self.tick;
        self.gone.clear();
        self.shown = None;
        self.run.fetch_add(1, Ordering::Relaxed);
    }
}

/// The name of the stored list of `source`: the label id, or `ALL`. The store keeps no
/// list of a search, of Trash and of Spam.
pub(super) fn view_key(source: &Source) -> Option<String> {
    match source {
        Source::Label(id) if id == TRASH || id == SPAM => None,
        Source::Label(id) => Some(id.clone()),
        Source::All => Some("ALL".into()),
        Source::Search(_) => None,
    }
}

/// Gmail history ids are decimal numbers. A newer change has a larger id.
fn history(id: &str) -> Option<u64> {
    id.parse().ok()
}

/// The requests move the thread to Trash or to Spam.
pub(super) fn throws_away(ops: &[Op]) -> bool {
    ops.iter().any(|op| match op {
        Op::Trash => true,
        Op::Labels { add, .. } => add.iter().any(|label| label == SPAM),
        _ => false,
    })
}

impl Fax {
    /// Open the store of the user at the sign-in, and evict at the start.
    pub(super) fn open_local_mail(&mut self, cx: &mut Context<Self>) {
        self.local.clear();
        self.local.session = self.local.tick;
        self.local.store = MailStore::open();
        self.evict_if_due(cx);
    }

    /// At the start, show the stored list of the open view of the account that signed in
    /// last. `account_known` checks the account when Gmail gives the address.
    pub(super) fn show_stored(&mut self, cx: &mut Context<Self>) {
        if let Some(account) = self.local.store.last_account() {
            self.show_from_disk(&account, cx);
            self.local.shown = Some(account);
        }
    }

    /// Show the stored list of the open view of `account`, with the threads that the
    /// session or the store has and that are still in the view. Each of them loads its
    /// bodies on demand.
    pub(super) fn show_from_disk(&mut self, account: &str, cx: &mut Context<Self>) {
        let (listed, base) = view_key(&self.loaded)
            .and_then(|view| self.local.store.list(account, &view))
            .unwrap_or_default();
        let mut heads: HashMap<String, (Thread, String)> = self
            .local
            .store
            .heads(account, &listed)
            .into_iter()
            .map(|(thread, history_id)| (thread.id.clone(), (thread, history_id)))
            .collect();
        let mut threads = Vec::new();
        let mut out = std::collections::HashSet::new();
        for r in &listed {
            let (thread, meta) = match self.store.remove(&r.id) {
                Some(stored) => (stored.thread, stored.meta),
                None => match heads.remove(&r.id) {
                    Some((thread, history_id)) => (thread, ThreadMeta { history_id, bodies: false }),
                    None => continue,
                },
            };
            if actions::in_view(&thread, &self.loaded) {
                self.meta.insert(r.id.clone(), meta);
                threads.push(thread);
            } else {
                out.insert(r.id.clone());
                self.stow(thread, Some(meta));
            }
        }
        // A row without data loads when it comes near. The list stays complete, so that a
        // history sync can start at its base.
        self.listed = listed.into_iter().filter(|r| !out.contains(&r.id)).collect();
        self.history.base = (!base.is_empty()).then_some(base);
        self.epoch += 1;
        self.set_threads(threads, cx);
    }

    /// Gmail gave the address of the session. When the stored list of another account
    /// shows, it goes and the normal start runs. Else the headers of the threads that the
    /// view loaded before go into the store.
    pub(super) fn account_known(&mut self, cx: &mut Context<Self>) {
        if let Some(shown) = self.local.shown.take()
            && shown != self.me
        {
            self.listed.clear();
            self.threads.clear();
            self.meta.clear();
            self.store.clear();
            self.lists.clear();
            self.selected = None;
            self.next_page = None;
            self.history.base = None;
            self.reset_list();
            self.epoch += 1;
            self.set_threads(Vec::new(), cx);
            return self.sync(cx);
        }
        let threads: Vec<(&Thread, &str)> = self
            .threads
            .iter()
            .filter_map(|t| Some((t, self.meta.get(&t.id)?.history_id.as_str())))
            .filter(|(t, _)| !thrown_away(t) && self.local.valid(self.local.session, &t.id))
            .collect();
        if !threads.is_empty() {
            self.local.store.put_heads(&self.me, &threads);
        }
    }

    /// Keep the list of the open view after a sync whose last piece took `ticket`. Only
    /// a list of the account of the session goes in, and not after a clear.
    pub(super) fn save_list(&mut self, ticket: u64) {
        if self.me.is_empty() || self.local.shown.is_some() || ticket < self.local.cleared {
            return;
        }
        let Some(view) = view_key(&self.loaded) else {
            return;
        };
        let listed = &self.listed[..self.listed.len().min(gmail::MAX_RESULTS)];
        let base = self.history.base.as_deref().unwrap_or_default();
        self.local.store.put_list(&self.me, &view, listed, base);
    }

    /// Evict on a background thread, at the start and then at most once a day.
    fn evict_if_due(&mut self, cx: &mut Context<Self>) {
        if let Some(eviction) = self.local.store.eviction(mail_store::now()) {
            cx.background_executor().spawn(async move { eviction.run() }).detach();
        }
    }

    /// End the session: the caching run stops, and no answer of the session writes. With
    /// `delete`, the file goes.
    pub(super) fn end_local_mail(&mut self, delete: bool) -> std::io::Result<()> {
        self.local.clear();
        let store = std::mem::replace(&mut self.local.store, MailStore::memory());
        if delete { store.delete() } else { Ok(()) }
    }

    /// Delete the store, and start an empty one while signed in. Signed out, it deletes
    /// the file that a sign-out kept. The bodies in memory stay.
    pub(super) fn clear_local_mail(&mut self, cx: &mut Context<Self>) {
        let mut result = self.end_local_mail(true);
        // Demo mode has its store in memory only.
        if self.fixture.is_none() {
            if self.gmail.is_some() {
                self.local.store = MailStore::open();
            } else {
                result = result.and_then(|()| mail_store::delete_file());
            }
        }
        match result {
            Ok(()) => self.set_status("Local mail cleared", cx),
            Err(error) => {
                eprintln!("fax: local mail not cleared: {error}");
                self.set_status(format!("Local mail not cleared: {error}"), cx);
            }
        }
    }

    /// The ticket for a fetch that begins now.
    pub(super) fn ticket(&self) -> u64 {
        self.local.tick
    }

    /// Keep threads that Gmail gave to a fetch with `ticket`: one transaction for the
    /// threads with bodies, the labels of a stored thread whose headers loaded, and one
    /// transaction for the headers of the lists. A thread in Trash or Spam leaves the
    /// store. The result is the bytes written.
    pub(super) fn keep_on_disk(&mut self, fetched: &[Fetched], ticket: u64) -> u64 {
        if self.me.is_empty() {
            return 0;
        }
        let (gone, kept): (Vec<&Fetched>, Vec<&Fetched>) =
            fetched.iter().partition(|f| thrown_away(&f.thread));
        let gone: Vec<&str> = gone.iter().map(|f| f.thread.id.as_str()).collect();
        if !gone.is_empty() {
            self.local.store.remove(&self.me, &gone);
        }
        let kept: Vec<&Fetched> = kept
            .into_iter()
            .filter(|f| self.local.valid(ticket, &f.thread.id))
            .collect();
        let full: Vec<_> = kept
            .iter()
            .filter(|f| f.full)
            .map(|f| (&f.thread, f.history_id.as_str()))
            .collect();
        let bytes = if full.is_empty() { 0 } else { self.local.store.put(&self.me, &full) };
        for f in kept.iter().filter(|f| !f.full) {
            self.local.store.relabel(&self.me, &f.thread, &f.history_id);
        }
        let heads: Vec<_> = kept.iter().map(|f| (&f.thread, f.history_id.as_str())).collect();
        if !heads.is_empty() {
            self.local.store.put_heads(&self.me, &heads);
        }
        bytes
    }

    /// Gmail no longer has these threads.
    pub(super) fn forget_on_disk(&mut self, ids: &[String]) {
        if !self.me.is_empty() && !ids.is_empty() {
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            self.local.store.remove(&self.me, &ids);
        }
    }

    /// Gmail confirmed that the thread went to Trash or Spam. It leaves the store, and a
    /// fetch that began before cannot put it back.
    pub(super) fn thrown_on_disk(&mut self, id: &str) {
        self.local.tick += 1;
        self.local.gone.insert(id.to_string(), self.local.tick);
        self.forget_on_disk(&[id.to_string()]);
    }

    /// The user opens `id`. When it has no bodies in memory, the bodies of the store show
    /// at once. When the store has the history id that the list has, the thread is
    /// complete and no request goes to Gmail. Else its load replaces them.
    pub(super) fn open_from_disk(&mut self, id: &str) {
        if self.me.is_empty() {
            return;
        }
        self.local.store.opened(&self.me, id, mail_store::now());
        if !self.partial(id) {
            return;
        }
        let Some(stored) = self.local.store.get(&self.me, id) else {
            return;
        };
        let Some(slot) = self.threads.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let mut filled = 0;
        for message in &mut slot.messages {
            let Some(old) = stored.thread.messages.iter().find(|m| m.id == message.id) else {
                continue;
            };
            message.body = old.body.clone();
            message.html = old.html.clone();
            // An attachment that had its bytes in the message has none in the store.
            if stored.complete {
                message.attachments = old.attachments.clone();
                message.has_attachment = old.has_attachment;
            }
            filled += 1;
        }
        let listed = self.listed.iter().find(|r| r.id == id);
        let current = listed.is_some_and(|r| r.history_id == stored.history_id);
        if stored.complete
            && current
            && filled == slot.messages.len()
            && let Some(meta) = self.meta.get_mut(id)
        {
            meta.bodies = true;
        }
    }

    /// The answer of a bodies load is not older than the list and the data of the view.
    /// Then a sync that ran meanwhile does not make it load again.
    pub(super) fn not_older(&self, fetched: &Fetched) -> bool {
        let id = &fetched.thread.id;
        let Some(new) = history(&fetched.history_id) else {
            return false;
        };
        let listed = self.listed.iter().find(|r| &r.id == id);
        let listed_ok = listed.and_then(|r| history(&r.history_id)).is_some_and(|old| new >= old);
        let meta_ok = self
            .meta
            .get(id)
            .and_then(|meta| history(&meta.history_id))
            .is_none_or(|old| new >= old);
        listed_ok && meta_ok
    }

    /// The threads of the view that the caching run loads: those that the store does not
    /// have with their listed history id, newest first. A load that runs, and a thread in
    /// Trash or Spam, are left out.
    fn caching_plan(&self) -> Vec<String> {
        self.local
            .store
            .missing(&self.me, &self.listed)
            .into_iter()
            .filter(|r| !self.loading.contains(&r.id))
            .filter(|r| !self.threads.iter().any(|t| t.id == r.id && thrown_away(t)))
            .map(|r| r.id.clone())
            .collect()
    }

    /// The caching run `run` of the account `session` goes on.
    fn caching(&self, run: u64, session: &Arc<Gmail>) -> bool {
        self.local.run.load(Ordering::Relaxed) == run
            && self.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, session))
    }

    /// The caching run still needs `id`: the user did not open it meanwhile, and no other
    /// load stored it.
    fn wants_bodies(&self, id: &str) -> bool {
        let Some(listed) = self.listed.iter().find(|r| r.id == id) else {
            return false;
        };
        !self.loading.contains(id)
            && !self.local.store.missing(&self.me, std::slice::from_ref(listed)).is_empty()
    }

    /// Take the answer of the caching run `run` for `id`. Only an answer of the run that
    /// still runs writes. The result is the bytes written, or the outcome that ends the run.
    fn take_cached(
        &mut self,
        run: u64,
        session: &Arc<Gmail>,
        ticket: u64,
        id: &str,
        result: anyhow::Result<Option<Fetched>>,
    ) -> Result<u64, &'static str> {
        if !self.caching(run, session) {
            return Err("stopped");
        }
        match result {
            Ok(Some(fetched)) => Ok(self.keep_on_disk(&[fetched], ticket)),
            Ok(None) => {
                self.forget_on_disk(&[id.to_string()]);
                Ok(0)
            }
            Err(_) => Err("failed"),
        }
    }

    /// Start a caching run for the open view after its sync. The threads load in batch
    /// requests of `BATCH_THREADS`, one batch after the other, with the background budget.
    /// A run that runs stops.
    pub(super) fn start_caching(&mut self, cx: &mut Context<Self>) {
        let run = self.local.run.fetch_add(1, Ordering::Relaxed) + 1;
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        // Demo mode has no network, and Fax does not keep Trash and Spam.
        let thrown = matches!(&self.loaded, Source::Label(id) if id == TRASH || id == SPAM);
        if self.fixture.is_some() || self.me.is_empty() || thrown {
            return;
        }
        self.evict_if_due(cx);
        let ids = self.caching_plan();
        if ids.is_empty() {
            return;
        }
        let skipped = self.listed.len() - ids.len();
        let (view, runs) = (self.loaded.to_string(), self.local.run.clone());
        cx.spawn(async move |this, cx| {
            let (started, tally) = (Instant::now(), Arc::new(Tally::default()));
            let (mut stored, mut bytes, mut outcome) = (0, 0, "done");
            let mut ids = ids.into_iter();
            'run: loop {
                let next = this.update(cx, |fax, _| {
                    fax.caching(run, &gmail).then(|| {
                        let batch: Vec<String> =
                            ids.by_ref().filter(|id| fax.wants_bodies(id)).take(BATCH_THREADS).collect();
                        (batch, fax.ticket())
                    })
                });
                let (batch, ticket) = match next {
                    Ok(Some((batch, _))) if batch.is_empty() => break,
                    Ok(Some(next)) => next,
                    _ => {
                        outcome = "stopped";
                        break;
                    }
                };
                let (job, session, counts, runs) = (batch.clone(), gmail.clone(), tally.clone(), runs.clone());
                let results = cx
                    .background_executor()
                    .spawn(async move {
                        let current = || runs.load(Ordering::Relaxed) == run;
                        session.threads_later(&job, &current, &counts)
                    })
                    .await;
                // A batch that failed as a whole ends the run as its first thread would.
                let results = results.unwrap_or_else(|error| vec![(batch[0].clone(), Err(error))]);
                for (id, result) in results {
                    let taken = this.update(cx, |fax, _| fax.take_cached(run, &gmail, ticket, &id, result));
                    match taken {
                        Ok(Ok(written)) => {
                            stored += usize::from(written > 0);
                            bytes += written;
                        }
                        Ok(Err(end)) => {
                            outcome = end;
                            break 'run;
                        }
                        Err(_) => {
                            outcome = "stopped";
                            break 'run;
                        }
                    }
                }
            }
            // Counts and times only. Never a thread id or mail content.
            eprintln!(
                "fax: cache view={view} stored={stored} bytes={bytes} skipped={skipped} {} total={:.2}s outcome={outcome}",
                tally.line(),
                started.elapsed().as_secs_f64(),
            );
        })
        .detach();
    }

    /// A view change stops the caching run of the view before.
    pub(super) fn stop_caching(&mut self) {
        self.local.run.fetch_add(1, Ordering::Relaxed);
    }

    /// The row of the settings dialog: the size of the store, and the button that clears
    /// it. Signed out, the size is that of the file that a sign-out kept.
    pub(super) fn render_local_mail_settings(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let size = if self.gmail.is_some() || self.fixture.is_some() {
            self.local.store.size()
        } else {
            mail_store::file_size()
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .p(px(16.))
            .border_t_1()
            .border_color(p.border)
            .child(icon("hard-drive", p.text_tertiary))
            .child(div().flex_none().font_weight(theme::WEIGHT_MEDIUM).child("Local mail"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.text_tertiary)
                    .child(crate::attachments::size(size)),
            )
            .child(
                super::setup_file::button("settings-clear-local-mail", "Clear local mail", None, p.text, p)
                    .on_click(cx.listener(|this, _, _, cx| this.clear_local_mail(cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    // No `use super::*`: it would bring in GPUI's `test` macro.
    use std::sync::Arc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext as _, TestAppContext};

    use std::os::unix::fs::PermissionsExt;

    use gpui_kit::Context;

    use super::throws_away;
    use crate::gmail::{Fetched, Gmail, Op, SPAM, TRASH};
    use crate::ui::Fax;
    use crate::mail_store::MailStore;
    use crate::net::Tally;
    use crate::oauth::Auth;
    use crate::ui::test_support::{config, fetched, inbox, listed, press, run, thread};

    const ME: &str = "me@example.com";

    fn with_body(id: &str, body: &str) -> crate::gmail::Thread {
        let mut thread = thread(id);
        thread.messages[0].body = body.into();
        thread
    }

    /// An empty directory of its own for each test.
    fn directory(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fax-local-mail-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[gpui_kit::test]
    fn a_stored_thread_opens_with_its_bodies_and_sends_no_request(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.me = ME.into();
                fax.local.store.put(ME, &[(&with_body("a", "Stored body"), "5")]);
                fax.set_listed(
                    vec![listed("a", "5"), listed("b", "5")],
                    vec![fetched("a", "5", false), fetched("b", "5", false)],
                    cx,
                );
                assert!(fax.partial("a"));
                fax.select("a", window, cx);
                assert!(!fax.partial("a"));
                assert!(fax.loading.is_empty(), "no load from Gmail");
                assert_eq!(fax.selected_thread().unwrap().last().body, "Stored body");
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_stored_thread_with_an_older_history_id_shows_and_then_is_replaced(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.me = ME.into();
                fax.local.store.put(ME, &[(&with_body("a", "Old body"), "5")]);
                // A new message came. The headers do not change the stored thread.
                let with_reply = |full: bool| {
                    let mut new = fetched("a", "6", full);
                    let mut reply = new.thread.messages[0].clone();
                    reply.id = "a-2".into();
                    new.thread.messages.push(reply);
                    new
                };
                fax.set_listed(vec![listed("a", "6")], vec![with_reply(false)], cx);
                fax.select("a", window, cx);
                // The stored bodies show at once, and the load from Gmail began.
                let bodies = |fax: &crate::ui::Fax| -> Vec<String> {
                    fax.selected_thread().unwrap().messages.iter().map(|m| m.body.clone()).collect()
                };
                assert_eq!(bodies(fax), ["Old body", ""]);
                assert!(fax.partial("a"));
                assert!(fax.loading.contains("a"));
                let mut new = with_reply(true);
                new.thread.messages[0].body = "New body".into();
                let session = fax.gmail.clone().unwrap();
                fax.take_thread(&session, fax.ticket(), "a".into(), fax.epoch, Ok(Some(new)), cx);
                assert_eq!(bodies(fax)[0], "New body");
                assert!(!fax.partial("a"));
                let stored = fax.local.store.get(ME, "a").unwrap();
                assert_eq!((stored.history_id.as_str(), stored.thread.messages[0].body.as_str()), ("6", "New body"));
            })
        })
        .unwrap();
    }

    /// A sync of the open view lists the threads of `fetched`, and a piece brings them.
    fn sync_piece(fax: &mut Fax, fetched: Vec<Fetched>, cx: &mut Context<Fax>) {
        let refs = fetched.iter().map(|f| listed(&f.thread.id, &f.history_id)).collect();
        fax.set_listed(refs, Vec::new(), cx);
        fax.start_run(None, 0, cx);
        let wanted = fetched.iter().map(|f| (f.thread.id.clone(), f.full)).collect();
        fax.run.as_mut().unwrap().wanted = Some(wanted);
        let session = fax.gmail.clone().unwrap();
        fax.take_piece(run(fax), &session, fetched.len(), fetched, Ok(()), cx);
    }

    #[gpui_kit::test]
    fn a_sync_writes_a_thread_once(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.me = ME.into();
                sync_piece(fax, vec![fetched("a", "5", true)], cx);
                sync_piece(fax, vec![fetched("a", "5", true)], cx);
                assert_eq!(fax.local.store.writes, 1);
                // The headers with the same history id write nothing. New labels write the
                // thread once.
                sync_piece(fax, vec![fetched("a", "5", false)], cx);
                assert_eq!(fax.local.store.writes, 1);
                let mut labeled = fetched("a", "7", false);
                labeled.thread.messages[0].label_ids.push("L1".into());
                sync_piece(fax, vec![labeled], cx);
                assert_eq!(fax.local.store.writes, 2);
                // The data of the view without a history id, as an undo puts it back,
                // does not go into the store.
                let mut local = fetched("a", "", true);
                local.thread.messages[0].body = "Local".into();
                fax.place(vec![local]);
                assert_eq!(fax.local.store.writes, 2);
                // A sync that shows the thread in Trash takes it out of the store.
                let mut trashed = fetched("a", "8", false);
                trashed.thread.messages[0].label_ids = vec![TRASH.into()];
                sync_piece(fax, vec![trashed], cx);
                assert!(fax.local.store.get(ME, "a").is_none());
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn an_answer_for_the_account_before_changes_nothing(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_listed(vec![listed("a", "5")], vec![fetched("a", "5", false)], cx);
                let old = fax.gmail.clone().unwrap();
                let ticket = fax.ticket();
                // Account A signs out, and account B signs in with the same thread id.
                fax.sign_out(cx);
                fax.gmail = Some(Arc::new(Gmail::offline()));
                fax.me = "other@example.com".into();
                fax.set_listed(vec![listed("a", "5")], vec![fetched("a", "5", false)], cx);
                fax.select("a", window, cx);
                let loading = fax.loading.clone();
                let status = fax.status.clone();
                let epoch = fax.epoch;
                let mut answer = fetched("a", "5", true);
                answer.thread.messages[0].body = "Mail of A".into();
                fax.take_thread(&old, ticket, "a".into(), epoch, Ok(Some(answer)), cx);
                fax.take_thread(&old, ticket, "a".into(), epoch, Ok(None), cx);
                fax.take_thread(&old, ticket, "a".into(), epoch, Err(anyhow::anyhow!("HTTP 500")), cx);
                assert!(fax.local.store.get("other@example.com", "a").is_none());
                assert_ne!(fax.selected_thread().unwrap().last().body, "Mail of A");
                assert_eq!((fax.loading.clone(), fax.status.clone()), (loading, status));
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn an_answer_that_began_before_clear_or_trash_writes_nothing(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.me = ME.into();
                fax.set_listed(vec![listed("a", "5"), listed("b", "5")], Vec::new(), cx);
                let session = fax.gmail.clone().unwrap();
                // A bodies load and a caching run began before Clear.
                let ticket = fax.ticket();
                fax.start_caching(cx);
                let run = fax.local.run.load(std::sync::atomic::Ordering::Relaxed);
                fax.clear_local_mail(cx);
                assert_eq!(fax.keep_on_disk(&[fetched("a", "5", true)], ticket), 0);
                let cached = fax.take_cached(run, &session, ticket, "b", Ok(Some(fetched("b", "5", true))));
                assert_eq!(cached, Err("stopped"));
                assert!(fax.local.store.get(ME, "a").is_none() && fax.local.store.get(ME, "b").is_none());
                // A load that begins after Clear writes.
                assert!(fax.keep_on_disk(&[fetched("a", "5", true)], fax.ticket()) > 0);

                // Gmail confirmed a move to Trash. The thread leaves the store, and an
                // answer that began before cannot put it back.
                let ticket = fax.ticket();
                fax.thrown_on_disk("a");
                assert!(fax.local.store.get(ME, "a").is_none());
                fax.keep_on_disk(&[fetched("a", "5", true)], ticket);
                assert!(fax.local.store.get(ME, "a").is_none());
                // After an undo, a new load stores it again.
                assert!(fax.keep_on_disk(&[fetched("a", "6", true)], fax.ticket()) > 0);

                // Gmail no longer has "b" (HTTP 404). The run goes on with the next thread.
                fax.local.store.put(ME, &[(&thread("b"), "5")]);
                let run = fax.local.run.load(std::sync::atomic::Ordering::Relaxed);
                assert_eq!(fax.take_cached(run, &session, fax.ticket(), "b", Ok(None)), Ok(0));
                assert!(fax.local.store.get(ME, "b").is_none());
            })
        })
        .unwrap();
    }

    #[test]
    fn trash_and_spam_throw_a_thread_away() {
        assert!(throws_away(&[Op::Trash]));
        assert!(throws_away(&[Op::labels(&[SPAM], &["INBOX"])]));
        assert!(!throws_away(&[Op::labels(&[], &["INBOX"])]));
        assert!(!throws_away(&[Op::Untrash]));
    }

    #[gpui_kit::test]
    fn a_load_that_a_sync_overtook_is_not_loaded_again(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, window, cx| {
            fax.update(cx, |fax, cx| {
                fax.set_listed(vec![listed("a", "5")], vec![fetched("a", "5", false)], cx);
                fax.select("a", window, cx);
                let epoch = fax.epoch;
                // A sync finished while Gmail answered. The answer is as new as the list.
                fax.set_listed(vec![listed("a", "5")], Vec::new(), cx);
                assert_ne!(epoch, fax.epoch);
                fax.thread_loaded(fetched("a", "5", true), epoch, cx);
                assert!(!fax.partial("a"));
                assert!(!fax.loading.contains("a"), "no second load");

                // An answer older than the list loads again.
                fax.set_listed(vec![listed("a", "9")], vec![fetched("a", "9", false)], cx);
                let epoch = fax.epoch;
                fax.set_listed(vec![listed("a", "9")], Vec::new(), cx);
                fax.thread_loaded(fetched("a", "8", true), epoch, cx);
                assert!(fax.partial("a"));
                assert!(fax.loading.contains("a"));
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_caching_run_takes_the_newest_threads_first_and_stops_at_sign_out(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.me = ME.into();
                fax.local.store.put(ME, &[(&thread("b"), "1")]);
                let mut trashed = fetched("c", "1", false);
                trashed.thread.messages[0].label_ids = vec![TRASH.into()];
                fax.set_listed(
                    vec![listed("a", "1"), listed("b", "1"), listed("c", "1"), listed("d", "1"), listed("e", "1")],
                    vec![fetched("a", "1", false), fetched("b", "1", false), trashed],
                    cx,
                );
                // Gmail lists the newest first. "b" is stored and "c" is in Trash.
                assert_eq!(fax.caching_plan(), ["a", "d", "e"]);
                let session = fax.gmail.clone().unwrap();
                fax.start_caching(cx);
                let run = fax.local.run.load(std::sync::atomic::Ordering::Relaxed);
                assert!(fax.caching(run, &session));
                // A new run stops the old one.
                fax.start_caching(cx);
                assert!(!fax.caching(run, &session));

                // Sign-out stops the run, and the background requests of the session wait no
                // more and send nothing.
                let session = Arc::new(Gmail::new(Auth::new(config(), "token".into())));
                fax.gmail = Some(session.clone());
                let run = fax.local.run.load(std::sync::atomic::Ordering::Relaxed);
                fax.sign_out(cx);
                assert!(!fax.caching(run, &session));
                let error = session.thread_later("a", &|| true, &Tally::default()).map(|_| ()).unwrap_err();
                assert_eq!(error.to_string(), "The session ended");
            })
        })
        .unwrap();
    }

    /// A start of the app: the view is empty, and the store has the inbox of `account`
    /// with the threads "x" and "y" ("x" is newest) and their headers.
    fn start_with_stored_inbox(fax: &mut Fax, account: &str) {
        fax.listed.clear();
        fax.threads.clear();
        fax.meta.clear();
        fax.store.clear();
        fax.me.clear();
        fax.local.store.put_heads(account, &[(&with_body("x", "Body"), "7"), (&thread("y"), "6")]);
        // "z" has no headers in the store, so it does not show.
        let list = vec![listed("x", "7"), listed("y", "6"), listed("z", "5")];
        fax.local.store.put_list(account, "INBOX", &list, "40");
    }

    #[gpui_kit::test]
    fn the_stored_list_shows_at_the_start_before_the_address_is_known(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                start_with_stored_inbox(fax, ME);
                fax.show_stored(cx);
                assert_eq!(fax.local.shown.as_deref(), Some(ME));
                // The first sync is a history sync from the base of the stored list.
                assert_eq!(fax.history.base.as_deref(), Some("40"));
                // "z" shows as a row that loads.
                let ids: Vec<&str> = fax.listed.iter().map(|r| r.id.as_str()).collect();
                assert_eq!(ids, ["x", "y", "z"]);
                assert_eq!(fax.threads.len(), 2);
                // Headers only: the bodies load on demand.
                assert!(fax.partial("x"));
                assert!(fax.threads[0].messages[0].body.is_empty());
                // Before the address is known, nothing goes into the store.
                fax.save_list(fax.ticket());
                assert_eq!(fax.local.store.list(ME, "INBOX").unwrap().0.len(), 3);
                // Gmail gives the same address: the list stays.
                fax.me = ME.into();
                fax.account_known(cx);
                assert!(fax.local.shown.is_none());
                assert_eq!(fax.listed.len(), 3);
                // A sync keeps the new list.
                fax.listed.pop();
                fax.save_list(fax.ticket());
                assert_eq!(fax.local.store.list(ME, "INBOX").unwrap().0.len(), 2);
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_stored_list_of_another_account_goes_and_the_start_runs(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                start_with_stored_inbox(fax, ME);
                fax.show_stored(cx);
                assert_eq!(fax.threads.len(), 2);
                fax.me = "other@example.com".into();
                fax.account_known(cx);
                assert!(fax.listed.is_empty() && fax.threads.is_empty() && fax.meta.is_empty());
                assert!(fax.history.base.is_none());
                assert!(fax.run.is_some(), "the normal start syncs");
                // The store of the other account is not changed, and nothing of it shows.
                assert!(fax.local.store.list("other@example.com", "INBOX").is_none());
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_first_start_keeps_the_headers_and_the_list(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                // The inbox loaded "a", "b" and "c" before the address was known.
                assert!(fax.local.store.last_account().is_none());
                fax.me = ME.into();
                fax.account_known(cx);
                fax.save_list(fax.ticket());
                let (list, _) = fax.local.store.list(ME, "INBOX").unwrap();
                assert_eq!(fax.local.store.heads(ME, &list).len(), 3);
                // A list of a search, of Trash or of Spam does not go in.
                fax.loaded = crate::gmail::Source::Search("from:ann".into());
                fax.save_list(fax.ticket());
                fax.loaded = TRASH.into();
                fax.save_list(fax.ticket());
                assert_eq!(fax.local.store.last_account().as_deref(), Some(ME));
                // A sync whose last piece began before a clear keeps no list.
                fax.loaded = "INBOX".into();
                let ticket = fax.ticket();
                fax.clear_local_mail(cx);
                fax.save_list(ticket);
                assert!(fax.local.store.list(ME, "INBOX").is_none());
                fax.save_list(fax.ticket());
                assert!(fax.local.store.list(ME, "INBOX").is_some());
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_view_that_the_session_did_not_open_shows_its_stored_list(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.me = ME.into();
                let mut labeled = thread("x");
                labeled.messages[0].label_ids = vec!["L1".into()];
                fax.local.store.put_heads(ME, &[(&labeled, "7")]);
                fax.local.store.put_list(ME, "L1", &[listed("x", "7")], "");
                fax.set_view(crate::ui::View::Label("L1".into()), cx);
                let ids: Vec<&str> = fax.listed.iter().map(|r| r.id.as_str()).collect();
                assert_eq!(ids, ["x"]);
                assert!(fax.run.is_some(), "a sync corrects the list");
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn sign_out_and_clear_local_mail_delete_the_file(cx: &mut TestAppContext) {
        let dir = directory("delete");
        let path = dir.join("mail.sqlite");
        let (window, fax) = inbox(cx, false);
        let open = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                fax.update(cx, |fax, _| {
                    fax.me = ME.into();
                    fax.local.store = MailStore::at(path.clone());
                    fax.local.store.put(ME, &[(&thread("a"), "1")]);
                })
            });
            assert!(path.exists());
        };
        open(cx);
        // The settings show the control. The test window is too small to click it.
        press(cx, window, "cmd-,");
        cx.update_window(window, |_, window, cx| window.render_frame(cx)).unwrap();
        cx.update(|cx| fax.update(cx, |fax, cx| fax.clear_local_mail(cx)));
        assert!(!path.exists());
        // A test build opens no file again.
        assert!(cx.read(|cx| fax.read(cx).local.store.get(ME, "a").is_none()));

        open(cx);
        cx.update(|cx| fax.update(cx, |fax, cx| fax.sign_out(cx)));
        assert!(!path.exists());
        assert!(dir.exists());

        // A failed delete says so.
        open(cx);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        cx.update(|cx| fax.update(cx, |fax, cx| fax.clear_local_mail(cx)));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(path.exists());
        let status = cx.read(|cx| fax.read(cx).status.to_string());
        assert!(status.starts_with("Local mail not cleared"), "{status}");
    }
}
