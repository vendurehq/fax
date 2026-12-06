//! The sync of a label view with `users.history.list` (2 quota units for each page).
//! The list of the open view is correct at a history id of the mailbox, the base. A
//! sync asks Gmail for the changes since the base and applies them to the data and to
//! the list. A label change of a thread whose data is current changes the data and
//! sends no request. A thread that got or lost a message loads its headers again.
//!
//! The order of a list is the order of Gmail. The Gmail API does not document it, so a
//! change moves a thread only when the result is the same for each of the two possible
//! orders: by the newest message of the thread, or by the newest message with the label
//! of the view. Else the sync asks for the list as a full sync does. All Mail and a
//! search always use the full sync. HTTP 404 (the base is too old) and more changes
//! than `HISTORY_PAGES` pages or `FETCH_LIMIT` threads also use the full sync.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::*;

use super::{Fax, actions};
use crate::gmail::{Changes, Fetched, Gmail, INBOX, Kind, Op, SPAM, Source, TRASH, Thread, ThreadRef};

/// More threads to load than this cost less with a full sync.
const FETCH_LIMIT: usize = 50;

#[derive(Default)]
pub(super) struct History {
    /// The history id of the mailbox at which the list of the open view is correct.
    pub(super) base: Option<String>,
    /// The newest history id of the mailbox that Fax knows. A list that loads after now
    /// is correct at this id, or later.
    pub(super) known: String,
    /// The threads that got a message with the label INBOX in the last history sync,
    /// whatever view is open. A sync of another view than the inbox notifies them with
    /// `notify_elsewhere`. The sync of the inbox notifies with `inbox_synced`.
    pub(super) new_inbox: Vec<String>,
}

/// The history part of a sync.
#[derive(Default)]
pub(super) struct Pass {
    /// The base of a history sync. `None` for a full sync.
    pub(super) start: Option<String>,
    /// The history id at which the result of the sync is correct.
    pub(super) known: String,
    /// The changes to apply when the threads to load arrived.
    pub(super) plan: Option<Plan>,
}

/// The two values that can give the place of a thread in the list of a label.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Keys {
    /// The time of the newest message.
    newest: i64,
    /// The time of the newest message with the label.
    newest_in: i64,
}

fn keys(thread: &Thread, label: &str) -> Keys {
    let newest = |with: bool| {
        let messages = thread.messages.iter();
        let dates = messages.filter(|m| !with || m.label_ids.iter().any(|l| l == label)).map(|m| m.date);
        dates.max().unwrap_or(i64::MIN)
    };
    Keys {
        newest: newest(false),
        newest_in: newest(true),
    }
}

/// What a history sync does with the changes.
#[derive(Default)]
pub(super) struct Plan {
    label: String,
    /// The threads whose headers load again.
    fetch: Vec<String>,
    /// The threads whose labels changed, with their new data and history id.
    relabeled: Vec<(Thread, String)>,
    /// The threads without data that changed in a way that keeps the list as it is.
    /// Their data is old now.
    stale: Vec<String>,
    /// A thread that the app has no data of can come into the view.
    list: bool,
    /// The keys of the threads with data before the changes.
    before: HashMap<String, Keys>,
    /// The threads that got messages, with the ids of the messages, in the order of the
    /// records.
    added: Vec<(String, Vec<String>)>,
    /// The threads to load that Gmail no longer has.
    pub(super) gone: HashSet<String>,
    /// The history id of the mailbox after the changes.
    history_id: String,
}

/// The plan for `changes` in the list `listed` of the label `label`. `data` has the
/// threads whose data is current at the base.
fn plan(changes: &Changes, label: &str, listed: &[ThreadRef], data: &HashMap<&str, &Thread>) -> Plan {
    let mut plan = Plan {
        label: label.to_string(),
        history_id: changes.history_id.clone(),
        ..Plan::default()
    };
    let mut order: Vec<&str> = Vec::new();
    let mut by_thread: HashMap<&str, Vec<&crate::gmail::Change>> = HashMap::new();
    for change in &changes.changes {
        let entry = by_thread.entry(&change.thread).or_default();
        if entry.is_empty() {
            order.push(&change.thread);
        }
        entry.push(change);
    }
    let junk = [TRASH, SPAM].contains(&label);
    for id in order {
        let changes = &by_thread[id];
        let history_id = changes
            .iter()
            .map(|c| c.id.as_str())
            .max_by_key(|id| id.parse::<u64>().unwrap_or_default())
            .unwrap_or_default()
            .to_string();
        let added: Vec<String> = changes
            .iter()
            .filter(|c| c.kind == Kind::Added)
            .map(|c| c.message.clone())
            .collect();
        let messages = changes.iter().any(|c| !matches!(c.kind, Kind::Labels { .. }));
        let got_message = !added.is_empty();
        if got_message {
            plan.added.push((id.to_string(), added));
        }
        if let Some(thread) = data.get(id) {
            plan.before.insert(id.to_string(), keys(thread, label));
            let known = changes.iter().all(|c| thread.messages.iter().any(|m| m.id == c.message));
            if messages || !known {
                plan.fetch.push(id.to_string());
                continue;
            }
            let mut thread = (*thread).clone();
            for change in changes {
                if let Kind::Labels { add, remove } = &change.kind {
                    let (id, add, remove) = (change.message.clone(), add.clone(), remove.clone());
                    thread.apply(&Op::Message { id, add, remove });
                }
            }
            plan.relabeled.push((thread, history_id));
            continue;
        }
        let labels = || {
            changes.iter().filter_map(|c| match &c.kind {
                Kind::Labels { add, remove } => Some((add, remove)),
                _ => None,
            })
        };
        let view = |l: &String| l == label || l == TRASH || l == SPAM;
        let touches = labels().any(|(add, remove)| add.iter().chain(remove).any(view));
        let enters = labels().any(|(add, remove)| {
            add.iter().any(|l| l == label) || (!junk && remove.iter().any(|l| l == TRASH || l == SPAM))
        });
        let in_list = listed.iter().any(|r| r.id == id);
        if got_message || (in_list && (messages || touches)) {
            plan.fetch.push(id.to_string());
        } else {
            plan.list |= !in_list && enters;
            plan.stale.push(id.to_string());
        }
    }
    plan
}

/// The list after the changes of `plan`, as thread ids. `data` gives the current data of
/// a thread, or `None`. `None` as the result: the order is not certain, and the list must
/// load.
fn settle<'a>(plan: &Plan, listed: &[ThreadRef], data: impl Fn(&str) -> Option<&'a Thread>) -> Option<Vec<String>> {
    if plan.list {
        return None;
    }
    let source = Source::Label(plan.label.clone());
    let mut ids: Vec<String> = listed.iter().map(|r| r.id.clone()).collect();
    let mut top: Vec<(i64, String)> = Vec::new();
    let changed = plan.fetch.iter().chain(plan.relabeled.iter().map(|(t, _)| &t.id));
    for id in changed {
        let after = data(id).filter(|t| !plan.gone.contains(id) && actions::in_view(t, &source));
        let keys = after.map(|t| keys(t, &plan.label));
        // A thread whose keys did not change keeps its place.
        if keys.is_some() && ids.contains(id) && plan.before.get(id) == keys.as_ref() {
            continue;
        }
        ids.retain(|other| other != id);
        if let Some(keys) = keys {
            top.push((keys.newest_in, id.clone()));
        }
    }
    // A thread goes to the top only when its newest message with the label is newer than
    // each message of the top thread. Then each of the two orders puts it there.
    top.sort();
    for (newest_in, id) in top {
        if let Some(first) = ids.first()
            && newest_in <= keys(data(first)?, &plan.label).newest
        {
            return None;
        }
        ids.insert(0, id);
    }
    Some(ids)
}

impl Fax {
    /// Request the changes of a history sync, or the list of a full sync.
    pub(super) fn request_list(&mut self, cx: &mut Context<Self>) {
        if self.run.as_ref().is_some_and(|run| run.history.start.is_some()) {
            self.changes(cx);
        } else {
            self.list(cx);
        }
    }

    /// Start the requests of the sync that `sync` started: a history sync for a label view
    /// whose base is known, else a full sync.
    pub(super) fn sync_requests(&mut self, cx: &mut Context<Self>) {
        let known = self.history.known.clone();
        let base = self.history.base.clone();
        let loaded = self.loaded.clone();
        if let Some(run) = &mut self.run {
            run.history.known = known;
            if matches!(loaded, Source::Label(_)) && run.source == loaded {
                run.history.start = base;
            }
        }
        self.request_list(cx);
    }

    fn changes(&mut self, cx: &mut Context<Self>) {
        let (Some(gmail), Some(run)) = (self.gmail.clone(), &self.run) else {
            return;
        };
        let Some(start) = run.history.start.clone() else {
            return;
        };
        let (id, tally) = (run.id, run.tally.clone());
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.history(&start, &tally) })
                .await;
            this.update(cx, |this, cx| this.take_changes(id, &session, result, cx))
                .ok();
        })
        .detach();
    }

    /// The threads of the open view whose data is current: Gmail lists them with the
    /// history id of their data.
    fn current_data(&self) -> HashMap<&str, &Thread> {
        let listed: HashMap<&str, &str> = self
            .listed
            .iter()
            .map(|r| (r.id.as_str(), r.history_id.as_str()))
            .collect();
        self.threads
            .iter()
            .filter(|t| {
                let meta = self.meta.get(&t.id).map(|meta| meta.history_id.as_str());
                meta.is_some_and(|id| !id.is_empty() && listed.get(t.id.as_str()) == Some(&id))
            })
            .map(|t| (t.id.as_str(), t))
            .collect()
    }

    /// Take the changes since the base: apply the label changes, and load the threads
    /// that got or lost messages.
    pub(super) fn take_changes(
        &mut self,
        run: u64,
        session: &Arc<Gmail>,
        result: Result<Option<Changes>>,
        cx: &mut Context<Self>,
    ) {
        if !self.current(run, session) {
            return;
        }
        let changes = match result {
            Ok(Some(changes)) => changes,
            Ok(None) => return self.full_instead(None, cx),
            Err(error) => return self.run_failed(error, cx),
        };
        // The check for new mail does not sync again for this id.
        self.history.known = changes.history_id.clone();
        self.poll.history_id = changes.history_id.clone();
        let Source::Label(label) = &self.loaded else {
            return self.full_instead(None, cx);
        };
        let plan = plan(&changes, label, &self.listed, &self.current_data());
        if plan.fetch.len() > FETCH_LIMIT {
            return self.full_instead(Some(changes.history_id), cx);
        }
        let ticket = self.ticket();
        for (thread, history_id) in &plan.relabeled {
            if let Some(slot) = self.threads.iter_mut().find(|t| t.id == thread.id) {
                *slot = thread.clone();
            }
            if let Some(meta) = self.meta.get_mut(&thread.id) {
                meta.history_id = history_id.clone();
            }
            if let Some(r) = self.listed.iter_mut().find(|r| r.id == thread.id) {
                r.history_id = history_id.clone();
            }
            let fetched = Fetched {
                thread: thread.clone(),
                history_id: history_id.clone(),
                full: false,
            };
            self.keep_on_disk(&[fetched], ticket);
        }
        for id in plan.stale.iter().chain(&plan.fetch) {
            self.stale(id);
            if let Some(r) = self.listed.iter_mut().find(|r| &r.id == id) {
                r.history_id.clear();
            }
        }
        let selected = self.selected.clone();
        let wanted = plan
            .fetch
            .iter()
            .map(|id| (id.clone(), selected.as_ref() == Some(id)))
            .collect();
        let count = self.listed.len();
        if let Some(run) = &mut self.run {
            run.listed = count;
            run.wanted = Some(wanted);
            run.history.plan = Some(plan);
        }
        let threads = std::mem::take(&mut self.threads);
        self.set_threads(threads, cx);
        self.fetch_next(cx);
    }

    /// The sync asks for the list as a full sync does. `known` is a newer history id that
    /// the result is correct at.
    fn full_instead(&mut self, known: Option<String>, cx: &mut Context<Self>) {
        if let Some(run) = &mut self.run {
            run.history.start = None;
            run.history.plan = None;
            run.wanted = None;
            if let Some(known) = known {
                run.history.known = known;
            }
        }
        self.list(cx);
    }

    /// The threads to load of a history sync arrived. Put the list in order, or ask for
    /// the list when the order is not certain. True when the sync goes on with the list.
    pub(super) fn settle_history(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(plan) = self.run.as_mut().and_then(|run| run.history.plan.take()) else {
            return false;
        };
        let changed: HashSet<&str> = plan
            .fetch
            .iter()
            .chain(plan.relabeled.iter().map(|(t, _)| &t.id))
            .map(String::as_str)
            .collect();
        let (new_inbox, listed) = {
            let current = self.current_data();
            let data = |id: &str| -> Option<&Thread> {
                if changed.contains(id) {
                    let stored = self.store.get(id).map(|stored| &stored.thread);
                    self.threads.iter().find(|t| t.id == id).or(stored)
                } else {
                    current.get(id).copied()
                }
            };
            let new_inbox: Vec<Thread> = plan
                .added
                .iter()
                .filter_map(|(id, messages)| {
                    let thread = data(id)?;
                    let mut new = thread.messages.iter().filter(|m| messages.contains(&m.id));
                    new.any(|m| m.label_ids.iter().any(|l| l == INBOX)).then(|| thread.clone())
                })
                .collect();
            let listed = settle(&plan, &self.listed, data).map(|ids| {
                let old: HashMap<&str, &str> = self
                    .listed
                    .iter()
                    .map(|r| (r.id.as_str(), r.history_id.as_str()))
                    .collect();
                ids.iter()
                    .map(|id| {
                        let meta = self.meta.get(id).or(self.store.get(id).map(|stored| &stored.meta));
                        let history_id = match meta {
                            Some(meta) if changed.contains(id.as_str()) => meta.history_id.clone(),
                            _ => old.get(id.as_str()).copied().unwrap_or_default().to_string(),
                        };
                        ThreadRef {
                            id: id.clone(),
                            history_id,
                        }
                    })
                    .collect::<Vec<_>>()
            });
            (new_inbox, listed)
        };
        self.history.new_inbox = new_inbox.iter().map(|t| t.id.clone()).collect();
        self.notify_elsewhere(&new_inbox, cx);
        let history_id = plan.history_id.clone();
        let Some(listed) = listed else {
            self.full_instead(Some(history_id), cx);
            return true;
        };
        let listed = self.hold_out(listed);
        self.set_listed(listed, Vec::new(), cx);
        if let Some(run) = &mut self.run {
            run.history.known = history_id;
        }
        false
    }

    /// The sync ended. A full sync and a history sync of the first page make the list
    /// correct at the history id that it knew.
    pub(super) fn history_done(&mut self, known: &str) {
        self.history.base = (!known.is_empty()).then(|| known.to_string());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{keys, plan, settle};
    use crate::gmail::{Change, Changes, Fetched, Kind, Message, Thread, ThreadRef};
    use crate::ui::actions::in_view;
    use crate::ui::test_support::{fetched, inbox, listed, run};

    /// The two orders that Gmail can use for a list of a label.
    #[derive(Clone, Copy, Debug)]
    enum Order {
        Newest,
        NewestWithLabel,
    }

    fn mail(id: &str, date: i64, labels: &[&str]) -> Message {
        let mut message = crate::ui::test_support::thread("t").messages[0].clone();
        message.id = id.into();
        message.date = date;
        message.label_ids = labels.iter().map(|l| l.to_string()).collect();
        message.unread = labels.contains(&"UNREAD");
        message
    }

    fn mailbox(threads: &[(&str, Vec<Message>)]) -> Vec<Thread> {
        threads
            .iter()
            .map(|(id, messages)| Thread { id: id.to_string(), messages: messages.clone() })
            .collect()
    }

    /// The list that a full sync gives: the threads in the view, in the order of Gmail.
    fn full(mailbox: &[Thread], label: &str, order: Order) -> Vec<String> {
        let source = crate::gmail::Source::Label(label.into());
        let mut threads: Vec<&Thread> = mailbox.iter().filter(|t| in_view(t, &source)).collect();
        threads.sort_by_key(|t| {
            let keys = keys(t, label);
            let key = match order {
                Order::Newest => keys.newest,
                Order::NewestWithLabel => keys.newest_in,
            };
            (std::cmp::Reverse(key), t.id.clone())
        });
        threads.iter().map(|t| t.id.clone()).collect()
    }

    fn change(id: &str, thread: &str, message: &str, kind: Kind) -> Change {
        Change { id: id.into(), thread: thread.into(), message: message.into(), kind }
    }

    fn labels(add: &[&str], remove: &[&str]) -> Kind {
        Kind::Labels {
            add: add.iter().map(|l| l.to_string()).collect(),
            remove: remove.iter().map(|l| l.to_string()).collect(),
        }
    }

    /// Apply `changes` to the list of `before` as a history sync does, with the data of
    /// the threads `have`, and the threads that it loads from `after`. The result is the
    /// list, or `None` when the sync must ask for it. The data of each thread that changed
    /// must be the data of `after`.
    fn replay(
        before: &[Thread],
        after: &[Thread],
        changes: Vec<Change>,
        order: Order,
        have: &[&str],
    ) -> Option<Vec<String>> {
        let listed: Vec<ThreadRef> = full(before, "INBOX", order)
            .into_iter()
            .map(|id| ThreadRef { id, history_id: "1".into() })
            .collect();
        let data: HashMap<&str, &Thread> = before
            .iter()
            .filter(|t| have.contains(&t.id.as_str()) && listed.iter().any(|r| r.id == t.id))
            .map(|t| (t.id.as_str(), t))
            .collect();
        let mut plan = plan(&Changes { changes, history_id: "9".into() }, "INBOX", &listed, &data);
        let loaded: HashMap<&str, &Thread> = plan
            .fetch
            .iter()
            .filter_map(|id| after.iter().find(|t| &t.id == id))
            .map(|t| (t.id.as_str(), t))
            .collect();
        plan.gone = plan.fetch.iter().filter(|id| !loaded.contains_key(id.as_str())).cloned().collect();
        let relabeled: HashMap<&str, &Thread> =
            plan.relabeled.iter().map(|(t, _)| (t.id.as_str(), t)).collect();
        for (id, thread) in loaded.iter().chain(&relabeled) {
            assert_eq!(Some(*thread), after.iter().find(|t| t.id == *id), "the data of {id}");
        }
        let changed: HashSet<&str> = loaded.keys().chain(relabeled.keys()).copied().collect();
        settle(&plan, &listed, |id| {
            if changed.contains(id) {
                loaded.get(id).or(relabeled.get(id)).copied()
            } else {
                data.get(id).copied()
            }
        })
    }

    /// The inbox of the tests: "a" is newest. "c" has a sent reply that is newer than its
    /// inbox message, so the two orders differ for it.
    fn start() -> Vec<Thread> {
        mailbox(&[
            ("a", vec![mail("a1", 500, &["INBOX", "UNREAD"])]),
            ("b", vec![mail("b1", 400, &["INBOX"])]),
            ("c", vec![mail("c1", 200, &["INBOX"]), mail("c2", 300, &["SENT"])]),
            ("d", vec![mail("d1", 100, &["INBOX"])]),
            ("old", vec![mail("o1", 50, &["Label_1"])]),
        ])
    }

    /// Each case gives the list of a full sync, or asks for it. `certain` cases must not
    /// ask for it.
    fn check(name: &str, after: &[Thread], changes: Vec<Change>, have: &[&str], certain: bool) {
        for order in [Order::Newest, Order::NewestWithLabel] {
            let result = replay(&start(), after, changes.clone(), order, have);
            if certain {
                assert!(result.is_some(), "{name} {order:?}: the list must not load");
            }
            if let Some(list) = result {
                assert_eq!(list, full(after, "INBOX", order), "{name} {order:?}");
            }
        }
    }

    const ALL: &[&str] = &["a", "b", "c", "d"];

    #[test]
    fn a_history_sync_gives_the_list_of_a_full_sync() {
        let with = |change: &dyn Fn(&mut Vec<Thread>)| {
            let mut threads = start();
            change(&mut threads);
            threads
        };
        let thread = |threads: &mut Vec<Thread>, id: &str| threads.iter_mut().position(|t| t.id == id).unwrap();

        // New mail in a new thread.
        let after = with(&|t| t.push(Thread { id: "n".into(), messages: vec![mail("n1", 600, &["INBOX", "UNREAD"])] }));
        check("new thread", &after, vec![change("10", "n", "n1", Kind::Added)], ALL, true);

        // A reply in a thread of the list moves it to the top.
        let after = with(&|t| {
            let at = thread(t, "d");
            t[at].messages.push(mail("d2", 700, &["INBOX"]));
        });
        check("reply", &after, vec![change("10", "d", "d2", Kind::Added)], ALL, true);

        // Read, star and archive change the data, and send no request.
        let after = with(&|t| {
            let at = thread(t, "a");
            t[at].messages[0].label_ids = vec!["INBOX".into(), "STARRED".into()];
            t[at].messages[0].unread = false;
            let at = thread(t, "b");
            t[at].messages[0].label_ids.clear();
        });
        let changes = vec![
            change("10", "a", "a1", labels(&[], &["UNREAD"])),
            change("11", "a", "a1", labels(&["STARRED"], &[])),
            change("12", "b", "b1", labels(&[], &["INBOX"])),
        ];
        check("labels", &after, changes, ALL, true);

        // Trash and a delete take the thread out.
        let after = with(&|t| {
            let at = thread(t, "b");
            t[at].messages[0].label_ids.push("TRASH".into());
            let at = thread(t, "d");
            t.remove(at);
        });
        let changes = vec![
            change("10", "b", "b1", labels(&["TRASH"], &[])),
            change("11", "d", "d1", Kind::Deleted),
        ];
        check("trash and delete", &after, changes, ALL, true);

        // A mail that came and was archived in the same interval.
        let after = with(&|t| t.push(Thread { id: "n".into(), messages: vec![mail("n1", 600, &[])] }));
        let changes = vec![
            change("10", "n", "n1", Kind::Added),
            change("11", "n", "n1", labels(&[], &["INBOX"])),
        ];
        check("came and archived", &after, changes, ALL, true);

        // A label change of a row without data keeps the list.
        let after = with(&|t| {
            let at = thread(t, "d");
            t[at].messages[0].label_ids.push("STARRED".into());
        });
        check("row without data", &after, vec![change("10", "d", "d1", labels(&["STARRED"], &[]))], &["a", "b", "c"], true);

        // A sent reply: the two orders differ, so the list loads.
        let after = with(&|t| {
            let at = thread(t, "b");
            t[at].messages.push(mail("b2", 800, &["SENT"]));
        });
        check("sent reply", &after, vec![change("10", "b", "b2", Kind::Added)], ALL, false);
        assert!(replay(&start(), &after, vec![change("10", "b", "b2", Kind::Added)], Order::Newest, ALL).is_none());

        // An old thread comes back to the inbox: its place is not certain.
        let after = with(&|t| {
            let at = thread(t, "old");
            t[at].messages[0].label_ids.push("INBOX".into());
        });
        let changes = vec![change("10", "old", "o1", labels(&["INBOX"], &[]))];
        assert!(replay(&start(), &after, changes.clone(), Order::Newest, ALL).is_none());
        check("back to the inbox", &after, changes, ALL, false);

        // A new mail that is older than the top thread: its place is not certain.
        let after = with(&|t| t.push(Thread { id: "n".into(), messages: vec![mail("n1", 450, &["INBOX"])] }));
        check("late mail", &after, vec![change("10", "n", "n1", Kind::Added)], ALL, false);
    }

    #[gpui_kit::test]
    fn a_history_sync_applies_the_changes_and_moves_the_base(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let session = fax.gmail.clone().unwrap();
                fax.history.base = Some("5".into());
                // Archive "b": no request after the history.
                fax.sync(cx);
                assert_eq!(fax.run.as_ref().unwrap().history.start.as_deref(), Some("5"));
                let changes = Changes {
                    changes: vec![change("8", "b", "b-1", labels(&[], &["INBOX"]))],
                    history_id: "9".into(),
                };
                fax.take_changes(run(fax), &session, Ok(Some(changes)), cx);
                assert!(fax.run.is_none(), "the sync ended without a request");
                let ids: Vec<&str> = fax.listed.iter().map(|r| r.id.as_str()).collect();
                assert_eq!(ids, ["a", "c"]);
                assert_eq!(fax.history.base.as_deref(), Some("9"));
                assert_eq!(fax.poll.history_id, "9");

                // New mail: its thread loads, and goes to the top.
                fax.sync(cx);
                let changes = Changes {
                    changes: vec![change("10", "n", "n-1", Kind::Added)],
                    history_id: "11".into(),
                };
                fax.take_changes(run(fax), &session, Ok(Some(changes)), cx);
                assert_eq!(fax.run.as_ref().unwrap().wanted, Some(vec![("n".to_string(), false)]));
                let mut new: Fetched = fetched("n", "10", false);
                new.thread.messages[0].date += 1000;
                fax.take_piece(run(fax), &session, 1, vec![new], Ok(()), cx);
                assert!(fax.run.is_none());
                let ids: Vec<&str> = fax.listed.iter().map(|r| r.id.as_str()).collect();
                assert_eq!(ids, ["n", "a", "c"]);
                assert_eq!(fax.listed[0].history_id, "10");
                assert_eq!(fax.history.new_inbox, ["n"]);
                assert_eq!(fax.history.base.as_deref(), Some("11"));

                // A thread whose place is not certain: the sync asks for the list.
                fax.sync(cx);
                let changes = Changes {
                    changes: vec![change("12", "q", "q-1", labels(&["INBOX"], &[]))],
                    history_id: "13".into(),
                };
                fax.take_changes(run(fax), &session, Ok(Some(changes)), cx);
                let active = fax.run.as_ref().expect("the sync goes on with the list");
                assert!(active.history.start.is_none() && active.wanted.is_none());
                assert_eq!(active.history.known, "13");

                // Gmail has no history from the base on (HTTP 404): a full sync.
                fax.sync(cx);
                fax.take_changes(run(fax), &session, Ok(None), cx);
                assert!(fax.run.as_ref().unwrap().history.start.is_none());
            })
        })
        .unwrap();
    }

    /// New unread inbox mail in the thread "n", newer than each thread of the inbox.
    fn new_mail() -> Fetched {
        let mut new = fetched("n", "10", false);
        let message = &mut new.thread.messages[0];
        message.date += 1000;
        message.unread = true;
        message.label_ids = vec!["INBOX".into(), "UNREAD".into()];
        new
    }

    /// A history sync from the base "5" that finds the new mail of `new_mail`.
    fn sync_new_mail(fax: &mut crate::ui::Fax, cx: &mut gpui_kit::Context<crate::ui::Fax>) {
        let session = fax.gmail.clone().unwrap();
        fax.history.base = Some("5".into());
        fax.sync(cx);
        let changes = Changes {
            changes: vec![change("10", "n", "n-1", Kind::Added)],
            history_id: "11".into(),
        };
        fax.take_changes(run(fax), &session, Ok(Some(changes)), cx);
        fax.take_piece(run(fax), &session, 1, vec![new_mail()], Ok(()), cx);
        assert!(fax.run.is_none());
    }

    fn sent(fax: &crate::ui::Fax) -> Vec<String> {
        fax.notify.sent.iter().map(|note| note.id.clone()).collect()
    }

    #[gpui_kit::test]
    fn a_history_sync_of_the_inbox_notifies_once(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                // The first inbox sync of the session notifies nothing.
                fax.inbox_synced(true, cx);
                // The window is not active, so the open inbox notifies.
                sync_new_mail(fax, cx);
                assert_eq!(fax.listed[0].id, "n");
                assert_eq!(sent(fax), ["n"]);
                // The next sync finds no change and notifies nothing.
                fax.sync(cx);
                let session = fax.gmail.clone().unwrap();
                let changes = Changes { changes: Vec::new(), history_id: "11".into() };
                fax.take_changes(run(fax), &session, Ok(Some(changes)), cx);
                assert_eq!(sent(fax), ["n"]);
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn new_inbox_mail_in_another_view_notifies_once(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                fax.inbox_synced(true, cx);
                fax.set_view(crate::ui::View::Label("L1".into()), cx);
                fax.finish(None, cx);
                sync_new_mail(fax, cx);
                assert_eq!(fax.history.new_inbox, ["n"]);
                assert_eq!(sent(fax), ["n"]);
                // The inbox opens, and its sync lists the same mail: no second note.
                fax.set_view(crate::ui::View::Inbox, cx);
                let refs = vec![listed("n", "10"), listed("a", "1"), listed("b", "1"), listed("c", "1")];
                fax.set_listed(refs, vec![new_mail()], cx);
                fax.finish(None, cx);
                assert_eq!(fax.loaded, "INBOX");
                assert_eq!(sent(fax), ["n"]);
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn a_full_sync_sets_the_base_and_a_view_change_forgets_it(cx: &mut TestAppContext) {
        let (window, fax) = inbox(cx, false);
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                // No base: a full sync. The id that the check for new mail gave before it
                // is the base after it.
                fax.history.known = "20".into();
                fax.sync(cx);
                assert!(fax.run.as_ref().unwrap().history.start.is_none());
                fax.finish(None, cx);
                assert_eq!(fax.history.base.as_deref(), Some("20"));
                // All Mail and a search always use the full sync.
                fax.set_view(crate::ui::View::All, cx);
                assert!(fax.history.base.is_none());
                fax.history.base = Some("20".into());
                fax.sync(cx);
                assert!(fax.run.as_ref().unwrap().history.start.is_none());
                // A sign-out forgets the base.
                fax.sign_out(cx);
                assert!(fax.history.base.is_none() && fax.history.known.is_empty());
            })
        })
        .unwrap();
    }
}
