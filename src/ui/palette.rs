//! The search palette (`⌘K`). The threads in memory that match show at each key. After
//! a pause in typing, the same query goes to Gmail unchanged, and its results add to the
//! rows when they arrive. `↵` opens the highlighted thread, `⌘↵` opens the results view
//! of the query (`Search: <query>`), and Escape closes the palette. The operators show
//! as rows: all of them while the field is empty, and the operator or the values that
//! complete the last word while the user types. `Tab` or `↵` completes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::component::input::{IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::kbd;
use super::local_search::{self, Completion, GMAIL, Hit, Index, Query};
use super::{Fax, ThreadMeta, View, dot, icon, label_color, pill, short_date};
use crate::gmail::{Source, Thread, ThreadRef};
use crate::net::Tally;
use crate::theme::{self, Palette};

/// The pause in typing before the query goes to Gmail.
pub(super) const DEBOUNCE: Duration = Duration::from_millis(300);
/// The threads that one Gmail search asks for: `threads.list` costs 10 units, and each
/// result that is not in memory costs 40 more for its metadata.
const GMAIL_RESULTS: usize = 10;
/// Demo mode: the time that the demo search of Gmail takes.
const DEMO_DELAY: Duration = Duration::from_millis(800);
/// Rows that show without a scroll.
const ROWS: f32 = 6.;
const ROW_HEIGHT: Pixels = px(60.);

/// A thread that Gmail found: its id, and its data and history id when the app did
/// not have it in memory.
pub(super) type Found = (String, Option<(Thread, String)>);

/// The palette and the thread that it opened in a results view.
pub(super) struct State {
    open: Option<Finder>,
    /// The query and the thread that `↵` opened in the results view of the query. The
    /// thread stays in the list of that view, also when Gmail does not list it.
    pin: Option<(String, String)>,
    /// Demo mode: the time that the demo search of Gmail takes. A scene makes it long.
    pub demo_delay: Duration,
}

impl Default for State {
    fn default() -> Self {
        State {
            open: None,
            pin: None,
            demo_delay: DEMO_DELAY,
        }
    }
}

impl State {
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

/// The state of the Gmail part of a search.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Remote {
    /// No query.
    Idle,
    /// The query waits for the pause in typing, or for the answer of Gmail.
    Searching,
    /// Gmail gave this many threads.
    Done(usize),
    Failed(String),
}

pub(super) struct Finder {
    input: Entity<InputState>,
    index: Index,
    query: Query,
    text: String,
    /// The rows of the operators, above the rows of the threads.
    pub(super) completions: Vec<Completion>,
    pub(super) rows: Vec<Hit>,
    /// The highlighted row: a completion, or a thread after the completions.
    pub(super) highlight: usize,
    pub(super) remote: Remote,
    /// Counts the queries. An answer for an older query is dropped.
    generation: u64,
    /// The generation for the fetch workers, which stop when it changes.
    current: Arc<AtomicU64>,
    /// Threads that Gmail found and that are not in memory, with their history id.
    fetched: HashMap<String, (Thread, String)>,
    /// The element that had the focus before the palette opened.
    back: Option<FocusHandle>,
    scroll: ScrollHandle,
    _events: Subscription,
}

impl Fax {
    /// `⌘K`: open the palette, or close it when it is open. The result says if the key
    /// did something. In the composer and in the reply box, `⌘K` is the link key, so it
    /// goes to the editor. While a dialog is open, the palette does not open.
    pub(super) fn palette_key(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.palette.is_open() {
            self.close_palette(window, cx);
            return true;
        }
        let covered = self.compose.is_some()
            || self.reply.read(cx).page_focused(window)
            || self.dialog_open()
            || self.discard_asked();
        if covered || self.gmail.is_none() {
            return false;
        }
        self.open_palette(window, cx);
        true
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search mail…"));
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => this.palette_changed(cx),
                InputEvent::PressEnter { secondary: false, .. } => this.open_highlighted(window, cx),
                InputEvent::PressEnter { secondary: true, .. } => this.open_results(window, cx),
                _ => {}
            }
        });
        let names: HashMap<&str, &str> = self
            .user_labels
            .iter()
            .map(|label| (label.id.as_str(), label.name.as_str()))
            .collect();
        let local = self.threads.iter().chain(self.store.values().map(|stored| &stored.thread));
        let index = Index::new(local, &names);
        let back = window.focused(cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        let completions = local_search::complete("", &index);
        self.palette.open = Some(Finder {
            input,
            completions,
            index,
            query: Query::default(),
            text: String::new(),
            rows: Vec::new(),
            highlight: 0,
            remote: Remote::Idle,
            generation: 0,
            current: Arc::default(),
            fetched: HashMap::new(),
            back,
            scroll: ScrollHandle::new(),
            _events: events,
        });
        cx.notify();
    }

    /// Close the palette. The focus goes back to where it was.
    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(finder) = self.palette.open.take() else {
            return;
        };
        // The workers of a Gmail search stop.
        finder.current.store(0, Ordering::Relaxed);
        match finder.back {
            Some(back) => back.focus(window, cx),
            None => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    /// The text changed: the completions and the local rows show at once, and the Gmail
    /// search starts after the pause in typing.
    fn palette_changed(&mut self, cx: &mut Context<Self>) {
        let Some(finder) = &mut self.palette.open else {
            return;
        };
        let value = finder.input.read(cx).value();
        let completions = local_search::complete(&value, &finder.index);
        let text = value.trim().to_string();
        if text == finder.text && completions == finder.completions {
            return;
        }
        finder.completions = completions;
        let changed = text != finder.text;
        if changed {
            finder.query = Query::parse(&text);
            finder.rows = finder.index.search(&finder.query);
            finder.text = text;
        }
        // A word can start the name of an operator by chance ("invoice"), so `↵` opens
        // the first thread. The values of an operator ("from:") stay first.
        let values = !value.ends_with(char::is_whitespace)
            && value.split_whitespace().last().is_some_and(|word| word.contains(':'));
        finder.highlight = if values || finder.rows.is_empty() { 0 } else { finder.completions.len() };
        finder.scroll.scroll_to_item(finder.highlight);
        cx.notify();
        if !changed {
            return;
        }
        finder.generation += 1;
        finder.current.store(finder.generation, Ordering::Relaxed);
        finder.remote = if finder.query.is_empty() { Remote::Idle } else { Remote::Searching };
        cx.notify();
        if finder.remote == Remote::Idle {
            return;
        }
        let generation = finder.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.search_gmail(generation, cx)).ok();
        })
        .detach();
    }

    /// The query is the same after the pause: send it to Gmail. Demo mode searches the
    /// fixture after `demo_delay`, and sends no request.
    fn search_gmail(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(finder) = self.palette.open.as_ref().filter(|f| f.generation == generation) else {
            return;
        };
        let query = finder.text.clone();
        if let Some(fixture) = &self.fixture {
            let source = Source::Search(query.clone());
            let spam_trash = crate::gmail::query_places(&query)
                .iter()
                .any(|place| ["spam", "trash", "anywhere"].contains(&place.as_str()));
            let found: Vec<Found> = fixture
                .iter()
                .filter(|t| super::search::demo_matches(&source, t))
                .filter(|t| spam_trash || super::actions::in_view(t, &Source::All))
                .take(GMAIL_RESULTS)
                .map(|t| (t.id.clone(), Some((t.clone(), String::new()))))
                .collect();
            let delay = self.palette.demo_delay;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |this, cx| this.take_gmail(generation, Ok(found), cx)).ok();
            })
            .detach();
            return;
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        let known: HashSet<String> = self
            .threads
            .iter()
            .map(|t| t.id.clone())
            .chain(self.store.keys().cloned())
            .chain(finder.fetched.keys().cloned())
            .collect();
        let current = finder.current.clone();
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let tally = Tally::default();
                    let source = Source::Search(query);
                    let (refs, _) = gmail.thread_refs(&source, GMAIL_RESULTS, None, &tally)?;
                    let wanted: Vec<(&str, bool)> = refs
                        .iter()
                        .filter(|r| !known.contains(&r.id))
                        .map(|r| (r.id.as_str(), false))
                        .collect();
                    let is_current = || current.load(Ordering::Relaxed) == generation;
                    let (fetched, result) = gmail.threads(&wanted, &is_current, &tally);
                    result?;
                    let mut fetched: HashMap<String, (Thread, String)> = fetched
                        .into_iter()
                        .map(|f| (f.thread.id.clone(), (f.thread, f.history_id)))
                        .collect();
                    // Gmail's order. A thread in memory has no data here.
                    anyhow::Ok(
                        refs.into_iter()
                            .map(|r| {
                                let data = fetched.remove(&r.id);
                                (r.id, data)
                            })
                            .collect::<Vec<Found>>(),
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                // After a sign-out, the answer belongs to the old account.
                if this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    this.take_gmail(generation, result, cx);
                }
            })
            .ok();
        })
        .detach();
        if let Some(finder) = &mut self.palette.open {
            finder.remote = Remote::Searching;
        }
    }

    /// The answer of Gmail for the query of `generation`, in Gmail's order.
    pub(super) fn take_gmail(&mut self, generation: u64, result: anyhow::Result<Vec<Found>>, cx: &mut Context<Self>) {
        let threads = match result {
            Ok(threads) => threads,
            Err(error) => {
                if let Some(finder) = self.palette.open.as_mut().filter(|f| f.generation == generation) {
                    finder.remote = Remote::Failed(error.to_string());
                    cx.notify();
                }
                return;
            }
        };
        let ids: Vec<String> = threads.iter().map(|(id, _)| id.clone()).collect();
        let Some(finder) = self.palette.open.as_mut().filter(|f| f.generation == generation) else {
            return;
        };
        for (id, data) in threads {
            if let Some(data) = data {
                finder.fetched.insert(id, data);
            }
        }
        finder.remote = Remote::Done(ids.len());
        let hits: Vec<Hit> = ids
            .iter()
            .filter_map(|id| {
                Some(Hit {
                    id: id.clone(),
                    tier: GMAIL,
                    date: self.palette_thread(id)?.last().date,
                })
            })
            .collect();
        if let Some(finder) = &mut self.palette.open {
            local_search::merge(&mut finder.rows, hits);
        }
        cx.notify();
    }

    /// Scenes: the Gmail search of the open palette fails with `error`.
    pub(super) fn palette_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        if let Some(generation) = self.palette.open.as_ref().map(|f| f.generation) {
            self.take_gmail(generation, Err(error), cx);
        }
    }

    /// The data of a thread of the palette: from the open view, the store, or Gmail.
    fn palette_thread(&self, id: &str) -> Option<&Thread> {
        self.threads
            .iter()
            .find(|t| t.id == id)
            .or_else(|| self.store.get(id).map(|stored| &stored.thread))
            .or_else(|| Some(&self.palette.open.as_ref()?.fetched.get(id)?.0))
    }

    fn move_palette(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(finder) = &mut self.palette.open
            && let Some(last) = (finder.completions.len() + finder.rows.len()).checked_sub(1)
        {
            finder.highlight = finder.highlight.saturating_add_signed(delta).min(last);
            finder.scroll.scroll_to_item(finder.highlight);
            cx.notify();
        }
    }

    /// `↵`: open the highlighted thread. A thread of the open view opens in place. Any
    /// other thread opens in the results view of the query, as a click on a result does,
    /// and stays in its list. Escape on the list then goes back to the view before.
    fn open_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(finder) = &self.palette.open else {
            return;
        };
        if finder.highlight < finder.completions.len() {
            return self.complete_palette(finder.highlight, window, cx);
        }
        let row = finder.highlight - finder.completions.len();
        let Some(id) = finder.rows.get(row).map(|hit| hit.id.clone()) else {
            return;
        };
        // A sync took the thread out of memory after the search: Gmail lists it again
        // in the results, if it still matches.
        if self.palette_thread(&id).is_none() {
            return self.open_results(window, cx);
        }
        let text = finder.text.clone();
        let fetched = finder.fetched.get(&id).cloned();
        self.close_palette(window, cx);
        self.focus.focus(window, cx);
        if !self.threads.iter().any(|t| t.id == id) {
            if !matches!(self.view, View::Search(_)) {
                self.search.back = Some(self.view.clone());
            }
            self.palette.pin = Some((text.clone(), id.clone()));
            self.set_view(View::Search(text), cx);
            self.pin_thread(&id, fetched);
        }
        self.select(&id, window, cx);
    }

    /// `Tab`, or `↵` on a completion: put the completion `index` in place of the last
    /// word. The caret goes to the end, after the colon of an operator.
    fn complete_palette(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(finder) = &self.palette.open else {
            return;
        };
        let Some(completion) = finder.completions.get(index) else {
            return;
        };
        let input = finder.input.clone();
        let value = local_search::apply(&input.read(cx).value(), &completion.insert);
        // `set_value` sends no change event.
        input.update(cx, |input, cx| input.set_value(value, window, cx));
        self.palette_changed(cx);
    }

    /// Put the thread `id` at the top of the open view, when the view does not have it.
    fn pin_thread(&mut self, id: &str, fetched: Option<(Thread, String)>) {
        if self.threads.iter().any(|t| t.id == id) {
            return;
        }
        let (thread, meta) = match (self.store.remove(id), fetched) {
            (Some(stored), _) => (stored.thread, stored.meta),
            (None, Some((thread, history_id))) => (thread, ThreadMeta { history_id, bodies: false }),
            (None, None) => return,
        };
        self.listed.insert(
            0,
            ThreadRef {
                id: id.to_string(),
                history_id: meta.history_id.clone(),
            },
        );
        self.meta.insert(id.to_string(), meta);
        self.threads.insert(0, thread);
    }

    /// A new list of `source` keeps the pinned thread at its top. `listed` is the list
    /// that Gmail gave.
    pub(super) fn keep_pin(&self, source: &Source, listed: &mut Vec<ThreadRef>) {
        if let Some((query, id)) = &self.palette.pin
            && *source == Source::Search(query.clone())
            && !listed.iter().any(|r| &r.id == id)
        {
            listed.insert(
                0,
                ThreadRef {
                    id: id.clone(),
                    history_id: String::new(),
                },
            );
        }
    }

    /// Demo mode: the same as `keep_pin`, for the threads of the fixture.
    pub(super) fn keep_demo_pin(&self, source: &Source, threads: &mut Vec<Thread>) {
        let (Some((query, id)), Some(fixture)) = (&self.palette.pin, &self.fixture) else {
            return;
        };
        if *source == Source::Search(query.clone())
            && !threads.iter().any(|t| &t.id == id)
            && let Some(thread) = fixture.iter().find(|t| &t.id == id)
        {
            threads.insert(0, thread.clone());
        }
    }

    /// `⌘↵`: open the results view of the query.
    fn open_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.palette.open.as_ref().map(|f| f.text.clone()) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        self.close_palette(window, cx);
        self.focus.focus(window, cx);
        if !matches!(self.view, View::Search(_)) {
            self.search.back = Some(self.view.clone());
        }
        if self.view == View::Search(text.clone()) {
            return self.sync(cx);
        }
        self.set_view(View::Search(text), cx);
    }

    /// The line below the rows: the state of the Gmail search and the keys.
    fn palette_state(&self, finder: &Finder, p: Palette) -> Div {
        let (text, color): (SharedString, Hsla) = match &finder.remote {
            Remote::Idle => ("Type to search mail".into(), p.text_tertiary),
            Remote::Searching => ("Searching Gmail…".into(), p.text_tertiary),
            Remote::Done(0) => ("No results from Gmail".into(), p.text_tertiary),
            Remote::Done(1) => ("1 result from Gmail".into(), p.text_tertiary),
            Remote::Done(count) => (format!("{count} results from Gmail").into(), p.text_tertiary),
            Remote::Failed(error) => (format!("Gmail: {error}").into(), p.destructive_text),
        };
        let completing = finder.highlight < finder.completions.len();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .px(px(16.))
            .border_t_1()
            .border_color(p.border)
            .text_size(theme::TEXT_MINI)
            .child(div().flex_1().min_w_0().truncate().text_color(color).child(text))
            .when(!completing && !finder.completions.is_empty(), |line| {
                line.child(kbd("Tab", p)).child(div().text_color(p.text_tertiary).child("Complete"))
            })
            .when(completing || !finder.rows.is_empty(), |line| {
                line.child(kbd("↵", p))
                    .child(div().text_color(p.text_tertiary).child(if completing { "Complete" } else { "Open" }))
            })
            .when(!finder.text.is_empty(), |line| {
                line.child(kbd("⌘↵", p)).child(div().text_color(p.text_tertiary).child("All results"))
            })
    }

    /// The row of a completion: the operator, what it does, and an example.
    fn palette_completion(&self, index: usize, completion: &Completion, finder: &Finder, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(SharedString::from(format!("palette-complete-{index}")))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(32.))
            .px(px(12.))
            .mx(px(4.))
            .rounded(theme::RADIUS_6)
            .cursor_pointer()
            .text_size(theme::TEXT_SMALL)
            .when(index == finder.highlight, |row| row.bg(p.selected))
            .hover(|style| style.bg(p.hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(finder) = &mut this.palette.open {
                    finder.highlight = index;
                }
                this.complete_palette(index, window, cx);
            }))
            .child(icon("list-filter", p.text_tertiary).size(px(14.)))
            .child(
                div()
                    .flex_none()
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .text_color(p.text)
                    .child(completion.insert.trim_end().to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.text_tertiary)
                    .child(completion.detail.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(theme::TEXT_MINI)
                    .text_color(p.text_tertiary)
                    .child(completion.example),
            )
            .test_support()
            .into_any_element()
    }

    /// The row of a thread. `index` counts the rows of the completions too.
    fn palette_row(&self, index: usize, hit: &Hit, finder: &Finder, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let thread = self.palette_thread(&hit.id)?;
        let last = thread.last();
        let unread = thread.unread();
        let sender = if last.from_name.is_empty() {
            last.from_email.clone()
        } else {
            last.from_name.clone()
        };
        let labels = thread
            .messages
            .iter()
            .flat_map(|m| &m.label_ids)
            .collect::<HashSet<_>>()
            .into_iter()
            .filter_map(|id| self.label(id))
            .take(2)
            .map(|label| pill(label.name.clone(), label_color(label, p), p).text_color(p.text_tertiary))
            .collect::<Vec<_>>();
        let query = &finder.query;
        let words: Vec<&String> = query.words.iter().collect();
        let sender_words: Vec<&String> = query.words.iter().chain(&query.from).collect();
        let subject_words: Vec<&String> = query.words.iter().chain(&query.subject).collect();
        Some(
            div()
                .id(SharedString::from(format!("palette-{}", hit.id)))
                .flex()
                .flex_none()
                .flex_col()
                .justify_center()
                .h(ROW_HEIGHT)
                .px(px(12.))
                .mx(px(4.))
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .when(index == finder.highlight, |row| row.bg(p.selected))
                .hover(|style| style.bg(p.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(finder) = &mut this.palette.open {
                        finder.highlight = index;
                    }
                    this.open_highlighted(window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(theme::TEXT_SMALL)
                        .child(dot(if unread { p.brand } else { gpui_kit::transparent_black() }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text)
                                .font_weight(if unread { theme::WEIGHT_SEMIBOLD } else { theme::WEIGHT_MEDIUM })
                                .child(marked(sender, &sender_words, p)),
                        )
                        .when(thread.starred(), |line| line.child(icon("star-fill", p.yellow).size(px(12.))))
                        .when(thread.has_attachment(), |line| {
                            line.child(icon("paperclip", p.text_tertiary).size(px(12.)))
                        })
                        .child(
                            div()
                                .flex_none()
                                .text_size(theme::TEXT_MINI)
                                .text_color(p.text_tertiary)
                                .child(short_date(last.date)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl_4()
                        .text_size(theme::TEXT_SMALL)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text_secondary)
                                .child(marked(last.subject.clone(), &subject_words, p)),
                        )
                        .children(labels),
                )
                .child(
                    div()
                        .pl_4()
                        .truncate()
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_tertiary)
                        .child(marked(local_search::excerpt(thread, query), &words, p)),
                )
                .test_support()
                .into_any_element(),
        )
    }

    /// The operators of the query that the local search applies, as chips. The field
    /// cannot style a part of its text, so the chips show below it.
    fn palette_tokens(&self, finder: &Finder, p: Palette) -> Option<Div> {
        let tokens = &finder.query.tokens;
        (!tokens.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .px(px(16.))
                .py(px(8.))
                .border_b_1()
                .border_color(p.border)
                .text_size(theme::TEXT_MINI)
                .child(icon("list-filter", p.text_tertiary).size(px(12.)))
                .children(tokens.iter().map(|(key, value)| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h_5()
                        .px_2()
                        .rounded_full()
                        .border_1()
                        .border_color(p.border_strong)
                        .child(div().text_color(p.text_tertiary).child(format!("{key}:")))
                        .child(div().text_color(p.text).child(value.clone()))
                }))
        })
    }

    /// The palette, in the style of the label picker. The web view is hidden while it
    /// shows, because GPUI cannot draw above it.
    pub(super) fn render_palette(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let finder = self.palette.open.as_ref()?;
        let offset = finder.completions.len();
        let mut rows: Vec<AnyElement> = finder
            .completions
            .iter()
            .enumerate()
            .map(|(index, completion)| self.palette_completion(index, completion, finder, p, cx))
            .collect();
        rows.extend(
            finder
                .rows
                .iter()
                .enumerate()
                .filter_map(|(index, hit)| self.palette_row(offset + index, hit, finder, p, cx)),
        );
        let empty = match (&finder.remote, finder.query.gmail_only) {
            _ if rows.len() > offset || finder.query.is_empty() => None,
            (Remote::Done(_), _) => Some("No conversations match this search"),
            // The note above the list says it.
            (_, true) => None,
            _ => Some("No loaded conversation matches"),
        };
        let list = div()
            .id("palette-list")
            .flex()
            .flex_col()
            .when(!rows.is_empty() || empty.is_some(), |list| list.py(px(4.)))
            .max_h(ROW_HEIGHT * ROWS + px(8.))
            .overflow_y_scroll()
            .track_scroll(&finder.scroll)
            .children(rows)
            .children(empty.map(|text| {
                div()
                    .h(px(40.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .text_color(p.text_tertiary)
                    .child(text)
            }));
        let dialog = div()
            .id("palette")
            .flex()
            .flex_col()
            .w(px(600.))
            .h_auto()
            .rounded(theme::RADIUS_16)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_palette(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_palette(1, cx)))
            .on_action(cx.listener(|this, _: &IndentInline, window, cx| {
                let Some(finder) = &this.palette.open else {
                    return;
                };
                if finder.completions.is_empty() {
                    return cx.propagate();
                }
                let index = if finder.highlight < finder.completions.len() { finder.highlight } else { 0 };
                this.complete_palette(index, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let keystroke = &event.keystroke;
                let control = keystroke.modifiers.control && !keystroke.modifiers.platform;
                match keystroke.key.as_str() {
                    "n" if control => this.move_palette(1, cx),
                    "p" if control => this.move_palette(-1, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(44.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(icon("search", p.text_tertiary))
                    .child(
                        div().flex_1().child(
                            Input::new(&finder.input)
                                .appearance(false)
                                .px_0()
                                .text_size(theme::TEXT_REGULAR),
                        ),
                    )
                    .child(kbd("Esc", p)),
            )
            .children(self.palette_tokens(finder, p))
            .children(finder.text.is_empty().then(|| {
                div()
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .px(px(16.))
                    .pt(px(4.))
                    .text_size(theme::TEXT_MINI)
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .text_color(p.text_tertiary)
                    .child("Filters")
            }))
            .when(finder.query.gmail_only, |dialog| {
                dialog.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(32.))
                        .px(px(16.))
                        .border_b_1()
                        .border_color(p.border)
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_tertiary)
                        .child(icon("info", p.text_tertiary).size(px(12.)))
                        .child("Gmail only: Fax cannot check an operator of this search in loaded mail"),
                )
            })
            .child(list)
            .child(self.palette_state(finder, p));
        Some(
            div()
                .id("palette-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(96.))
                .bg(p.scrim_subtle)
                .on_click(cx.listener(|this, _, window, cx| this.close_palette(window, cx)))
                .child(dialog),
        )
    }
}

/// `text` with a mark on each word that a word of `query` starts.
fn marked(text: impl Into<SharedString>, query: &[&String], p: Palette) -> StyledText {
    let text: SharedString = text.into();
    let style = HighlightStyle {
        color: Some(p.text),
        background_color: Some(p.accent),
        ..HighlightStyle::default()
    };
    let marks = local_search::marks(&text, query).into_iter().map(|range| (range, style)).collect::<Vec<_>>();
    StyledText::new(text).with_highlights(marks)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, WindowAppearance, WindowOptions};

    use super::{DEBOUNCE, Remote};
    use crate::gmail::Source;
    use crate::ui::scenes::find;
    use crate::ui::{Fax, View};

    fn demo(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Fax>) {
        let scene = find("inbox").unwrap();
        let (window, fax) = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(WindowAppearance::Dark, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Fax::demo(scene, None, window, cx))
            })
            .unwrap()
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            fax.update(cx, |fax, cx| fax.focus.focus(window, cx));
        })
        .unwrap();
        (window, fax)
    }

    fn keys(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &str) {
        for key in keys.split(' ') {
            cx.update_window(window, |_, window, cx| window.press(key, cx)).unwrap();
        }
    }

    fn typed(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
        cx.update_window(window, |_, window, cx| window.input(text, cx)).unwrap();
    }

    fn wait(cx: &mut TestAppContext, time: Duration) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    /// The ids of the rows, the highlighted row and the state of the Gmail search.
    fn rows(cx: &mut TestAppContext, fax: &Entity<Fax>) -> (Vec<String>, usize, Remote) {
        cx.read(|cx| {
            let finder = fax.read(cx).palette.open.as_ref().expect("the palette is open");
            let ids = finder.rows.iter().map(|hit| hit.id.clone()).collect();
            (ids, finder.highlight, finder.remote.clone())
        })
    }

    #[gpui_kit::test]
    fn local_rows_show_at_once_and_gmail_rows_add_after_the_pause(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        assert_eq!(rows(cx, &fax), (vec![], 0, Remote::Idle));
        typed(cx, window, "halden");
        // The local rows show with no wait: the sender match first.
        assert_eq!(rows(cx, &fax), (vec!["club".into(), "contract".into()], 0, Remote::Searching));
        // The user moves to the second row before Gmail answers.
        keys(cx, window, "down");
        wait(cx, DEBOUNCE + Duration::from_millis(100));
        assert_eq!(rows(cx, &fax).2, Remote::Searching);
        wait(cx, super::DEMO_DELAY);
        // The archived thread comes from "Gmail". No duplicate, no row moves, and the
        // selected row stays under the cursor.
        assert_eq!(
            rows(cx, &fax),
            (vec!["club".into(), "contract".into(), "kickoff".into()], 1, Remote::Done(3))
        );
        cx.read(|cx| assert!(!fax.read(cx).store.contains_key("kickoff"), "Gmail data stays in the palette"));
    }

    #[gpui_kit::test]
    fn gmail_waits_for_a_pause_and_drops_the_answer_of_an_old_query(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "hal");
        wait(cx, DEBOUNCE - Duration::from_millis(100));
        // Another key before the pause ends: the first query never goes to Gmail.
        typed(cx, window, "den");
        wait(cx, DEBOUNCE - Duration::from_millis(100));
        let generation = cx.read(|cx| fax.read(cx).palette.open.as_ref().unwrap().generation);
        // The search of "halden" runs. The user types again before it answers.
        wait(cx, Duration::from_millis(200));
        typed(cx, window, " kickoff");
        wait(cx, super::DEMO_DELAY);
        // The old answer came and was dropped. The new query waits for its own answer.
        assert_eq!(rows(cx, &fax), (vec![], 0, Remote::Searching));
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| fax.take_gmail(generation, Err(anyhow::anyhow!("late")), cx))
        })
        .unwrap();
        assert_eq!(rows(cx, &fax).2, Remote::Searching);
        wait(cx, DEBOUNCE + super::DEMO_DELAY);
        assert_eq!(rows(cx, &fax), (vec!["kickoff".into()], 0, Remote::Done(1)));
    }

    #[gpui_kit::test]
    fn arrows_and_control_keys_move_and_escape_gives_the_focus_back(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        // The palette opens from the search field, and the focus goes back to it.
        keys(cx, window, "/");
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden");
        wait(cx, DEBOUNCE + super::DEMO_DELAY);
        assert_eq!(rows(cx, &fax).0.len(), 3);
        keys(cx, window, "down ctrl-n");
        assert_eq!(rows(cx, &fax).1, 2);
        // The last row is the end.
        keys(cx, window, "ctrl-n");
        assert_eq!(rows(cx, &fax).1, 2);
        keys(cx, window, "ctrl-p up up");
        assert_eq!(rows(cx, &fax).1, 0);
        keys(cx, window, "escape");
        cx.update_window(window, |_, window, cx| {
            let fax = fax.read(cx);
            assert!(!fax.palette.is_open());
            assert!(fax.search.is_open());
            assert!(!fax.focus.is_focused(window), "the search field has the focus again");
        })
        .unwrap();
        // `⌘K` toggles the palette. A second `⌘K` closes it.
        keys(cx, window, "cmd-k cmd-k");
        cx.read(|cx| assert!(!fax.read(cx).palette.is_open()));
    }

    fn query(cx: &mut TestAppContext, fax: &Entity<Fax>) -> String {
        cx.read(|cx| fax.read(cx).palette.open.as_ref().unwrap().input.read(cx).value().to_string())
    }

    #[gpui_kit::test]
    fn backspace_and_left_edit_the_query(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden");
        keys(cx, window, "backspace left");
        typed(cx, window, "X");
        assert_eq!(query(cx, &fax), "haldXe");
    }

    #[gpui_kit::test]
    fn enter_opens_a_thread_of_the_view_in_place(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden");
        keys(cx, window, "down enter");
        cx.update_window(window, |_, window, cx| {
            let fax = fax.read(cx);
            assert!(!fax.palette.is_open());
            assert!(fax.view == View::Inbox);
            assert_eq!(fax.selected.as_deref(), Some("contract"));
            assert!(fax.focus.is_focused(window));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn enter_opens_another_thread_in_the_results_and_escape_goes_back(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden");
        wait(cx, DEBOUNCE + super::DEMO_DELAY);
        keys(cx, window, "down down enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.view == View::Search("halden".into()));
            assert_eq!(fax.selected.as_deref(), Some("kickoff"));
            assert!(fax.selected_thread().is_some());
        });
        // A sync keeps the thread in the results.
        cx.update_window(window, |_, _, cx| fax.update(cx, |fax, cx| fax.sync(cx))).unwrap();
        cx.read(|cx| assert_eq!(fax.read(cx).selected.as_deref(), Some("kickoff")));
        keys(cx, window, "escape");
        cx.read(|cx| assert!(fax.read(cx).view == View::Inbox));
    }

    #[gpui_kit::test]
    fn a_prefix_match_that_gmail_does_not_list_stays_pinned(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        // Move the contract out of the open view, so that only the store has it.
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| fax.set_view(View::Label("SENT".into()), cx))
        })
        .unwrap();
        keys(cx, window, "cmd-k");
        // "paym" is the start of "payment": a local match. Enter opens it before the
        // demo search of Gmail answers.
        typed(cx, window, "paym");
        assert_eq!(rows(cx, &fax).0, ["contract"]);
        keys(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.view == View::Search("paym".into()));
            assert_eq!(fax.selected.as_deref(), Some("contract"));
            assert!(fax.search.back == Some(View::Label("SENT".into())));
        });
        // Gmail does not list the thread now. A sync keeps it at the top of the results.
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                for thread in fax.fixture.as_mut().unwrap() {
                    for message in &mut thread.messages {
                        message.body = message.body.replace("payment", "money");
                    }
                }
                fax.sync(cx);
                assert_eq!(crate::ui::test_support::ids(fax), ["contract"]);
                assert_eq!(fax.selected.as_deref(), Some("contract"));
                // The same for a list of Gmail, and only in the view of the query.
                let mut listed = Vec::new();
                fax.keep_pin(&Source::Search("paym".into()), &mut listed);
                assert_eq!(listed.len(), 1);
                let mut other = Vec::new();
                fax.keep_pin(&Source::Search("pay".into()), &mut other);
                assert!(other.is_empty());
            })
        })
        .unwrap();
    }

    /// The text of the field and the inserts of the completions.
    fn field(cx: &mut TestAppContext, fax: &Entity<Fax>) -> (String, Vec<String>) {
        cx.read(|cx| {
            let finder = fax.read(cx).palette.open.as_ref().expect("the palette is open");
            let completions = finder.completions.iter().map(|c| c.insert.clone()).collect();
            (finder.input.read(cx).value().to_string(), completions)
        })
    }

    #[gpui_kit::test]
    fn the_empty_palette_shows_the_operators_and_enter_puts_one_in_the_field(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        assert_eq!(field(cx, &fax).1.len(), super::local_search::OPERATORS.len());
        keys(cx, window, "down enter");
        cx.read(|cx| assert!(fax.read(cx).palette.is_open()));
        // The caret is after the colon: the next key types the value.
        typed(cx, window, "maya");
        let (text, completions) = field(cx, &fax);
        assert_eq!(text, "to:maya");
        assert_eq!(completions, ["to:maya.okafor@example.com "]);
        // "to:maya" is not complete: it already filters the threads.
        assert!(!rows(cx, &fax).0.is_empty());
    }

    /// Type `text`. An operator row is first, and the first thread has the highlight.
    /// Enter opens that thread.
    fn enter_opens_the_first_thread(cx: &mut TestAppContext, text: &str) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, text);
        let (ids, highlight, _) = rows(cx, &fax);
        let completions = field(cx, &fax).1;
        assert!(!completions.is_empty());
        assert!(!ids.is_empty());
        assert_eq!(highlight, completions.len());
        keys(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.palette.is_open());
            assert_eq!(fax.selected.as_deref(), Some(ids[0].as_str()));
        });
    }

    #[gpui_kit::test]
    fn enter_opens_the_thread_while_invoice_is_typed(cx: &mut TestAppContext) {
        // "in" is the start of "invoice" and the name of `in:`.
        enter_opens_the_first_thread(cx, "in");
    }

    #[gpui_kit::test]
    fn enter_opens_the_thread_after_workshop_in(cx: &mut TestAppContext) {
        enter_opens_the_first_thread(cx, "workshop in");
    }

    #[gpui_kit::test]
    fn tab_completes_the_operator_row_that_has_no_highlight(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "workshop in");
        keys(cx, window, "tab");
        assert_eq!(field(cx, &fax).0, "workshop in:");
    }

    #[gpui_kit::test]
    fn up_then_enter_completes_the_operator_row(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "workshop in");
        keys(cx, window, "up enter");
        assert_eq!(field(cx, &fax).0, "workshop in:");
        cx.read(|cx| assert!(fax.read(cx).palette.is_open()));
    }

    #[gpui_kit::test]
    fn tab_completes_the_last_word_and_the_mail_rows_stay(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden");
        let mail = rows(cx, &fax).0;
        typed(cx, window, " ha");
        // The operator is the first row. The rows of the threads follow it.
        assert_eq!(field(cx, &fax).1, ["has:attachment"]);
        // Tab completes the operator row, also when a thread has the highlight.
        let (ids, highlight, _) = rows(cx, &fax);
        assert_eq!(highlight, if ids.is_empty() { 0 } else { 1 });
        keys(cx, window, "tab");
        let (text, completions) = field(cx, &fax);
        assert_eq!(text, "halden has:attachment");
        assert!(completions.is_empty());
        // The operator applies: it is a chip, and fewer threads match.
        cx.read(|cx| {
            let finder = fax.read(cx).palette.open.as_ref().unwrap();
            assert_eq!(finder.query.tokens, [("has".to_string(), "attachment".to_string())]);
            assert!(finder.rows.len() <= mail.len());
        });
        // A value completes with Enter, and a space follows it.
        typed(cx, window, " from:hal");
        assert_eq!(field(cx, &fax).1, ["from:club@example.com "]);
        keys(cx, window, "enter");
        assert_eq!(field(cx, &fax).0, "halden has:attachment from:club@example.com ");
        cx.read(|cx| assert!(fax.read(cx).palette.is_open()));
    }

    #[gpui_kit::test]
    fn cmd_enter_opens_the_results_view(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "from:maya");
        keys(cx, window, "cmd-enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.palette.is_open());
            assert!(fax.view == View::Search("from:maya".into()));
        });
    }

    #[gpui_kit::test]
    fn an_operator_that_local_data_cannot_answer_shows_gmail_rows_only(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden newer_than:7d");
        assert_eq!(rows(cx, &fax), (vec![], 0, Remote::Searching));
        cx.read(|cx| assert!(fax.read(cx).palette.open.as_ref().unwrap().query.gmail_only));
    }

    #[gpui_kit::test]
    fn a_scroll_over_the_rows_keeps_the_palette_working(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden");
        wait(cx, DEBOUNCE + super::DEMO_DELAY);
        let delta = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-400.)));
        cx.update_window(window, |_, window, cx| {
            window.scroll(gpui_kit::SharedString::from("palette-club"), delta, cx)
        })
        .unwrap();
        cx.run_until_parked();
        keys(cx, window, "down");
        assert_eq!(rows(cx, &fax).1, 1);
    }

    #[gpui_kit::test]
    fn cmd_k_opens_the_palette_with_the_app_menu(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        cx.update(crate::menu::set);
        keys(cx, window, "cmd-k");
        cx.read(|cx| assert!(fax.read(cx).palette.is_open()));
        keys(cx, window, "escape c");
        cx.run_until_parked();
        keys(cx, window, "cmd-k");
        cx.read(|cx| assert!(!fax.read(cx).palette.is_open()));
    }

    #[gpui_kit::test]
    fn the_palette_and_the_feedback_dialog_never_show_together(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        // The feedback dialog closes the palette.
        keys(cx, window, "cmd-k");
        keys(cx, window, "cmd-shift-i");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.palette.is_open());
            assert!(fax.feedback.is_open());
        });
        // The palette does not open over the feedback dialog.
        keys(cx, window, "cmd-k");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.palette.is_open());
            assert!(fax.feedback.is_open());
        });
    }

    #[gpui_kit::test]
    fn a_sync_below_the_palette_keeps_its_query_highlight_and_rows(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden");
        wait(cx, DEBOUNCE + super::DEMO_DELAY);
        keys(cx, window, "down");
        let before = rows(cx, &fax);
        assert_eq!(before.0[before.1], "contract");
        // A new thread arrives at the top of the inbox, so each thread moves down.
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, cx| {
                let fixture = fax.fixture.as_mut().unwrap();
                let mut thread = fixture.iter().find(|t| t.id == "contract").unwrap().clone();
                thread.id = "new".into();
                for message in &mut thread.messages {
                    message.date += 1;
                    message.subject = "A new thread".into();
                }
                fixture.insert(0, thread);
                fax.sync(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(crate::ui::test_support::ids(fax.read(cx))[0], "new"));
        assert_eq!(rows(cx, &fax), before);
        assert_eq!(field(cx, &fax).0, "halden");
        keys(cx, window, "enter");
        cx.read(|cx| assert_eq!(fax.read(cx).selected.as_deref(), Some("contract")));
    }

    #[gpui_kit::test]
    fn enter_on_a_thread_that_left_memory_opens_the_results(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "cmd-k");
        typed(cx, window, "halden");
        keys(cx, window, "down");
        assert_eq!(rows(cx, &fax).0[1], "contract");
        cx.update_window(window, |_, _, cx| {
            fax.update(cx, |fax, _| {
                fax.threads.retain(|t| t.id != "contract");
                fax.store.remove("contract");
            })
        })
        .unwrap();
        keys(cx, window, "enter");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(!fax.palette.is_open());
            assert!(fax.view == View::Search("halden".into()));
            assert!(fax.palette.pin.is_none());
        });
    }

    #[gpui_kit::test]
    fn cmd_k_does_not_open_over_the_composer(cx: &mut TestAppContext) {
        let (window, fax) = demo(cx);
        keys(cx, window, "c");
        cx.run_until_parked();
        keys(cx, window, "cmd-k");
        cx.read(|cx| {
            let fax = fax.read(cx);
            assert!(fax.compose.is_some());
            assert!(!fax.palette.is_open());
        });
    }
}
