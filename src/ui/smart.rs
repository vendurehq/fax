//! Smart filters in the app: a view for each filter, the editor, "more like this"
//! (`m`) and "not this" (`n`). Jev answers the questions of the filters in the
//! triage request of each mail of the first inbox page. See `crate::smart`.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::kbd;
use super::label_edit::{Apply, check_name};
use super::{
    Change, Fax, View, dot, icon, icon_button, label_color, pill, primary_button, with_tip,
};
use crate::gmail::{self, Gmail, Thread};
use crate::smart::{
    Act, Actions, Answer, Example, ExampleText, MATCH, Mode, SmartFilter, SmartStore, Texts,
    changes, decide, effective, known_sender,
};
use crate::smart_suggest::{Sender, common_sender, gmail_filter};
use crate::theme::{self, Palette};

const ROW_HEIGHT: Pixels = px(32.);

#[derive(Default)]
pub(super) struct Smart {
    pub(super) store: SmartStore,
    /// The texts of the examples that loaded in this session, by message id.
    pub(super) texts: Arc<Texts>,
    /// The texts of examples load.
    pub(super) loading: bool,
    pub(super) editor: Option<Editor>,
    picker: Option<Picker>,
    /// The changes that the filters made in Gmail.
    pub(super) log: crate::smart_log::Log,
    /// Demo mode and the tests: the Gmail filters that Fax made in this session.
    pub(super) created: Vec<crate::filters::Filter>,
    /// The log shows, with this entry highlighted.
    pub(super) log_view: Option<usize>,
    /// Sync across Macs (`⇧Y`).
    pub(super) sync: super::smart_sync::SyncPanel,
}

impl Smart {
    /// A dialog covers the window, so the web view must hide.
    pub(super) fn covers(&self) -> bool {
        self.editor.is_some()
            || self.picker.is_some()
            || self.log_view.is_some()
            || self.sync.view.is_some()
    }

    pub(super) fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    /// The filters that go to Jev now: active, with the text of each example.
    pub(super) fn ready(&self) -> Vec<SmartFilter> {
        self.store
            .active()
            .filter(|f| f.ready(&self.texts))
            .cloned()
            .collect()
    }
}

/// "More like this": the filters, and a new filter, for the open thread.
struct Picker {
    thread: String,
    highlight: usize,
}

pub(super) struct Editor {
    /// `None` for a new filter.
    id: Option<u32>,
    name: Entity<InputState>,
    pub(super) description: Entity<TextareaState>,
    pub(super) mode: Mode,
    pub(super) label: Option<String>,
    pub(super) star: bool,
    pub(super) skip_inbox: bool,
    pub(super) mark_read: bool,
    pub(super) examples: Vec<Example>,
    /// The first click on Delete asks, the second deletes.
    confirm_delete: bool,
    _events: Vec<Subscription>,
}

impl Fax {
    /// The answer of the filter `id` for the newest message of `thread`, of any revision.
    pub(super) fn smart_answer(&self, id: u32, thread: &Thread) -> Option<Answer> {
        self.cache
            .answers(&thread.id, &thread.last().id)?
            .get(&id)
            .copied()
    }

    /// The thread matches the filter `id`.
    pub(super) fn smart_match(&self, id: u32, thread: &Thread) -> bool {
        self.smart_answer(id, thread)
            .is_some_and(|answer| answer.probability >= MATCH)
    }

    pub(super) fn filter_name(&self, id: u32) -> SharedString {
        self.smart
            .store
            .get(id)
            .map(|f| f.name.clone().into())
            .unwrap_or_default()
    }

    /// The filters of a thread that need an answer of Jev: the answer is missing or
    /// out of date.
    pub(super) fn smart_wanted(&self, thread: &Thread, ready: &[SmartFilter]) -> Vec<SmartFilter> {
        ready
            .iter()
            .filter(|f| {
                !self
                    .smart_answer(f.id, thread)
                    .is_some_and(|a| f.current(&a))
            })
            .cloned()
            .collect()
    }

    /// A filter changed: save it, load the texts of new examples, ask Jev again,
    /// and sync it when sync is on.
    pub(super) fn smart_changed(&mut self, cx: &mut Context<Self>) {
        self.smart.store.save();
        self.sync_smart(cx);
        self.load_examples(cx);
        if self.fixture.is_some() && self.jev_key().is_some() {
            self.demo_answers(cx);
        } else {
            self.triage_unsorted(cx);
        }
        cx.notify();
    }

    /// Load the texts of the examples that this session does not have. Each one is a
    /// `messages.get` (60 units) under the budget of background work. Demo mode takes
    /// them from the fixture. Without a Jev key, the filters send no request.
    pub(super) fn load_examples(&mut self, cx: &mut Context<Self>) {
        if self.jev_key().is_none() {
            return;
        }
        let missing: Vec<String> = self
            .smart
            .store
            .active()
            .flat_map(|f| &f.examples)
            .map(|e| e.message_id.clone())
            .filter(|id| !self.smart.texts.contains_key(id))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if missing.is_empty() || self.smart.loading {
            return;
        }
        if let Some(fixture) = &self.fixture {
            let mut texts = (*self.smart.texts).clone();
            for message in fixture.iter().flat_map(|t| &t.messages) {
                if missing.contains(&message.id) {
                    texts.insert(message.id.clone(), ExampleText::of(message));
                }
            }
            self.smart.texts = Arc::new(texts);
            return;
        }
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        self.smart.loading = true;
        cx.spawn(async move |this, cx| {
            let session = gmail.clone();
            let loaded = cx
                .background_executor()
                .spawn(async move { fetch_examples(&gmail, &missing) })
                .await;
            this.update(cx, |this, cx| {
                if !this
                    .gmail
                    .as_ref()
                    .is_some_and(|g| Arc::ptr_eq(g, &session))
                {
                    return;
                }
                this.smart.loading = false;
                let (texts, failed) = loaded;
                let mut all = (*this.smart.texts).clone();
                all.extend(texts);
                this.smart.texts = Arc::new(all);
                if failed > 0 {
                    eprintln!("fax: smart filter examples not loaded: {failed}");
                    this.set_status(
                        format!("{failed} examples of smart filters did not load"),
                        cx,
                    );
                }
                this.triage_unsorted(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Take the answers of Jev for a thread. `acted` are the filters whose actions
    /// Fax did.
    pub(super) fn take_answers(&mut self, thread: &Thread, asked: &super::Asked) {
        for (id, revision) in &asked.revisions {
            let probability = asked.answers.get(id).copied().unwrap_or(0.0);
            let answer = Answer {
                revision: *revision,
                probability,
                acted: asked.acted.contains(id),
            };
            self.cache
                .set_answer(&thread.id, &thread.last().id, *id, answer);
        }
    }

    /// Do the actions of a filter that the user turned on, or whose actions changed,
    /// for its matches that have no action yet.
    fn act_on_matches(&mut self, id: u32, cx: &mut Context<Self>) {
        let Some(filter) = self.smart.store.get(id).cloned() else {
            return;
        };
        let removed = self.removed.lock().unwrap().clone();
        let first: HashSet<&str> = self
            .listed
            .iter()
            .take(gmail::PAGE_SIZE)
            .map(|r| r.id.as_str())
            .collect();
        let due: Vec<(Thread, Answer)> = self
            .threads
            .iter()
            .filter(|t| first.contains(t.id.as_str()) && !removed.contains(&t.id))
            .filter(|t| !t.only_drafts())
            .filter_map(|t| Some((t.clone(), self.smart_answer(id, t)?)))
            .filter(|(_, a)| a.probability >= MATCH && !a.acted)
            .collect();
        for (thread, answer) in due {
            self.do_acts(&thread, &filter, answer, cx);
        }
        self.cache.save();
    }

    /// Do the acts of `filter` for its answer on a thread, write them to the log
    /// and mark the answer as acted on. The acts that hide the thread need the
    /// sender of an example and a triage that needs no action.
    fn do_acts(&mut self, thread: &Thread, filter: &SmartFilter, answer: Answer, cx: &mut Context<Self>) {
        let calm = self.triage.get(&thread.id).is_some_and(|t| !t.needs_action());
        let may_hide = calm && known_sender(filter, &self.smart.texts, &thread.last().from_email);
        let acts = decide(filter, Some(answer.probability), may_hide);
        if !acts.iter().any(|act| *act != Act::Show) {
            return;
        }
        let done = effective(&acts, |label| {
            thread.has_label(label) || (label == gmail::UNREAD && thread.messages.iter().any(|m| m.unread))
        });
        if !done.is_empty() {
            let (add, remove) = changes(&done);
            // Demo mode keeps the change in the local data, as an action does.
            if self.config.is_err() {
                self.changed(&thread.id, &Change { add, remove });
            } else {
                self.modify(&thread.id, add, remove, cx);
            }
            self.log_acts(&thread.id, &[(filter.id, done)]);
        }
        let answer = Answer {
            acted: true,
            ..answer
        };
        self.cache
            .set_answer(&thread.id, &thread.last().id, filter.id, answer);
    }

    // ---- more like this, not this ----

    pub(super) fn open_more_like_this(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = self.selected.clone() else {
            return;
        };
        if self.threads.iter().any(|t| t.id == thread && t.only_drafts()) {
            return self.set_status("A draft cannot be an example of a smart filter", cx);
        }
        self.smart.picker = Some(Picker {
            thread,
            highlight: 0,
        });
        cx.notify();
    }

    pub(super) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.smart.picker = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// The rows of the picker: each filter, then "New filter" while there is room.
    fn picker_rows(&self) -> Vec<Option<u32>> {
        let mut rows: Vec<Option<u32>> = self
            .smart
            .store
            .filters
            .iter()
            .map(|f| Some(f.id))
            .collect();
        if self.smart.store.can_add() {
            rows.push(None);
        }
        rows
    }

    /// Keys while the picker shows. The result is `true` when the key was for it.
    pub(super) fn picker_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(highlight) = self.smart.picker.as_ref().map(|picker| picker.highlight) else {
            return false;
        };
        let rows = self.picker_rows();
        let highlight = match key {
            "j" | "down" => (highlight + 1).min(rows.len().saturating_sub(1)),
            "k" | "up" => highlight.saturating_sub(1),
            "enter" => {
                if let Some(row) = rows.get(highlight).copied() {
                    self.pick(row, window, cx);
                }
                return true;
            }
            _ => return false,
        };
        if let Some(picker) = &mut self.smart.picker {
            picker.highlight = highlight;
        }
        cx.notify();
        true
    }

    fn pick(&mut self, row: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.smart.picker.take() else {
            return;
        };
        let Some(thread) = self.threads.iter().find(|t| t.id == picker.thread).cloned() else {
            return self.close_picker(window, cx);
        };
        let example = Example {
            thread_id: thread.id.clone(),
            message_id: thread.last().id.clone(),
            matches: true,
        };
        match row {
            Some(id) => {
                self.focus.focus(window, cx);
                self.add_example(id, example, cx);
            }
            None => self.open_editor(None, vec![example], window, cx),
        }
    }

    /// Add an example to the filter `id`. The thread shows in the view of the filter,
    /// or leaves it, at once: the user said what it is.
    fn add_example(&mut self, id: u32, example: Example, cx: &mut Context<Self>) {
        let matches = example.matches;
        let Some(filter) = self.smart.store.get_mut(id) else {
            return;
        };
        filter.add_example(example);
        let name = filter.name.clone();
        self.mark_examples(id);
        let text = if matches {
            format!("Added to {name} as an example")
        } else {
            format!("Not {name}. Jev learns from this example")
        };
        self.show_notice(text, None, cx);
        if matches {
            self.act_on_matches(id, cx);
        }
        self.smart_changed(cx);
    }

    /// "Not this" in the view of a filter: the open thread is an example that does not
    /// match. When the filter added its label, the label goes, with Undo.
    pub(super) fn not_this(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (View::Smart(id), Some(selected)) = (self.view.clone(), self.selected.clone()) else {
            return;
        };
        let Some(thread) = self.threads.iter().find(|t| t.id == selected).cloned() else {
            return;
        };
        let acted = self.smart_answer(id, &thread).is_some_and(|a| a.acted);
        let label = self
            .smart
            .store
            .get(id)
            .and_then(|f| f.actions.label.clone());
        let example = Example {
            thread_id: thread.id.clone(),
            message_id: thread.last().id.clone(),
            matches: false,
        };
        self.step(1, window, cx);
        self.add_example(id, example, cx);
        if let Some(label) = label.filter(|label| acted && thread.has_label(label)) {
            self.act(&thread.id, super::actions::Kind::Label(label.clone()), window, cx);
            let name = self.filter_name(id);
            let label = self.label(&label).map(|l| l.name.clone()).unwrap_or_default();
            if let Some(notice) = &mut self.notice {
                notice.text = format!("Not {name}. Label {label} removed").into();
            }
        }
    }

    // ---- editor ----

    /// Open the editor of the filter `id`, or of a new filter with `examples`.
    pub(super) fn open_editor(
        &mut self,
        id: Option<u32>,
        examples: Vec<Example>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if id.is_none() && !self.smart.store.can_add() {
            return;
        }
        let filter = id.and_then(|id| self.smart.store.get(id)).cloned();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name, such as Trips"));
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .placeholder("Such as: flights, hotels and check-in for my trips")
        });
        if let Some(filter) = &filter {
            let (n, d) = (filter.name.clone(), filter.description.clone());
            name.update(cx, |input, cx| input.set_value(n, window, cx));
            description.update(cx, |input, cx| input.set_value(d, window, cx));
        } else if let Some(text) = self.suggestion(&examples) {
            description.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        let save =
            |this: &mut Fax, event: &InputEvent, window: &mut Window, cx: &mut Context<Fax>| {
                if let InputEvent::PressEnter {
                    secondary: true, ..
                } = event
                {
                    this.save_editor(window, cx);
                }
            };
        let events = vec![
            cx.subscribe_in(
                &name,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    save(this, event, window, cx);
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &description,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    save(this, event, window, cx);
                    cx.notify();
                },
            ),
        ];
        name.update(cx, |input, cx| input.focus(window, cx));
        self.smart.picker = None;
        self.smart.editor = Some(Editor {
            id,
            name,
            description,
            mode: filter.as_ref().map_or(Mode::Preview, |f| f.mode),
            label: filter.as_ref().and_then(|f| f.actions.label.clone()),
            star: filter.as_ref().is_some_and(|f| f.actions.star),
            skip_inbox: filter.as_ref().is_some_and(|f| f.actions.skip_inbox),
            mark_read: filter.as_ref().is_some_and(|f| f.actions.mark_read),
            examples: filter.map_or(examples, |f| f.examples),
            confirm_delete: false,
            _events: events,
        });
        cx.notify();
    }

    /// A description from local rules over the matching examples: their sender, their
    /// Jev category and their subject words. See `crate::smart_suggest`.
    fn suggestion(&self, examples: &[Example]) -> Option<String> {
        let matching: Vec<&Example> = examples.iter().filter(|e| e.matches).collect();
        let texts = self.example_texts(examples);
        let categories: Vec<&str> = matching
            .iter()
            .filter_map(|e| self.triage.get(&e.thread_id).map(|t| t.category.name()))
            .collect();
        let category = categories
            .first()
            .copied()
            .filter(|c| categories.len() == matching.len() && categories.iter().all(|x| x == c));
        crate::smart_suggest::suggest(&texts.iter().collect::<Vec<_>>(), category)
    }

    /// The texts of the matching examples that loaded, or that a loaded thread has.
    fn example_texts(&self, examples: &[Example]) -> Vec<ExampleText> {
        examples
            .iter()
            .filter(|e| e.matches)
            .filter_map(|e| {
                self.smart.texts.get(&e.message_id).cloned().or_else(|| {
                    let thread = self.threads.iter().find(|t| t.id == e.thread_id)?;
                    let message = thread.messages.iter().find(|m| m.id == e.message_id)?;
                    Some(ExampleText::of(message))
                })
            })
            .collect()
    }

    /// The sender that the examples in the editor share, and the Gmail filter for it
    /// with the actions in the editor. No action gives no filter.
    fn editor_gmail_filter(&self) -> Option<(Sender, Option<crate::filters::Filter>)> {
        let editor = self.smart.editor.as_ref()?;
        let texts = self.example_texts(&editor.examples);
        let texts: Vec<&ExampleText> = texts.iter().collect();
        let sender = common_sender(&texts)?;
        let actions = Actions {
            label: editor.label.clone(),
            star: editor.star,
            skip_inbox: editor.skip_inbox,
            mark_read: editor.mark_read,
        };
        Some((sender, gmail_filter(&texts, &actions)))
    }

    /// `⌘⇧G` in the editor: save the smart filter, then make a Gmail filter for the
    /// sender of its examples (`settings.filters.create`, 5 units). The Filters
    /// dialog shows it.
    pub(super) fn create_gmail_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Some(filter))) = self.editor_gmail_filter() else {
            return;
        };
        let Some(gmail) = self.gmail.clone() else {
            return;
        };
        if !self.editor_complete(cx) {
            return;
        }
        self.save_editor(window, cx);
        if self.config.is_err() {
            self.smart.created.push(filter);
            self.open_filters(window, cx);
            return self.set_status("Gmail filter created", cx);
        }
        self.set_status("Creating the Gmail filter…", cx);
        cx.spawn_in(window, async move |this, cx| {
            let session = gmail.clone();
            let result = cx
                .background_executor()
                .spawn(async move { gmail.create_filter(&filter) })
                .await;
            this.update_in(cx, |this, window, cx| {
                if !this.gmail.as_ref().is_some_and(|g| Arc::ptr_eq(g, &session)) {
                    return;
                }
                match result {
                    Ok(_) => {
                        this.open_filters(window, cx);
                        this.set_status("Gmail filter created", cx);
                    }
                    Err(error) => this.set_status(format!("Gmail filter not created: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// `⌘⇧E` in the editor: put the suggested description into the field.
    pub(super) fn suggest_description(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.smart.editor else {
            return;
        };
        let Some(text) = self.suggestion(&editor.examples) else {
            return;
        };
        let description = editor.description.clone();
        description.update(cx, |input, cx| input.set_value(text, window, cx));
        cx.notify();
    }

    /// `⇧M`: edit the filter of the open view.
    pub(super) fn edit_view_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let View::Smart(id) = self.view {
            self.open_editor(Some(id), Vec::new(), window, cx);
        }
    }

    pub(super) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.smart.editor.take().is_none() {
            return false;
        }
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    /// The name and the description are set.
    fn editor_complete(&self, cx: &App) -> bool {
        self.smart.editor.as_ref().is_some_and(|editor| {
            !editor.name.read(cx).value().trim().is_empty()
                && !editor.description.read(cx).value().trim().is_empty()
        })
    }

    pub(super) fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor_complete(cx) {
            return;
        }
        let Some(editor) = self.smart.editor.take() else {
            return;
        };
        let name = editor.name.read(cx).value().to_string();
        let description = editor.description.read(cx).value().to_string();
        let (id, turned_on) = match editor.id.and_then(|id| self.smart.store.get_mut(id)) {
            Some(filter) => {
                let actions = Actions {
                    label: editor.label.clone(),
                    star: editor.star,
                    skip_inbox: editor.skip_inbox,
                    mark_read: editor.mark_read,
                };
                let was_on = filter.mode == Mode::On && filter.actions == actions;
                filter.set_text(&name, &description);
                if filter.examples != editor.examples {
                    filter.examples = editor.examples;
                    filter.revision += 1;
                }
                filter.mode = editor.mode;
                filter.actions = actions;
                // A save here confirms the hiding actions that came through sync.
                filter.unconfirmed = false;
                (filter.id, !was_on && filter.mode == Mode::On)
            }
            None => {
                let id = self.smart.store.next_id();
                let mut filter = SmartFilter::new(id, &name, &description);
                filter.examples = editor.examples;
                filter.mode = editor.mode;
                filter.actions = Actions {
                    label: editor.label,
                    star: editor.star,
                    skip_inbox: editor.skip_inbox,
                    mark_read: editor.mark_read,
                };
                self.smart.store.filters.push(filter);
                (id, false)
            }
        };
        self.focus.focus(window, cx);
        self.mark_examples(id);
        if self.view != View::Smart(id) {
            self.set_view(View::Smart(id), cx);
        }
        self.smart_changed(cx);
        if turned_on {
            self.act_on_matches(id, cx);
        }
    }

    /// The user said what each example is, so its thread has that answer at once.
    fn mark_examples(&mut self, id: u32) {
        let Some(filter) = self.smart.store.get(id).cloned() else {
            return;
        };
        for example in &filter.examples {
            let Some(thread) = self.threads.iter().find(|t| t.id == example.thread_id) else {
                continue;
            };
            if thread.last().id != example.message_id {
                continue;
            }
            let acted = self.smart_answer(id, thread).is_some_and(|a| a.acted);
            let answer = Answer {
                revision: filter.revision,
                probability: if example.matches { 1.0 } else { 0.0 },
                acted,
            };
            let (thread, message) = (thread.id.clone(), thread.last().id.clone());
            self.cache.set_answer(&thread, &message, id, answer);
        }
        self.cache.save();
    }

    pub(super) fn delete_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.smart.editor else {
            return;
        };
        let Some(id) = editor.id else {
            return;
        };
        if !editor.confirm_delete {
            editor.confirm_delete = true;
            return cx.notify();
        }
        self.smart.editor = None;
        self.smart.store.filters.retain(|f| f.id != id);
        self.cache.forget(id);
        self.cache.save();
        self.smart.store.save();
        self.sync_smart(cx);
        if self.view == View::Smart(id) {
            self.set_view(View::Inbox, cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// The name of the filter in the editor, when Gmail can take it for a new label.
    pub(super) fn new_label_name(&self, cx: &App) -> Option<String> {
        let editor = self.smart.editor.as_ref()?;
        check_name(&editor.name.read(cx).value(), &self.user_labels, None).ok()
    }

    /// Make a Gmail label with the name of the filter in the editor. The editor
    /// chooses it when Gmail gives its id.
    pub(super) fn new_filter_label(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.new_label_name(cx) {
            self.create_label(name, None, Some(Apply::SmartEditor), window, cx);
        }
    }

    // ---- demo ----

    /// Demo mode has no Jev. A filter matches a fixture thread when a word of its
    /// description is in the sender, the subject or the body, or when the thread is a
    /// matching example.
    pub(super) fn demo_answers(&mut self, cx: &mut Context<Self>) {
        let filters = self.smart.store.active().cloned().collect::<Vec<_>>();
        for thread in self.threads.clone() {
            for filter in &filters {
                if self
                    .smart_answer(filter.id, &thread)
                    .is_some_and(|a| filter.current(&a))
                {
                    continue;
                }
                let answer = Answer {
                    revision: filter.revision,
                    probability: demo_probability(filter, &thread),
                    acted: false,
                };
                self.cache
                    .set_answer(&thread.id, &thread.last().id, filter.id, answer);
            }
        }
        for filter in filters.iter().filter(|f| f.mode == Mode::On) {
            self.act_on_matches(filter.id, cx);
        }
    }

    /// Demo mode: put in the filters of the fixture.
    pub(super) fn demo_smart_filters(&mut self, cx: &mut Context<Self>) {
        self.smart.store.filters = crate::demo::smart_filters();
        self.load_examples_now();
        self.demo_answers(cx);
    }

    fn load_examples_now(&mut self) {
        let mut texts = Texts::new();
        for message in self.fixture.iter().flatten().flat_map(|t| &t.messages) {
            texts.insert(message.id.clone(), ExampleText::of(message));
        }
        self.smart.texts = Arc::new(texts);
    }

    // ---- render ----

    /// The section of the sidebar: one item for each filter, and a button for a new one.
    pub(super) fn render_smart_nav(&self, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let title = div()
            .flex()
            .flex_none()
            .items_center()
            .pl_2()
            .pt_5()
            .pb_1()
            .child(
                div()
                    .flex_1()
                    .text_size(theme::TEXT_MINI)
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .text_color(p.text_tertiary)
                    .child("Smart filters"),
            )
            .when(!self.smart.store.filters.is_empty(), |title| {
                title.child(with_tip(
                    icon_button("smart-log-open", "list", p)
                        .size_5()
                        .on_click(cx.listener(|this, _, _, cx| this.open_log(cx))),
                    "What smart filters did",
                    "⇧H",
                ))
            })
            .when(
                !self.smart.store.filters.is_empty() || self.smart.sync.state.on,
                |title| {
                    title.child(with_tip(
                        icon_button("smart-sync-open", "cloud", p)
                            .size_5()
                            .on_click(cx.listener(|this, _, _, cx| this.open_sync(cx))),
                        "Sync smart filters",
                        "⇧Y",
                    ))
                },
            )
            .when(self.smart.store.can_add(), |title| {
                title.child(with_tip(
                    icon_button("smart-new", "plus", p)
                        .size_5()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_editor(None, Vec::new(), window, cx)
                        })),
                    "New smart filter",
                    "",
                ))
            });
        let mut items = vec![title.into_any_element()];
        items.extend(self.render_sync_notice(p, cx));
        if self.jev_key().is_none() {
            items.push(
                div()
                    .id("smart-jev-off")
                    .flex()
                    .gap_1()
                    .px_2()
                    .pb_1()
                    .cursor_pointer()
                    .text_color(p.text_tertiary)
                    .child("Smart filters need Jev.")
                    .child(
                        div()
                            .text_color(p.text_secondary)
                            .hover(|style| style.text_color(p.text))
                            .child("Add key"),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.open_jev(window, cx)))
                    .into_any_element(),
            );
        }
        for filter in &self.smart.store.filters {
            let view = View::Smart(filter.id);
            let color = match filter.mode {
                Mode::Off => p.text_quaternary,
                _ => self.nav_icon_color(&view, p),
            };
            let name = if filter.mode == Mode::On {
                "sparkles"
            } else {
                "eye"
            };
            items.push(
                self.nav_item(view, icon(name, color).into_any_element(), p, cx)
                    .into_any_element(),
            );
        }
        items
    }

    /// The strip below the header of a filter view: what the filter does, and that it
    /// runs only while Fax runs.
    pub(super) fn render_smart_banner(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let View::Smart(id) = self.view else {
            return None;
        };
        let filter = self.smart.store.get(id)?;
        let label = filter
            .actions
            .label
            .as_ref()
            .and_then(|label| self.label(label));
        let actions = &filter.actions;
        let extra: Vec<&str> = [
            (actions.star, "stars"),
            (actions.skip_inbox, "skips the inbox"),
            (actions.mark_read, "marks as read"),
        ]
        .into_iter()
        .filter_map(|(on, text)| on.then_some(text))
        .collect();
        let extra = match extra.split_last() {
            None => String::new(),
            Some((last, [])) => last.to_string(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        };
        let what: AnyElement = match (filter.mode, label) {
            (Mode::Off, _) => {
                "Off. Jev does not check new mail for this filter.".into_any_element()
            }
            (Mode::Preview, _) => {
                "Preview. Fax shows the matches and changes nothing in Gmail.".into_any_element()
            }
            (Mode::On, Some(label)) => div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child("On. Adds the label")
                .child(pill(label.name.clone(), label_color(label, p), p))
                .child("in Gmail.")
                .when(!extra.is_empty(), |line| line.child(format!("Also {extra}.")))
                .into_any_element(),
            (Mode::On, None) if !extra.is_empty() => {
                let mut chars = extra.chars();
                let first: String = chars.next().into_iter().flat_map(char::to_uppercase).collect();
                format!("On. {first}{}.", chars.as_str()).into_any_element()
            }
            (Mode::On, None) => "On. Shows the matches in Fax.".into_any_element(),
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_start()
                .gap_2()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().text_color(p.text_secondary).child(what))
                        .child(
                            div()
                                .text_size(theme::TEXT_MINI)
                                .text_color(p.text_tertiary)
                                .child(format!(
                                    "Runs while Fax is open, on the {} newest inbox threads.{}",
                                    gmail::PAGE_SIZE,
                                    if actions.skip_inbox && filter.mode == Mode::On {
                                        " Mail that skips the inbox leaves this view. ⇧H shows it."
                                    } else {
                                        ""
                                    }
                                )),
                        ),
                )
                .child(with_tip(
                    icon_button("smart-edit", "pencil", p).on_click(cx.listener(
                        |this, _, window, cx| this.edit_view_filter(window, cx),
                    )),
                    "Edit filter",
                    "⇧M",
                )),
        )
    }

    /// The probability of the filter of the view, as a pill in the row.
    pub(super) fn smart_pill(&self, thread: &Thread, p: Palette) -> Option<Div> {
        let View::Smart(id) = self.view else {
            return None;
        };
        let answer = self.smart_answer(id, thread)?;
        Some(pill(
            format!("{:.0}%", answer.probability * 100.),
            p.violet,
            p,
        ))
    }

    /// "More like this" for the open thread.
    pub(super) fn render_smart_picker(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let picker = self.smart.picker.as_ref()?;
        let thread = self.threads.iter().find(|t| t.id == picker.thread)?;
        let rows = self
            .picker_rows()
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let (name, text): (&str, SharedString) =
                    match row.and_then(|id| self.smart.store.get(id)) {
                        Some(filter) => (
                            if self.smart_match(filter.id, thread) {
                                "check"
                            } else {
                                "sparkles"
                            },
                            filter.name.clone().into(),
                        ),
                        None => ("plus", "New smart filter…".into()),
                    };
                div()
                    .id(SharedString::from(format!("smart-pick-{index}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(ROW_HEIGHT)
                    .px(px(12.))
                    .mx(px(4.))
                    .rounded(theme::RADIUS_6)
                    .cursor_pointer()
                    .when(index == picker.highlight, |row| row.bg(p.selected))
                    .hover(|style| style.bg(p.hover))
                    .on_click(cx.listener(move |this, _, window, cx| this.pick(row, window, cx)))
                    .child(icon(name, p.text_tertiary))
                    .child(div().flex_1().min_w_0().truncate().child(text))
            });
        let dialog = div()
            .id("smart-picker")
            .flex()
            .flex_col()
            .w(px(440.))
            .rounded(theme::RADIUS_16)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(44.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(icon("sparkles", p.text_tertiary))
                    .child(div().flex_1().min_w_0().truncate().child("More like this"))
                    .child(
                        div()
                            .text_color(p.text_tertiary)
                            .text_size(theme::TEXT_MINI)
                            .child("↵ adds it as an example"),
                    ),
            )
            .child(div().flex().flex_col().py(px(4.)).children(rows));
        Some(
            overlay("smart-picker-overlay", p, cx, |this, window, cx| {
                this.close_picker(window, cx)
            })
            .child(dialog),
        )
    }

    pub(super) fn render_smart_editor(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let editor = self.smart.editor.as_ref()?;
        let complete = self.editor_complete(cx);
        let field = |title: &'static str, content: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(theme::TEXT_MINI)
                        .font_weight(theme::WEIGHT_MEDIUM)
                        .text_color(p.text_secondary)
                        .child(title),
                )
                .child(content)
        };
        // The text area has a padding of its own, so its box has none on the sides.
        let boxed = |content: AnyElement, side: Pixels| {
            div()
                .px(side)
                .py_1()
                .rounded(theme::RADIUS_8)
                .border_1()
                .border_color(p.control_border)
                .bg(p.field)
                .child(content)
                .into_any_element()
        };
        let choice = |id: SharedString, text: SharedString, on: bool, color: Option<Hsla>| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h_7()
                .px_3()
                .rounded(theme::RADIUS_6)
                .border_1()
                .cursor_pointer()
                .map(|chip| {
                    if on {
                        chip.border_color(p.brand)
                            .bg(p.selected)
                            .text_color(p.text)
                    } else {
                        chip.border_color(p.control_border)
                            .text_color(p.text_secondary)
                            .hover(|s| s.bg(p.hover))
                    }
                })
                .children(color.map(dot))
                .child(text)
        };
        let modes = [
            (Mode::Preview, "Preview"),
            (Mode::On, "On"),
            (Mode::Off, "Off"),
        ]
        .map(|(mode, text)| {
            choice(
                format!("smart-mode-{text}").into(),
                text.into(),
                editor.mode == mode,
                None,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(editor) = &mut this.smart.editor {
                    editor.mode = mode;
                    cx.notify();
                }
            }))
        });
        let labels = std::iter::once(None)
            .chain(self.user_labels.iter().map(Some))
            .map(|label| {
                let id = label.map(|l| l.id.clone());
                let on = editor.label == id;
                choice(
                    format!("smart-label-{}", id.as_deref().unwrap_or("none")).into(),
                    label.map_or("No label".into(), |l| l.name.clone().into()),
                    on,
                    label.map(|l| label_color(l, p)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(editor) = &mut this.smart.editor {
                        editor.label = id.clone();
                        cx.notify();
                    }
                }))
            });
        let new_label = self.new_label_name(cx).map(|name| {
            choice(
                "smart-label-new".into(),
                format!("New label “{name}”").into(),
                false,
                None,
            )
            .child(icon("plus", p.text_tertiary))
            .on_click(cx.listener(|this, _, window, cx| this.new_filter_label(window, cx)))
        });
        let unconfirmed = editor
            .id
            .and_then(|id| self.smart.store.get(id))
            .is_some_and(|f| f.unconfirmed);
        type Flag = fn(&mut Editor) -> &mut bool;
        let flags: [(&str, &str, bool, Flag); 3] = [
            ("star", "Star", editor.star, |e| &mut e.star),
            ("skip-inbox", "Skip the inbox", editor.skip_inbox, |e| &mut e.skip_inbox),
            ("mark-read", "Mark as read", editor.mark_read, |e| &mut e.mark_read),
        ];
        let hides = flags.map(|(id, text, on, flag)| {
            choice(format!("smart-{id}").into(), text.into(), on, None).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(editor) = &mut this.smart.editor {
                        let value = flag(editor);
                        *value = !*value;
                        cx.notify();
                    }
                },
            ))
        });
        let examples = editor.examples.iter().map(|example| {
            let thread_id = example.thread_id.clone();
            let subject: SharedString = self
                .smart
                .texts
                .get(&example.message_id)
                .map(|t| t.subject.clone())
                .or_else(|| {
                    let all = self
                        .threads
                        .iter()
                        .chain(self.store.values().map(|s| &s.thread));
                    all.filter(|t| t.id == example.thread_id)
                        .find_map(|t| t.messages.iter().find(|m| m.id == example.message_id))
                        .map(|m| m.subject.clone())
                })
                .unwrap_or_else(|| "Loads in the next sync".into())
                .into();
            div()
                .flex()
                .items_center()
                .gap_2()
                .h_7()
                .child(if example.matches {
                    icon("check", p.green)
                } else {
                    icon("x", p.destructive_text)
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_secondary)
                        .child(subject),
                )
                .child(
                    icon_button(
                        SharedString::from(format!("smart-example-{thread_id}")),
                        "x",
                        p,
                    )
                    .size_6()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(editor) = &mut this.smart.editor {
                            editor.examples.retain(|e| e.thread_id != thread_id);
                            cx.notify();
                        }
                    })),
                )
        });
        let title = if editor.id.is_some() {
            "Edit smart filter"
        } else {
            "New smart filter"
        };
        let delete = editor.id.map(|_| {
            div()
                .id("smart-delete")
                .flex()
                .items_center()
                .h_7()
                .px_3()
                .rounded(theme::RADIUS_6)
                .cursor_pointer()
                .text_color(p.destructive_text)
                .hover(|s| s.bg(p.hover))
                .child(if editor.confirm_delete {
                    "Click again to delete"
                } else {
                    "Delete filter"
                })
                .on_click(cx.listener(|this, _, window, cx| this.delete_filter(window, cx)))
        });
        let save = primary_button("smart-save", "Save", p)
            .when(!complete, |button| button.opacity(0.5))
            .on_click(cx.listener(|this, _, window, cx| this.save_editor(window, cx)));
        let dialog = div()
            .id("smart-editor")
            .flex()
            .flex_col()
            .gap_4()
            .w(px(520.))
            .p_5()
            .rounded(theme::RADIUS_12)
            .bg(p.menu)
            .shadow(p.overlay_shadow())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().font_weight(theme::WEIGHT_SEMIBOLD).child(title))
            .child(field(
                "Name",
                boxed(
                    Input::new(&editor.name)
                        .appearance(false)
                        .px_0()
                        .text_size(theme::TEXT_SMALL)
                        .into_any_element(),
                    px(8.),
                ),
            ))
            .child(field(
                "What mail is it? Jev reads this.",
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(boxed(
                        Textarea::new(&editor.description)
                            .appearance(false)
                            .text_size(theme::TEXT_SMALL)
                            .into_any_element(),
                        px(0.),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(theme::TEXT_MINI)
                            .text_color(p.text_tertiary)
                            .child(
                                div()
                                    .flex_1()
                                    .child("Fax can suggest a description from the examples."),
                            )
                            .child(
                                div()
                                    .id("smart-suggest")
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .h_6()
                                    .px_2()
                                    .rounded(theme::RADIUS_6)
                                    .text_color(p.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.suggest_description(window, cx)
                                    }))
                                    .child(icon("sparkles", p.text_tertiary))
                                    .child("Suggest"),
                            )
                            .child(kbd("⌘⇧E", p)),
                    )
                    .into_any_element(),
            ))
            .child(field(
                "Examples",
                div()
                    .flex()
                    .flex_col()
                    .children(examples)
                    .when(editor.examples.is_empty(), |list| {
                        list.child(
                            div()
                                .text_color(p.text_tertiary)
                                .child("Press M on a thread to add it as an example."),
                        )
                    })
                    .into_any_element(),
            ))
            .child(field(
                "Mode",
                div().flex().gap_2().children(modes).into_any_element(),
            ))
            .child(field(
                "When on, add a Gmail label. Gmail web and your phone see it.",
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(labels)
                    .children(new_label)
                    .into_any_element(),
            ))
            .child(field(
                "When on, also do this. Fax hides mail only at 90% or more, when Jev says \
                 that it needs no action and its sender is a sender of an example.",
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(hides)
                    .into_any_element(),
            ))
            .when(unconfirmed, |page| {
                page.child(
                    div()
                        .text_size(theme::TEXT_MINI)
                        .text_color(p.text_tertiary)
                        .child(
                            "These actions came from another Mac. Fax does not skip the inbox \
                             or mark as read for this filter before you save it here.",
                        ),
                )
            })
            .children(self.render_gmail_filter_row(p, cx).map(|row| {
                field("Gmail filter for the sender of the examples", row)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pt_1()
                    .children(delete)
                    .child(div().flex_1())
                    .child(kbd("Esc", p))
                    .child(div().text_color(p.text_tertiary).mr_2().child("Cancel"))
                    .child(save)
                    .child(kbd("⌘↵", p)),
            );
        Some(
            overlay("smart-editor-overlay", p, cx, |this, window, cx| {
                this.close_editor(window, cx);
            })
            .child(dialog),
        )
    }
}

/// The scrim below a dialog. A click on it closes the dialog.
impl Fax {
    /// The Gmail filter that the editor can make: its rule in plain words and a
    /// button, or what it needs first.
    fn render_gmail_filter_row(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (sender, filter) = self.editor_gmail_filter()?;
        let note = |text: String| {
            div()
                .text_size(theme::TEXT_MINI)
                .text_color(p.text_tertiary)
                .child(text)
        };
        let Some(filter) = filter else {
            return Some(
                note(format!(
                    "Choose a label or an action above, and Gmail can do it for each new mail \
                     from {}.",
                    sender.text()
                ))
                .into_any_element(),
            );
        };
        let label = |id: &str| self.label(id).map(|label| label.name.clone());
        let action = filter.action_text(&label);
        let mut chars = action.chars();
        let action: String = chars
            .next()
            .into_iter()
            .flat_map(char::to_lowercase)
            .chain(chars)
            .collect();
        let rule = format!("{}: {action}.", filter.criteria_text());
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(theme::TEXT_SMALL).child(rule))
                        .child(note(
                            "Gmail does this on its server to each new mail from this sender, \
                             without Jev, also while Fax is closed."
                                .into(),
                        )),
                )
                .child(
                    div()
                        .id("smart-gmail-filter")
                        .flex()
                        .flex_none()
                        .items_center()
                        .h_7()
                        .px_3()
                        .rounded(theme::RADIUS_6)
                        .border_1()
                        .border_color(p.control_border)
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.create_gmail_filter(window, cx)
                        }))
                        .child("Create Gmail filter"),
                )
                .child(kbd("⌘⇧G", p))
                .into_any_element(),
        )
    }
}

pub(super) fn overlay(
    id: &'static str,
    p: Palette,
    cx: &mut Context<Fax>,
    close: impl Fn(&mut Fax, &mut Window, &mut Context<Fax>) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .justify_center()
        .items_start()
        .pt(px(96.))
        .bg(p.scrim_subtle)
        .on_click(cx.listener(move |this, _, window, cx| close(this, window, cx)))
}

/// Load the example messages. The result is the texts and the count that failed.
fn fetch_examples(gmail: &Gmail, ids: &[String]) -> (Texts, usize) {
    let mut texts = Texts::new();
    let mut failed = 0;
    for id in ids {
        match gmail.message(id) {
            Ok(message) => {
                texts.insert(id.clone(), ExampleText::of(&message));
            }
            Err(_) => failed += 1,
        }
    }
    (texts, failed)
}

/// Demo mode: a high probability when a word of the description is in the mail.
fn demo_probability(filter: &SmartFilter, thread: &Thread) -> f64 {
    if let Some(example) = filter.examples.iter().find(|e| e.thread_id == thread.id) {
        return if example.matches { 0.97 } else { 0.02 };
    }
    let text = thread
        .messages
        .iter()
        .map(|m| format!("{} {} {}", m.from_email, m.subject, m.body))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let hits = filter
        .description
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|word| word.len() >= 4)
        .map(|word| word.trim_end_matches('s'))
        .filter(|stem| text.contains(stem))
        .count();
    match hits {
        0 => 0.08,
        1 => 0.78,
        _ => 0.94,
    }
}

#[cfg(test)]
mod tests;
