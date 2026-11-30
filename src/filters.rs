//! Gmail filters (`users.settings.filters`). A filter is a rule that Gmail
//! applies on its server to each new message, also while Fax is closed.
//!
//! Fax reads the filters with `filters.list`, which accepts `gmail.modify`. It
//! does not create or delete filters: `filters.create` and `filters.delete`
//! accept only `gmail.settings.basic`, and Fax does not ask for that scope. The
//! types below also give the JSON of a new filter, so that a create is a small
//! step when the owner adds the scope.

use serde::{Deserialize, Serialize};

use crate::gmail::{INBOX, SPAM, STARRED, TRASH, UNREAD};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    /// Empty for a filter that Gmail did not create yet.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default)]
    pub criteria: Criteria,
    #[serde(default)]
    pub action: Action,
}

/// A message must match each criterion that is set.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Criteria {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Gmail search syntax, as "Has the words" in Gmail web.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Gmail search syntax, as "Doesn't have" in Gmail web.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negated_query: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub has_attachment: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub exclude_chats: bool,
    /// Bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_comparison: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Action {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub add_label_ids: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remove_label_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forward: Option<String>,
}

const IMPORTANT: &str = "IMPORTANT";

/// The parts, joined with commas, with a capital first letter.
fn sentence(parts: Vec<String>, empty: &str) -> String {
    let text = parts.join(", ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => empty.into(),
    }
}

/// `UPDATES` as `Updates`.
fn title(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut chars = lower.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Bytes in the unit that Gmail web shows: MB from 1 MB on, else KB.
fn bytes(size: u64) -> String {
    const KB: u64 = 1_000;
    const MB: u64 = 1_000_000;
    if size >= MB {
        format!("{} MB", size / MB)
    } else {
        format!("{} KB", size.div_ceil(KB))
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// What a new filter does, as the create form of Fax will offer it.
#[cfg_attr(not(test), expect(dead_code, reason = "the create flow waits for the scope decision"))]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// A user label id.
    pub label: Option<String>,
    pub skip_inbox: bool,
    pub mark_read: bool,
    pub star: bool,
}

#[cfg_attr(not(test), expect(dead_code, reason = "the create flow waits for the scope decision"))]
impl Plan {
    pub fn action(&self) -> Action {
        let mut action = Action::default();
        action.add_label_ids.extend(self.label.clone());
        if self.star {
            action.add_label_ids.push(STARRED.into());
        }
        if self.skip_inbox {
            action.remove_label_ids.push(INBOX.into());
        }
        if self.mark_read {
            action.remove_label_ids.push(UNREAD.into());
        }
        action
    }
}

#[cfg_attr(not(test), expect(dead_code, reason = "the create flow waits for the scope decision"))]
impl Filter {
    /// A filter for mail from this address.
    pub fn from_sender(address: &str, plan: &Plan) -> Self {
        Self::new(
            Criteria {
                from: Some(address.trim().to_string()),
                ..Criteria::default()
            },
            plan,
        )
    }

    /// A filter for mail with this subject.
    pub fn with_subject(subject: &str, plan: &Plan) -> Self {
        Self::new(
            Criteria {
                subject: Some(subject.trim().to_string()),
                ..Criteria::default()
            },
            plan,
        )
    }

    fn new(criteria: Criteria, plan: &Plan) -> Self {
        Self {
            id: String::new(),
            criteria,
            action: plan.action(),
        }
    }

    /// The Gmail search for the conversations that the filter matches now, for
    /// "Also apply to matching conversations". Only `from` and `subject`, which are
    /// the criteria that Fax creates.
    pub fn existing_query(&self) -> String {
        let mut terms = Vec::new();
        if let Some(from) = &self.criteria.from {
            terms.push(format!("from:({from})"));
        }
        if let Some(subject) = &self.criteria.subject {
            terms.push(format!("subject:({subject})"));
        }
        terms.join(" ")
    }
}

impl Filter {
    /// The criteria in plain words, such as `From ann@example.com, has an attachment`.
    pub fn criteria_text(&self) -> String {
        let c = &self.criteria;
        let mut parts = Vec::new();
        parts.extend(c.from.as_ref().map(|from| format!("from {from}")));
        parts.extend(c.to.as_ref().map(|to| format!("to {to}")));
        parts.extend(c.subject.as_ref().map(|s| format!("subject \"{s}\"")));
        parts.extend(c.query.as_ref().map(|q| format!("has the words \"{q}\"")));
        parts.extend(c.negated_query.as_ref().map(|q| format!("does not have \"{q}\"")));
        if c.has_attachment {
            parts.push("has an attachment".into());
        }
        if let Some(size) = c.size {
            let than = match c.size_comparison.as_deref() {
                Some("smaller") => "smaller than",
                _ => "larger than",
            };
            parts.push(format!("{than} {}", bytes(size)));
        }
        if c.exclude_chats {
            parts.push("not in chats".into());
        }
        sentence(parts, "All mail")
    }

    /// The actions in plain words. `label` gives the name of a user label id.
    pub fn action_text(&self, label: &dyn Fn(&str) -> Option<String>) -> String {
        let mut parts = Vec::new();
        for id in &self.action.add_label_ids {
            parts.push(match id.as_str() {
                STARRED => "star it".into(),
                IMPORTANT => "always mark it as important".into(),
                TRASH => "delete it".into(),
                id => match id.strip_prefix("CATEGORY_") {
                    Some(category) => format!("categorize it as {}", title(category)),
                    None => match label(id) {
                        Some(name) => format!("apply the label {name}"),
                        None => "apply a label that does not exist now".into(),
                    },
                },
            });
        }
        for id in &self.action.remove_label_ids {
            parts.push(match id.as_str() {
                INBOX => "skip the inbox".into(),
                UNREAD => "mark it as read".into(),
                SPAM => "never send it to spam".into(),
                IMPORTANT => "never mark it as important".into(),
                id => match label(id) {
                    Some(name) => format!("remove the label {name}"),
                    None => "remove a label that does not exist now".into(),
                },
            });
        }
        parts.extend(self.action.forward.as_ref().map(|to| format!("forward it to {to}")));
        sentence(parts, "No action")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Filter, Plan};

    fn label(id: &str) -> Option<String> {
        (id == "Label_1").then(|| "Clients".to_string())
    }

    #[test]
    fn parses_a_filter_of_gmail_and_says_it_in_plain_words() {
        let filter: Filter = serde_json::from_value(json!({
            "id": "ANe1",
            "criteria": {
                "from": "billing@example.com",
                "subject": "Invoice",
                "query": "pdf",
                "negatedQuery": "draft",
                "hasAttachment": true,
                "size": 5_000_000,
                "sizeComparison": "larger"
            },
            "action": {
                "addLabelIds": ["Label_1", "STARRED", "IMPORTANT", "CATEGORY_UPDATES"],
                "removeLabelIds": ["INBOX", "UNREAD", "SPAM"],
                "forward": "books@example.com"
            }
        }))
        .unwrap();
        assert_eq!(
            filter.criteria_text(),
            "From billing@example.com, subject \"Invoice\", has the words \"pdf\", \
             does not have \"draft\", has an attachment, larger than 5 MB"
        );
        assert_eq!(
            filter.action_text(&label),
            "Apply the label Clients, star it, always mark it as important, \
             categorize it as Updates, skip the inbox, mark it as read, \
             never send it to spam, forward it to books@example.com"
        );
    }

    #[test]
    fn says_what_it_cannot_resolve() {
        let filter: Filter = serde_json::from_value(json!({
            "id": "ANe2",
            "criteria": {"to": "team@example.com", "size": 1000, "sizeComparison": "smaller", "excludeChats": true},
            "action": {"addLabelIds": ["Label_9", "TRASH"], "removeLabelIds": ["IMPORTANT", "Label_1"]}
        }))
        .unwrap();
        assert_eq!(
            filter.criteria_text(),
            "To team@example.com, smaller than 1 KB, not in chats"
        );
        assert_eq!(
            filter.action_text(&label),
            "Apply a label that does not exist now, delete it, \
             never mark it as important, remove the label Clients"
        );
        let empty: Filter = serde_json::from_value(json!({"id": "ANe3"})).unwrap();
        assert_eq!(empty.criteria_text(), "All mail");
        assert_eq!(empty.action_text(&label), "No action");
    }

    #[test]
    fn a_new_filter_has_the_json_of_filters_create() {
        let plan = Plan {
            label: Some("Label_1".into()),
            skip_inbox: true,
            mark_read: true,
            star: false,
        };
        let filter = Filter::from_sender(" news@example.com ", &plan);
        assert_eq!(
            serde_json::to_value(&filter).unwrap(),
            json!({
                "criteria": {"from": "news@example.com"},
                "action": {"addLabelIds": ["Label_1"], "removeLabelIds": ["INBOX", "UNREAD"]}
            })
        );
        assert_eq!(filter.existing_query(), "from:(news@example.com)");
        let star = Plan {
            star: true,
            ..Plan::default()
        };
        let filter = Filter::with_subject("Weekly report", &star);
        assert_eq!(
            serde_json::to_value(&filter).unwrap(),
            json!({"criteria": {"subject": "Weekly report"}, "action": {"addLabelIds": ["STARRED"]}})
        );
        assert_eq!(filter.existing_query(), "subject:(Weekly report)");
        assert_eq!(filter.action_text(&label), "Star it");
    }
}
