//! Email triage with Jev, the TypeSafe System One model.
//! One request per email asks two questions: a `noul` for "needs my action"
//! and a `choice` for the category.

use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::gmail::Message;
use crate::net;

const URL: &str = "https://api.typesafe.ai/v1/systemone";
const MODEL: &str = "jev-latest";
/// At this probability or higher, the email goes to "Action required".
const ACTION_THRESHOLD: f64 = 0.5;
/// Long bodies add cost and no signal.
const BODY_CHARS: usize = 6000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Newsletter,
    Promotion,
    Receipt,
    Notification,
    Social,
    Calendar,
    Update,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Newsletter,
        Category::Promotion,
        Category::Receipt,
        Category::Notification,
        Category::Social,
        Category::Calendar,
        Category::Update,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Category::Newsletter => "Newsletter",
            Category::Promotion => "Promotion",
            Category::Receipt => "Receipt",
            Category::Notification => "Notification",
            Category::Social => "Social",
            Category::Calendar => "Calendar",
            Category::Update => "Update",
        }
    }

    /// Gmail label. The `Fax/` parent keeps these apart from the user's labels.
    pub fn label(self) -> String {
        format!("Fax/{}", self.name())
    }

    fn key(self) -> String {
        self.name().to_lowercase()
    }

    fn description(self) -> &'static str {
        match self {
            Category::Newsletter => {
                "A recurring editorial mailing: newsletter, digest, blog or community roundup."
            }
            Category::Promotion => "Marketing: an offer, sale, product launch or upsell.",
            Category::Receipt => {
                "A record of a transaction: receipt, invoice, order, shipping or payment confirmation."
            }
            Category::Notification => {
                "An automated message from a tool or service: alert, status change, security notice, reminder."
            }
            Category::Social => {
                "Activity on a social network or community: follow, mention, comment."
            }
            Category::Calendar => "A calendar invitation, update or cancellation.",
            Category::Update => "A message written by a person that is for information only.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Triage {
    /// Probability that the user must act.
    pub action: f64,
    pub category: Category,
}

impl Triage {
    pub fn needs_action(&self) -> bool {
        self.action >= ACTION_THRESHOLD
    }
}

/// The mail as Jev reads it: the newest message of a thread. Smart filters add their
/// examples to this state.
pub fn state(me: &str, message: &Message) -> serde_json::Map<String, Value> {
    let body: String = message.body.chars().take(BODY_CHARS).collect();
    let state = json!({
        "mailbox_owner": me,
        "from": format!("{} <{}>", message.from_name, message.from_email),
        "to": message.to,
        "subject": message.subject,
        "body": body,
    });
    match state {
        Value::Object(state) => state,
        _ => unreachable!("the state is an object"),
    }
}

/// The two triage questions.
pub fn questions() -> serde_json::Map<String, Value> {
    let categories: serde_json::Map<String, Value> = Category::ALL
        .iter()
        .map(|category| (category.key(), json!(category.description())))
        .collect();
    let questions = json!({
        "action": {
            "type": "noul",
            "instructions": "Does this email need an action from the mailbox owner?",
            "criteria": {
                "true": "A person or a process waits for the mailbox owner to reply, decide, \
                         approve, sign, pay, schedule, review or complete a task.",
                "false": "The email is for information only, is automated or bulk mail, or \
                          any requested action is optional, such as a marketing call to action.",
            },
        },
        "category": {
            "type": "choice",
            "instructions": "Which category describes this email best?",
            "criteria": categories,
        },
    });
    match questions {
        Value::Object(questions) => questions,
        _ => unreachable!("the questions are an object"),
    }
}

/// A request with the model, the state and the questions.
pub fn request(
    state: serde_json::Map<String, Value>,
    questions: serde_json::Map<String, Value>,
) -> Value {
    json!({"model": MODEL, "state": state, "questions": questions})
}

#[cfg(test)]
fn request_body(me: &str, message: &Message) -> Value {
    request(state(me, message), questions())
}

pub fn parse_response(response: &Value) -> Result<Triage> {
    let answers = &response["answers"];
    let action = answers["action"]["noul"]
        .as_f64()
        .context("Jev response has no `action` answer")?;
    let chosen = answers["category"]["choice"]
        .as_str()
        .context("Jev response has no `category` answer")?;
    let category = Category::ALL
        .into_iter()
        .find(|category| category.key() == chosen)
        .with_context(|| format!("Jev chose an unknown category: {chosen}"))?;
    Ok(Triage { action, category })
}

/// Send a request and give the response. Blocks. Retries when the API is rate
/// limited (429) or overloaded (529).
pub fn ask(api_key: &str, body: &Value) -> Result<Value> {
    let mut attempt = 0;
    loop {
        let response = net::agent()
            .post(URL)
            .header("Authorization", format!("Bearer {api_key}"))
            .send_json(body);
        let busy = matches!(&response, Ok(r) if matches!(r.status().as_u16(), 429 | 529));
        if busy && attempt < 4 {
            attempt += 1;
            std::thread::sleep(Duration::from_millis(500 << attempt));
            continue;
        }
        return net::json(response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Message {
        Message {
            id: "m1".into(),
            from_name: "Ann Lee".into(),
            from_email: "ann@example.com".into(),
            to: "me@example.com".into(),
            subject: "Contract".into(),
            date: 0,
            snippet: String::new(),
            body: "x".repeat(BODY_CHARS + 100),
            html: None,
            unread: true,
            label_ids: Vec::new(),
            rfc_id: String::new(),
            references: String::new(),
            reply_to: String::new(),
            cc: String::new(),
            bcc: String::new(),
            attachments: Vec::new(),
            has_attachment: false,
        }
    }

    #[test]
    fn builds_the_request() {
        let body = request_body("me@example.com", &message());
        assert_eq!(body["model"], "jev-latest");
        assert_eq!(body["state"]["mailbox_owner"], "me@example.com");
        assert_eq!(body["state"]["body"].as_str().unwrap().len(), BODY_CHARS);
        assert_eq!(body["questions"]["action"]["type"], "noul");
        let category = &body["questions"]["category"];
        assert_eq!(category["type"], "choice");
        assert_eq!(
            category["criteria"].as_object().unwrap().len(),
            Category::ALL.len()
        );
        assert!(category["criteria"]["newsletter"].is_string());
    }

    #[test]
    fn parses_the_response() {
        let response = json!({
            "model": "jev-1.14.0",
            "answers": {
                "action": {"type": "noul", "noul": 0.93},
                "category": {
                    "type": "choice",
                    "choice": "update",
                    "confidence": 0.81,
                    "probabilities": {"update": 0.81, "notification": 0.19}
                }
            },
            "usage": {"input_tokens": 428, "output_tokens": 73}
        });
        let triage = parse_response(&response).unwrap();
        assert_eq!(triage.category, Category::Update);
        assert!(triage.needs_action());

        let quiet = Triage {
            action: 0.04,
            category: Category::Newsletter,
        };
        assert!(!quiet.needs_action());
    }

    #[test]
    fn rejects_an_unknown_category() {
        let response = json!({"answers": {
            "action": {"type": "noul", "noul": 0.1},
            "category": {"type": "choice", "choice": "spam"}
        }});
        assert!(parse_response(&response).is_err());
    }
}
