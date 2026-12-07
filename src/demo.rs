//! Fixture data for demo mode and the screenshot scenes. All names,
//! addresses and texts are invented. Times are relative to today, so the
//! list shows the same text all day.

use std::collections::HashMap;

use chrono::{Duration, Local, TimeZone};

use crate::attachments;
use crate::calendar::{Item, Span};
use crate::contacts::Contacts;
use crate::filters::{Action, Criteria, Filter};
use crate::gmail::{Attachment, AttachmentBody, Label, Message, Thread};
use crate::jev::{Category, Triage};

pub const ME: &str = "alex.morgan@example.com";
/// The display name of the account `ME`.
pub const NAME: &str = "Alex Morgan";

/// The photo of the account in a scene: an invented landscape, drawn as SVG.
pub fn photo() -> gpui_kit::Image {
    const SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='96' height='96' viewBox='0 0 96 96'>\
        <rect width='96' height='96' fill='#7cc4e8'/>\
        <circle cx='64' cy='34' r='14' fill='#ffd166'/>\
        <path d='M0 70 L30 44 L52 64 L70 50 L96 72 V96 H0 Z' fill='#2f855a'/>\
        <path d='M0 82 Q48 66 96 84 V96 H0 Z' fill='#276749'/></svg>";
    gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Svg, SVG.as_bytes().to_vec())
}

/// The signature of the send-as address billing@example.com.
pub const BILLING_SIGNATURE: &str = "<p><b>Fernhill Billing</b><br>Invoices and payments<br>billing@example.com</p>";

/// The send-as addresses of demo mode, as `settings.sendAs.list` gives them: the
/// account, a team address with a `Reply-To` and no signature, a billing address
/// with its own signature, and an address that waits for its verification.
pub fn aliases() -> Vec<crate::gmail::Alias> {
    crate::gmail::parse_aliases(&serde_json::json!({"sendAs": [
        {"sendAsEmail": ME, "displayName": "Alex Morgan", "isPrimary": true, "isDefault": true,
         "signature": SIGNATURE, "verificationStatus": "accepted"},
        {"sendAsEmail": "team@example.com", "displayName": "Fernhill Team",
         "replyToAddress": "hello@example.com", "verificationStatus": "accepted"},
        {"sendAsEmail": "billing@example.com", "displayName": "Fernhill Billing",
         "signature": BILLING_SIGNATURE, "verificationStatus": "accepted"},
        {"sendAsEmail": "new@example.com", "displayName": "New Address", "verificationStatus": "pending"},
    ]}))
}

/// A signature as signature generators write it: nested tables, inline
/// styles and a logo. The logo is a `data:` image, so a capture needs no
/// network.
pub const SIGNATURE: &str = r#"<div dir="ltr"><table cellpadding="0" cellspacing="0" border="0" style="font-family:Arial,Helvetica,sans-serif;font-size:13px;color:#33373d;border-collapse:collapse">
<tbody>
<tr><td colspan="2" style="padding:0 0 12px 0;color:#33373d">Best regards,</td></tr>
<tr><td colspan="2" style="padding:0 0 2px 0"><span style="font-size:16px;font-weight:bold;color:#14532d">Alex Morgan</span></td></tr>
<tr><td colspan="2" style="padding:0 0 10px 0;color:#6b7280">Product Lead · Fernhill Studio</td></tr>
<tr><td colspan="2" style="padding:0 0 14px 0"><a href="https://example.com/book" style="display:inline-block;padding:6px 12px;border-radius:4px;background:#14532d;color:#ffffff;text-decoration:none;font-weight:bold">Book a call &rarr;</a></td></tr>
<tr>
<td valign="top" style="padding:0 14px 0 0;border-right:2px solid #86efac"><img src="data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSI2NCIgaGVpZ2h0PSI2NCIgdmlld0JveD0iMCAwIDY0IDY0Ij48cmVjdCB3aWR0aD0iNjQiIGhlaWdodD0iNjQiIHJ4PSIxMiIgZmlsbD0iIzE0NTMyZCIvPjxwYXRoIGQ9Ik0zMiAxMiBMNTAgNDYgSDE0IFoiIGZpbGw9IiM4NmVmYWMiLz48cGF0aCBkPSJNMzIgMjYgTDQyIDQ2IEgyMiBaIiBmaWxsPSIjMjJjNTVlIi8+PHJlY3QgeD0iMzAiIHk9IjQ0IiB3aWR0aD0iNCIgaGVpZ2h0PSI4IiBmaWxsPSIjODZlZmFjIi8+PC9zdmc+" width="64" height="64" alt="Fernhill Studio" style="display:block;border:0"></td>
<td valign="top" style="padding:0 0 0 14px">
<table cellpadding="0" cellspacing="0" border="0" style="font-size:12px;line-height:18px;color:#4b5563">
<tbody>
<tr><td style="font-style:italic;color:#15803d;padding:0 0 4px 0">Design that ships.</td></tr>
<tr><td>Fernhill Studio Ltd.</td></tr>
<tr><td>12 Harbour Lane</td></tr>
<tr><td>Example City 10115</td></tr>
<tr><td>+1 555 0100</td></tr>
<tr><td style="padding:4px 0 0 0"><a href="https://example.com" style="color:#15803d;text-decoration:none;font-weight:bold">www.example.com</a></td></tr>
</tbody>
</table>
</td>
</tr>
</tbody>
</table></div>"#;

pub struct Fixture {
    /// The threads of the inbox, archived threads, and those of Trash and of Spam.
    pub threads: Vec<Thread>,
    pub triage: HashMap<String, Triage>,
    /// The Gmail labels, with the `Fax/*` labels and the user's own labels.
    pub labels: Vec<Label>,
    pub contacts: Contacts,
}

/// Milliseconds for `days` before today, at `hour:minute` local time.
fn at(days: i64, hour: u32, minute: u32) -> i64 {
    let day = Local::now().date_naive() - Duration::days(days);
    let time = day.and_hms_opt(hour, minute, 0).expect("a valid time");
    Local
        .from_local_datetime(&time)
        .earliest()
        .expect("a local time")
        .timestamp_millis()
}

struct Mail {
    from: (&'static str, &'static str),
    to: &'static str,
    cc: &'static str,
    bcc: &'static str,
    subject: &'static str,
    date: i64,
    body: &'static str,
    html: Option<&'static str>,
    unread: bool,
    attachments: Vec<Attachment>,
}

impl Mail {
    fn with(self, attachments: Vec<Attachment>) -> Self {
        Self {
            attachments,
            ..self
        }
    }
}

fn thread(id: &str, labels: &[&str], mails: Vec<Mail>) -> Thread {
    let messages = mails
        .into_iter()
        .enumerate()
        .map(|(index, mail)| Message {
            has_attachment: mail.attachments.iter().any(|a| a.content_id.is_none()),
            attachments: mail.attachments,
            id: format!("{id}-{index}"),
            from_name: mail.from.0.into(),
            from_email: mail.from.1.into(),
            to: mail.to.into(),
            cc: mail.cc.into(),
            bcc: mail.bcc.into(),
            subject: mail.subject.into(),
            date: mail.date,
            snippet: mail.body.lines().next().unwrap_or_default().into(),
            body: mail.body.into(),
            html: mail.html.map(str::to_string),
            unread: mail.unread,
            label_ids: ["INBOX"]
                .iter()
                .chain(labels)
                .map(|l| l.to_string())
                .collect(),
            rfc_id: format!("<{id}-{index}@example.com>"),
            // Each message answers the one before it.
            references: (0..index)
                .map(|before| format!("<{id}-{before}@example.com>"))
                .collect::<Vec<_>>()
                .join(" "),
            reply_to: String::new(),
        })
        .collect();
    Thread {
        id: id.into(),
        messages,
    }
}

fn mail(
    from: (&'static str, &'static str),
    subject: &'static str,
    date: i64,
    body: &'static str,
) -> Mail {
    Mail {
        from,
        to: ME,
        cc: "",
        bcc: "",
        subject,
        date,
        body,
        html: None,
        unread: false,
        attachments: Vec::new(),
    }
}

/// A small generated PNG: a round yellow mark and two bars on blue.
const LOGO_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAPAAAABACAIAAACr/W2wAAABK0lEQVR42u3cXQ3CMBSA0TmpD0RgAWnY4BUTCMEAkPDGEiBr193bnZtPQXuyLPvpVA4naZgmSyCgJaAloCWgBbQEtAS0BLQEtICWgJaAltKDvl+PVlyJQb8Ef88GKAHon47JVhrQCzQzrYigF1PGWuFAN9HMtEKAbqiZaW0MurlmpgX0Zw+z9aQEvZLmetM8AR1Lc6VpnoAG2gANtBkDdAfNNaZ5AhpoAzTQBmhvWAS0tBrobpqZliu0gAZaQAMtoDuBPl9uegc00EDv8nvoyPcbHAMNNNBAAw30SL9ghX2+wTHQfpIV0EDLuRw0y8lJUkfQxdl2Ggx0JWuboYigi/OhNRjo/2XbAGUCPfdtxTUOaAloCWgBLQEtAS0BLQEtoCWgJaAloCWgtZ+eFJlkdL4gzD4AAAAASUVORK5CYII=";

const CHECKLIST: &str = "Launch checklist\n\n- Final deck to the board\n- Budget sign-off\n- Kickoff on 12 January\n";

fn logo() -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(LOGO_PNG)
        .expect("valid base64")
}

/// Bytes for a demo file of `size` bytes: lines of invented text.
pub fn file_bytes(size: u64) -> Vec<u8> {
    let line = b"Fax demo file. The text is invented.\n";
    line.iter().copied().cycle().take(size as usize).collect()
}

/// The files that the paperclip attaches in demo mode, in place of the
/// open panel: one with a name in ASCII and one with a long name that is
/// not ASCII.
pub fn attachable() -> Vec<crate::attach::Attached> {
    use crate::attach::Attached;
    vec![
        Attached::bytes("Halden proposal.pdf", "application/pdf", file_bytes(184_000)),
        Attached::bytes(
            "Übersicht März 2026, Zeitplan, Budget und Personal für das Halden-Projekt.png",
            "image/png",
            logo(),
        ),
    ]
}

/// A file that Gmail gives as an attachment id. Demo mode has no network, so
/// "Open" and "Save" fail for it.
fn remote(part_id: &str, name: &str, mime_type: &str, size: u64) -> Attachment {
    Attachment {
        part_id: part_id.into(),
        name: name.into(),
        mime_type: mime_type.into(),
        size,
        content_id: None,
        inline: false,
        body: AttachmentBody::Id(format!("demo-{part_id}")),
    }
}

/// A file whose bytes came with the message.
fn local(part_id: &str, name: &str, mime_type: &str, bytes: Vec<u8>) -> Attachment {
    Attachment {
        part_id: part_id.into(),
        name: name.into(),
        mime_type: mime_type.into(),
        size: bytes.len() as u64,
        content_id: None,
        inline: false,
        body: AttachmentBody::Data(bytes),
    }
}

const RECEIPT: &str = r#"<div style="font-family:Helvetica,Arial,sans-serif;color:#1f2933;padding:8px">
<img src="cid:logo@cobalt.example.com" width="240" height="64" alt="Cobalt Coffee" style="display:block;border-radius:6px">
<p style="margin:20px 0 8px">Thanks for your visit.</p>
<table cellpadding="4" style="border-collapse:collapse;font-size:14px">
<tr><td>Flat white, oat milk</td><td align="right">4.20</td></tr>
<tr><td>Almond croissant</td><td align="right">3.10</td></tr>
<tr><td style="border-top:1px solid #cbd2d9"><b>Total</b></td><td align="right" style="border-top:1px solid #cbd2d9"><b>7.30</b></td></tr>
</table>
</div>"#;

const MAYA: (&str, &str) = ("Maya Okafor", "maya.okafor@example.com");
const ALEX: (&str, &str) = ("Alex Morgan", ME);
const THEO: &str = "Theo Brandt <theo.brandt@example.com>";

const NEWSLETTER: &str = r#"<table width="100%" cellpadding="0" cellspacing="0" style="font-family:Georgia,serif;color:#1d1d1f">
<tr><td style="padding:24px 0;border-bottom:3px solid #1d1d1f">
<div style="font-size:12px;letter-spacing:2px;text-transform:uppercase;color:#6e6e73">The Weekly Byte · Issue 142</div>
<h1 style="margin:8px 0 0;font-size:30px">Rust on the desktop</h1>
</td></tr>
<tr><td style="padding:20px 0;font-size:16px;line-height:1.6">
<p>Hello reader,</p>
<p>This week we look at three native apps that moved from Electron to Rust, and what the teams learned about memory, start time and font rendering.</p>
<h2 style="font-size:20px;margin:24px 0 8px">In this issue</h2>
<ul>
<li><b>Cold start in 80 ms</b>: how a notes app cut its launch time.</li>
<li><b>GPU text</b>: why glyph atlases still matter.</li>
<li><b>Packaging</b>: signing and notarizing without tears.</li>
</ul>
<p style="margin:28px 0"><a href="https://example.com/issue-142" style="background:#0071e3;color:#ffffff;padding:12px 20px;border-radius:6px;text-decoration:none;font-family:Helvetica,Arial,sans-serif">Read the full issue</a></p>
<blockquote style="margin:0;padding:12px 16px;border-left:4px solid #d2d2d7;color:#424245">"The fastest code is the code that never loads a browser engine." — a reader</blockquote>
</td></tr>
<tr><td style="padding:16px 0;border-top:1px solid #d2d2d7;font-size:12px;color:#86868b">You get this mail because you subscribed at example.com. <a href="https://example.com/unsubscribe" style="color:#86868b">Unsubscribe</a></td></tr>
</table>"#;

const SALE: &str = r#"<div style="font-family:Helvetica,Arial,sans-serif;text-align:center;background:#f4efe6;padding:32px">
<div style="font-size:13px;color:#7a5c3e;letter-spacing:1px">NORTHWIND OUTFITTERS</div>
<h1 style="font-size:36px;color:#2f2418;margin:12px 0">Winter sale: 30% off</h1>
<p style="color:#5a4632">Jackets, boots and wool layers. Until Sunday.</p>
<a href="https://example.com/sale" style="display:inline-block;margin-top:12px;background:#2f2418;color:#fff;padding:10px 24px;border-radius:999px;text-decoration:none">Shop the sale</a>
</div>"#;

/// `count` older inbox threads, newest first, older than each thread of `fixture`.
/// They fill the pages after the first one.
/// Replies with quotes, as Gmail, Apple Mail and Outlook write them. The view
/// hides the trailing quote of each reply.
const VENUE_ASK: &str = r##"<div dir="ltr">Hi Alex,<br><br>For the spring workshop we have two venues: the boathouse and the old library. Which one do you prefer?<br><br>Theo</div>"##;
const VENUE_REPLY: &str = r##"<div dir="ltr">The library. It has a projector and quiet rooms for the breakout groups.<br><br>Alex</div><br><div class="gmail_quote gmail_quote_container"><div dir="ltr" class="gmail_attr">On Mon, 3 Nov 2026 at 10:12, Theo Brandt &lt;theo.brandt@example.com&gt; wrote:<br></div><blockquote class="gmail_quote" style="margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex"><div dir="ltr">Hi Alex,<br><br>For the spring workshop we have two venues: the boathouse and the old library. Which one do you prefer?<br><br>Theo</div></blockquote></div>"##;
const VENUE_DONE: &str = r##"<div dir="ltr">Good choice. I booked the library for 12 March, from 9:00 to 17:00. The catering comes at noon.<br><br>Theo</div><br><div class="gmail_quote gmail_quote_container"><div dir="ltr" class="gmail_attr">On Mon, 3 Nov 2026 at 11:40, Alex Morgan &lt;alex.morgan@example.com&gt; wrote:<br></div><blockquote class="gmail_quote" style="margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex"><div dir="ltr">The library. It has a projector and quiet rooms for the breakout groups.<br><br>Alex</div><br><div class="gmail_quote"><div dir="ltr" class="gmail_attr">On Mon, 3 Nov 2026 at 10:12, Theo Brandt &lt;theo.brandt@example.com&gt; wrote:<br></div><blockquote class="gmail_quote" style="margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex"><div dir="ltr">Hi Alex,<br><br>For the spring workshop we have two venues: the boathouse and the old library. Which one do you prefer?<br><br>Theo</div></blockquote></div></blockquote></div>"##;
const PHOTOS_REPLY: &str = r##"<body style="overflow-wrap: break-word; -webkit-nbsp-mode: space; line-break: after-white-space;">Thanks, they look great. I will use two of them in the report.<div><br></div><div>Lena<br><div><br><blockquote type="cite"><div>On 4 Nov 2026, at 14:05, Alex Morgan &lt;alex.morgan@example.com&gt; wrote:</div><br class="Apple-interchange-newline"><div><div>Hi Lena,</div><div><br></div><div>Here are the photos from the kickoff. Use what you like.</div><div><br></div><div>Alex</div></div></blockquote></div><br></div></body>"##;
const BUDGET_REPLY: &str = r##"<div class="elementToProof" style="font-family:Aptos,Calibri,Helvetica,sans-serif;font-size:12pt;color:rgb(0,0,0)">Approved. Please book the hours on project 4471.</div><div class="elementToProof" style="font-family:Aptos,Calibri,Helvetica,sans-serif;font-size:12pt;color:rgb(0,0,0)"><br>Marco</div><div id="appendonsend"></div><hr style="display:inline-block;width:98%" tabindex="-1"><div id="divRplyFwdMsg" dir="ltr"><font face="Calibri, sans-serif" style="font-size:11pt" color="#000000"><b>From:</b> Alex Morgan &lt;alex.morgan@example.com&gt;<br><b>Sent:</b> Wednesday, 5 November 2026 09:30<br><b>To:</b> Marco Anand &lt;marco.anand@example.com&gt;<br><b>Subject:</b> Budget for Q1</font><div>&nbsp;</div></div><div><div>Hi Marco,</div><div><br></div><div>Can you approve 40 hours for the design work in Q1?</div><div><br></div><div>Alex</div></div>"##;
const CHAIRS_FORWARD: &str = r##"<div dir="ltr">Alex, this is the offer that I mentioned. What do you think?<br><br>Theo<br><br><div class="gmail_quote gmail_quote_container"><div dir="ltr" class="gmail_attr">---------- Forwarded message ---------<br>From: <strong class="gmail_sendername" dir="auto">Seatwell Sales</strong> <span dir="auto">&lt;sales@example.com&gt;</span><br>Date: Mon, 10 Nov 2026 at 08:15<br>Subject: Offer for the new office chairs<br>To: &lt;theo.brandt@example.com&gt;<br></div><br><br><div>Dear Theo,<br><br>Twelve chairs of the model Arc cost 3,480 EUR, with delivery in two weeks.<br><br>Seatwell Sales</div></div></div>"##;

/// A mail that tries to leave the mail view, load remote content and run
/// script. The check scene `check-mail-view` uses it.
const HOSTILE: &str = r##"<p id="lead">This mail tries to leave the mail view.</p>
<meta http-equiv="refresh" content="0;url=data:text/html,HIJACK">
<link rel="stylesheet" href="data:text/css,%23csp%7Bcolor:rgb(255,0,0)%7D">
<p id="csp">This text is not red.</p>
<p><a id="data-link" href="data:text/html,HIJACK">A data link</a> <a id="blank-link" href="about:blank">A blank link</a> <a id="file-link" href="file:///etc/hosts">A file link</a></p>
<img id="remote" src="https://example.com/pixel.png" width="8" height="8" alt="">
<img id="handler" src="cid:missing@example.com" onerror="document.title='HIJACK'" alt="">
<img id="cid" src="cid:logo@example.com" alt="">
<script>document.title = 'HIJACK'</script>
<div class="gmail_quote">On Mon, 3 Nov 2026 at 09:00, Alex Morgan &lt;alex.morgan@example.com&gt; wrote:<br><blockquote class="gmail_quote">Earlier text of the thread.</blockquote></div>"##;

/// A mail with a full colored design: a dark header, a photo with saturated
/// colors, a light callout, a colored button, a block with a background image
/// and white text, an emoji and a grey footer. The images are `data:` URLs, so
/// a capture needs no network. The scenes `mail-colors-*` use it.
const FESTIVAL: &str = r#"<table width="100%" cellpadding="0" cellspacing="0" style="font-family:Helvetica,Arial,sans-serif;background:#ffffff;max-width:600px">
<tr><td style="background:#1e1b4b;color:#ffffff;padding:18px 24px;font-size:20px;font-weight:bold">Harbor Lights Festival <span style="color:#fbbf24">&#9733;</span></td></tr>
<tr><td><img id="photo" src="data:image/svg+xml;base64,PHN2ZyB4bWxucz0naHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmcnIHdpZHRoPSc2MDAnIGhlaWdodD0nMTYwJyB2aWV3Qm94PScwIDAgNjAwIDE2MCc+PGRlZnM+PGxpbmVhckdyYWRpZW50IGlkPSdzJyB4MT0nMCcgeTE9JzAnIHgyPScwJyB5Mj0nMSc+PHN0b3Agb2Zmc2V0PScwJyBzdG9wLWNvbG9yPScjZmY3YTU5Jy8+PHN0b3Agb2Zmc2V0PScxJyBzdG9wLWNvbG9yPScjZmZkMTY2Jy8+PC9saW5lYXJHcmFkaWVudD48L2RlZnM+PHJlY3Qgd2lkdGg9JzYwMCcgaGVpZ2h0PScxNjAnIGZpbGw9J3VybCgjcyknLz48Y2lyY2xlIGN4PSc0NzAnIGN5PSc3MCcgcj0nMzQnIGZpbGw9JyNmZmY0YzInLz48cmVjdCB5PScxMTInIHdpZHRoPSc2MDAnIGhlaWdodD0nNDgnIGZpbGw9JyMxZDRlZDgnLz48cmVjdCB4PSc0MCcgeT0nNjAnIHdpZHRoPSc0MCcgaGVpZ2h0PSc1MicgZmlsbD0nI2ZmMDAwMCcvPjxyZWN0IHg9JzkwJyB5PSc3MCcgd2lkdGg9JzQwJyBoZWlnaHQ9JzQyJyBmaWxsPScjMDBjMDAwJy8+PHJlY3QgeD0nMTQwJyB5PSc1MCcgd2lkdGg9JzQwJyBoZWlnaHQ9JzYyJyBmaWxsPScjMDAwMGZmJy8+PHJlY3QgeD0nMTkwJyB5PSc4MCcgd2lkdGg9JzQwJyBoZWlnaHQ9JzMyJyBmaWxsPScjZmZkMDAwJy8+PC9zdmc+" width="600" height="160" alt="The harbor at sunset" style="display:block;width:100%;height:auto"></td></tr>
<tr><td style="padding:24px;color:#374151;font-size:15px;line-height:1.5">
<h1 style="margin:0 0 8px;font-size:24px;color:#111827">Three nights of music by the water &#127926;</h1>
<p style="margin:0 0 12px">Tickets for the summer festival are on sale now. Forty bands play on two stages at the old harbor.</p>
<div style="background:#fef3c7;border-left:4px solid #f59e0b;padding:12px 16px;color:#92400e;margin:16px 0">The early bird price ends on Friday.</div>
<a href="https://example.com/tickets" style="display:inline-block;background:#e11d48;color:#ffffff;padding:12px 28px;border-radius:6px;text-decoration:none;font-weight:bold">Get tickets</a>
<p style="margin:16px 0 0">See the <a href="https://example.com/lineup" style="color:#2563eb">full line-up</a> and the <span style="color:#059669;font-weight:bold">green travel</span> options.</p>
</td></tr>
<tr><td id="night" style="background-image:url(data:image/svg+xml;base64,PHN2ZyB4bWxucz0naHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmcnIHdpZHRoPSc2MDAnIGhlaWdodD0nMTIwJyB2aWV3Qm94PScwIDAgNjAwIDEyMCc+PGRlZnM+PGxpbmVhckdyYWRpZW50IGlkPSduJyB4MT0nMCcgeTE9JzAnIHgyPScxJyB5Mj0nMSc+PHN0b3Agb2Zmc2V0PScwJyBzdG9wLWNvbG9yPScjMGYxNzJhJy8+PHN0b3Agb2Zmc2V0PScxJyBzdG9wLWNvbG9yPScjNmQyOGQ5Jy8+PC9saW5lYXJHcmFkaWVudD48L2RlZnM+PHJlY3Qgd2lkdGg9JzYwMCcgaGVpZ2h0PScxMjAnIGZpbGw9J3VybCgjbiknLz48Y2lyY2xlIGN4PSc1MjAnIGN5PSczMCcgcj0nMycgZmlsbD0nI2ZmZicvPjxjaXJjbGUgY3g9JzQ3MCcgY3k9JzYwJyByPScyJyBmaWxsPScjZmZmJy8+PGNpcmNsZSBjeD0nNTYwJyBjeT0nODAnIHI9JzInIGZpbGw9JyNmZmYnLz48L3N2Zz4=);background-size:cover;padding:28px 24px;color:#ffffff;font-size:18px;font-weight:bold">The camp site opens at noon on day one.</td></tr>
<tr><td style="background:#f3f4f6;padding:16px 24px;color:#6b7280;font-size:12px">You get this mail because you signed up at example.com. <a href="https://example.com/unsubscribe" style="color:#6b7280">Unsubscribe</a></td></tr>
</table>"#;

/// An archived mail with the colored design `FESTIVAL`.
pub fn festival() -> Thread {
    let mut thread = thread(
        "festival",
        &[],
        vec![Mail {
            html: Some(FESTIVAL),
            ..mail(
                ("Harbor Lights", "news@example.com"),
                "Three nights of music by the water",
                at(2, 10, 0),
                "Tickets for the summer festival are on sale now.",
            )
        }],
    );
    thread.messages[0].label_ids.retain(|label| label != "INBOX");
    thread
}

/// The thread of `HOSTILE`, archived.
pub fn hostile() -> Thread {
    let mut hostile = thread(
        "hostile",
        &[],
        vec![Mail {
            html: Some(HOSTILE),
            ..mail(
                ("Mallory Test", "mallory@example.com"),
                "A mail that tries to leave the mail view",
                at(40, 9, 0),
                "This mail tries to leave the mail view.",
            )
        }
        .with(vec![Attachment {
            content_id: Some("logo@example.com".into()),
            inline: true,
            ..local("1", "logo.png", "image/png", logo())
        }])],
    );
    hostile.messages[0].label_ids.retain(|label| label != "INBOX");
    hostile
}

/// The calendar part of an invite from Theo, as Google Calendar sends it.
/// `invite_thread` sets its `METHOD`. Gmail gives the part without a file name
/// the name `attachment.ics` (`attachments::fallback_name`).
const INVITE: &str = "BEGIN:VCALENDAR\r\n\
PRODID:-//Example//Calendar 1.0//EN\r\n\
VERSION:2.0\r\n\
METHOD:REQUEST\r\n\
BEGIN:VTIMEZONE\r\n\
TZID:Europe/Berlin\r\n\
BEGIN:STANDARD\r\n\
DTSTART:19701025T030000\r\n\
TZOFFSETFROM:+0200\r\n\
TZOFFSETTO:+0100\r\n\
END:STANDARD\r\n\
END:VTIMEZONE\r\n\
BEGIN:VEVENT\r\n\
DTSTART;TZID=Europe/Berlin:20270114T100000\r\n\
DTEND;TZID=Europe/Berlin:20270114T113000\r\n\
UID:spring-workshop-planning@example.com\r\n\
ORGANIZER;CN=Theo Brandt:mailto:theo.brandt@example.com\r\n\
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED;CN=Theo Brandt:\r\n \
 mailto:theo.brandt@example.com\r\n\
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE\r\n \
 ;CN=Alex Morgan:mailto:alex.morgan@example.com\r\n\
ATTENDEE;PARTSTAT=ACCEPTED;CN=Maya Okafor:mailto:maya.okafor@example.com\r\n\
ATTENDEE;PARTSTAT=TENTATIVE;CN=Lena Fischer:mailto:lena.fischer@example.com\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION;CN=Priya Shah:mailto:priya.shah@example.com\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION;CN=Marco Anand:mailto:marco.anand@example.com\r\n\
SUMMARY:Spring workshop planning\r\n\
LOCATION:Old library\\, room 2\\, Harbor Street 12\r\n\
DESCRIPTION:<b>Agenda</b>: venues\\, catering and the breakout groups. <a href=\"https://example.com/join\">Join</a>\r\n\
SEQUENCE:0\r\n\
STATUS:CONFIRMED\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

fn invite_thread(id: &str, method: &str, subject: &'static str, body: &'static str) -> Thread {
    calendar_thread(id, INVITE.replace("METHOD:REQUEST", method), subject, body)
}

fn calendar_thread(id: &str, part: String, subject: &'static str, body: &'static str) -> Thread {
    // Gmail gives both parts. `gmail::parse_message` drops the copy, as here.
    let mut files = vec![
        local("1", "attachment.ics", "text/calendar", part.clone().into_bytes()),
        local("2", "invite.ics", "application/ics", part.into_bytes()),
    ];
    attachments::drop_calendar_copies(&mut files);
    thread(
        id,
        &[],
        vec![Mail {
            to: "Alex Morgan <alex.morgan@example.com>, Maya Okafor <maya.okafor@example.com>",
            ..mail(("Theo Brandt", "theo.brandt@example.com"), subject, at(0, 8, 40), body)
        }
        .with(files)],
    )
}

/// An invite to an event, in the inbox. The scenes of `invite` add it.
pub fn invite() -> Thread {
    invite_thread(
        "invite",
        "METHOD:REQUEST",
        "Invitation: Spring workshop planning @ Thu 14 Jan 2027 10:00 – 11:30 (CET)",
        "Theo Brandt has invited you to an event.\n\nSpring workshop planning\nThursday 14 January 2027, 10:00 – 11:30 (Central European Time - Berlin)\nOld library, room 2, Harbor Street 12",
    )
}

/// An invite with a second calendar file that has other content: the file list
/// shows `invite.ics` and `agenda.ics`.
pub fn invite_with_agenda() -> Thread {
    let mut thread = invite_thread(
        "invite-agenda",
        "METHOD:REQUEST",
        "Invitation: Spring workshop planning @ Thu 14 Jan 2027 10:00 – 11:30 (CET)",
        "Theo Brandt has invited you to an event.\n\nSpring workshop planning\nThursday 14 January 2027, 10:00 – 11:30 (Central European Time - Berlin)\nOld library, room 2, Harbor Street 12",
    );
    let agenda = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:agenda-day@example.com\r\nSUMMARY:Agenda day\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    thread.messages[0].attachments.push(local("3", "agenda.ics", "text/calendar", agenda.as_bytes().to_vec()));
    thread
}

/// An invite from an organizer in New York, as Outlook and Zoom send it: a
/// `VTIMEZONE` with a Windows name and yearly rules.
pub fn invite_other_zone() -> Thread {
    let zone = "BEGIN:VTIMEZONE\r\n\
TZID:Eastern Standard Time\r\n\
BEGIN:STANDARD\r\n\
DTSTART:16010101T020000\r\n\
TZOFFSETFROM:-0400\r\n\
TZOFFSETTO:-0500\r\n\
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11\r\n\
END:STANDARD\r\n\
BEGIN:DAYLIGHT\r\n\
DTSTART:16010101T020000\r\n\
TZOFFSETFROM:-0500\r\n\
TZOFFSETTO:-0400\r\n\
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3\r\n\
END:DAYLIGHT\r\n\
END:VTIMEZONE\r\n";
    let start = INVITE.find("BEGIN:VTIMEZONE").unwrap_or_default();
    let end = INVITE.find("BEGIN:VEVENT").unwrap_or_default();
    let part = format!("{}{zone}{}", &INVITE[..start], &INVITE[end..])
        .replace("DTSTART;TZID=Europe/Berlin:20270114T100000", "DTSTART;TZID=Eastern Standard Time:20261210T083000")
        .replace("DTEND;TZID=Europe/Berlin:20270114T113000", "DTEND;TZID=Eastern Standard Time:20261210T090000")
        .replace("UID:spring-workshop-planning@example.com", "UID:vendor-call@example.com")
        .replace("SUMMARY:Spring workshop planning", "SUMMARY:Vendor call")
        .replace("LOCATION:Old library\\, room 2\\, Harbor Street 12", "LOCATION:Video call");
    calendar_thread(
        "invite-other-zone",
        part,
        "Invitation: Vendor call @ Thu 10 Dec 2026 08:30 – 09:00 (EST)",
        "Theo Brandt has invited you to an event.\n\nVendor call\nThursday 10 December 2026, 08:30 – 09:00 (Eastern Standard Time)\nVideo call",
    )
}

/// The organizer cancelled the event of `invite`.
pub fn cancelled_invite() -> Thread {
    invite_thread(
        "invite-cancelled",
        "METHOD:CANCEL",
        "Cancelled event: Spring workshop planning @ Thu 14 Jan 2027 10:00 – 11:30 (CET)",
        "This event has been cancelled and removed from your calendar.\n\nSpring workshop planning\nThursday 14 January 2027, 10:00 – 11:30 (Central European Time - Berlin)",
    )
}

/// The events of the user on the day of a demo invite at `span`, as
/// `calendar::day` gives them: an event of the whole day, an event before the
/// invite, an event that overlaps its end, and a free event after it. The
/// times are relative to the invite, so the rows do not depend on the zone of
/// the Mac.
pub fn agenda(span: Span) -> Vec<Item> {
    let start = match span {
        Span::Time(start, _) => start,
        Span::Days(first, _) => Local
            .from_local_datetime(&first.and_hms_opt(10, 0, 0).unwrap_or_default())
            .earliest()
            .map_or_else(chrono::Utc::now, |at| at.to_utc()),
    };
    let day = start.with_timezone(&Local).date_naive();
    let item = |uid: &str, title: &str, span: Span, free: bool| Item {
        uid: format!("{uid}@example.com"),
        title: title.into(),
        span,
        free,
    };
    let at = |from: i64, to: i64| Span::Time(start + Duration::minutes(from), start + Duration::minutes(to));
    vec![
        item("freeze", "Release freeze", Span::Days(day, day.succ_opt().unwrap_or(day)), false),
        item("standup", "Daily standup", at(-90, -75), false),
        item("review", "Design review with Maya", at(60, 120), false),
        item("walk", "Lunch walk", at(150, 180), true),
    ]
}

/// An archived thread with a body of about 3 MB and one inline image of
/// about 4.9 MB. Its page is a `data:` URL of about 12.7 MB. The check scene
/// `check-mail-large` uses it.
pub fn large() -> Thread {
    large_mail("large", 1)
}

/// An archived thread with a body of about 3 MB and four inline images of
/// about 4.9 MB each: the most images that the mail view shows
/// (`attachments::MAX_IMAGES`). As a `data:` URL, its page has about 38.9 MB.
/// The check scene `check-mail-huge` uses it.
pub fn huge() -> Thread {
    large_mail("huge", 4)
}

/// A thread with a body of about 3 MB and `images` inline images of about
/// 4.9 MB each. Each image is the logo, with bytes after its end.
fn large_mail(id: &str, images: usize) -> Thread {
    let mut html = String::new();
    for image in 0..images {
        html.push_str(&format!("<img src=\"cid:large-{image}@example.com\" alt=\"\">"));
    }
    let mut paragraph = 0;
    while html.len() < 3_000_000 {
        paragraph += 1;
        html.push_str(&format!(
            "<p>Paragraph {paragraph} of the large test mail. The text is invented.</p>"
        ));
    }
    html.push_str("<p id=\"end\">The end of the large test mail.</p>");
    let image = || {
        let mut bytes = logo();
        bytes.resize(4_900_000, b'.');
        bytes
    };
    let mut large = thread(
        id,
        &[],
        vec![
            mail(
                ("Pat Example", "pat@example.com"),
                "A large mail",
                at(41, 9, 0),
                "A large mail.",
            )
            .with(
                (0..images)
                    .map(|index| Attachment {
                        content_id: Some(format!("large-{index}@example.com")),
                        inline: true,
                        ..local(&index.to_string(), "large.png", "image/png", image())
                    })
                    .collect(),
            ),
        ],
    );
    large.messages[0].html = Some(html);
    large.messages[0].label_ids.retain(|label| label != "INBOX");
    large
}

pub fn older(count: usize) -> Vec<Thread> {
    const SENDERS: [(&str, &str); 4] = [
        ("Marco Anand", "marco.anand@example.com"),
        ("Anna Lindqvist", "anna.lindqvist@example.com"),
        ("Andrés Molina", "andres.molina@example.com"),
        ("Team updates", "team@example.com"),
    ];
    const SUBJECTS: [&str; 4] = [
        "Weekly report",
        "Notes from the design review",
        "Question about the timeline",
        "Team update",
    ];
    (0..count)
        .map(|n| {
            let body = "An older message of the inbox.";
            let date = at(30 + n as i64, 10, 0);
            let mut older = thread(
                &format!("older-{n}"),
                &[],
                vec![mail(SENDERS[n % 4], SUBJECTS[n % 4], date, body)],
            );
            older.messages[0].subject = format!("{} {}", SUBJECTS[n % 4], count - n);
            older
        })
        .collect()
}

pub fn fixture() -> Fixture {
    let mut threads = vec![
        thread(
            "contract",
            &["L-clients"],
            vec![
                Mail {
                    cc: THEO,
                    ..mail(
                        MAYA,
                        "Contract review before Friday",
                        at(2, 16, 5),
                        "Hi Alex,\n\nThe draft contract for the Halden project is attached in the shared folder. \
Can you read sections 4 and 7 before Friday? Section 7 has the new payment terms.\n\nThanks,\nMaya",
                    )
                },
                Mail {
                    to: "Maya Okafor <maya.okafor@example.com>",
                    cc: THEO,
                    ..mail(
                        ALEX,
                        "Re: Contract review before Friday",
                        at(1, 9, 12),
                        "Hi Maya,\n\nI read section 4. It looks fine. Section 7 says 60 days. We agreed on 30. \
Can you check with legal?\n\nAlex",
                    )
                },
                Mail {
                    unread: true,
                    to: "Alex Morgan <alex.morgan@example.com>, Lena Fischer <lena.fischer@example.com>",
                    cc: THEO,
                    ..mail(
                        MAYA,
                        "Re: Contract review before Friday",
                        at(0, 8, 47),
                        "Good catch. Legal changed it to 30 days. The new draft is in the folder.\n\n\
One open point: they want a fixed start date. Is 12 January possible for your team?\n\n\
Maya\n\n> Section 7 says 60 days. We agreed on 30.",
                    )
                },
            ],
        ),
        thread(
            "roadmap",
            &[],
            vec![Mail {
                unread: true,
                ..mail(
                    ("Theo Brandt", "theo.brandt@example.com"),
                    "Q4 roadmap: need your sign-off",
                    at(0, 10, 2),
                    "Alex, the roadmap deck is final. Can you sign off today so that I can send it to the board?",
                )
            }
            .with(vec![
                remote("1", "Q4 roadmap.pdf", "application/pdf", 2_412_000),
                remote(
                    "2",
                    "Board summary - revenue, hiring and infrastructure plan for the next four quarters (FINAL v3).xlsx",
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                    186_000,
                ),
                local("3", "timeline.png", "image/png", logo()),
                local("4", "launch-checklist.txt", "text/plain", CHECKLIST.as_bytes().to_vec()),
                remote("5", "brand-assets.zip", "application/zip", 14_800_000),
            ])],
        ),
        thread(
            "standup",
            &[],
            vec![mail(
                // As Google Groups writes the sender of a group mail.
                ("'Priya Nair' via Design Team", "design-team@example.com"),
                "Can you lead the standup on Monday?",
                at(0, 7, 30),
                "I am at the dentist on Monday morning. Could you lead the standup? The notes are in the usual doc.",
            )],
        ),
        thread(
            "invoice",
            &["L-clients"],
            vec![
                mail(
                    ("Lena Fischer", "lena.fischer@example.com"),
                    "Invoice 2318: two items are wrong",
                    at(1, 15, 40),
                    "Hello Alex,\n\nInvoice 2318 lists the workshop twice. Please send a corrected invoice.\n\nLena",
                )
                .with(vec![
                    remote("1", "invoice-2318.pdf", "application/pdf", 92_000),
                    remote(
                        "2",
                        "workshop-hours.xlsx",
                        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                        21_000,
                    ),
                ]),
            ],
        ),
        thread(
            "weekly",
            &["L-reading"],
            vec![Mail {
                unread: true,
                html: Some(NEWSLETTER),
                ..mail(
                    ("The Weekly Byte", "news@example.com"),
                    "Issue 142: Rust on the desktop",
                    at(0, 6, 0),
                    "This week we look at three native apps that moved from Electron to Rust.",
                )
            }],
        ),
        thread(
            "sale",
            &[],
            vec![Mail {
                html: Some(SALE),
                ..mail(
                    ("Northwind Outfitters", "hello@example.com"),
                    "Winter sale: 30% off jackets",
                    at(1, 11, 0),
                    "Jackets, boots and wool layers. Until Sunday.",
                )
            }],
        ),
        thread(
            "receipt",
            &["L-receipts"],
            vec![Mail {
                html: Some(RECEIPT),
                ..mail(
                    ("Cobalt Coffee", "receipts@example.com"),
                    "Your receipt from Cobalt Coffee",
                    at(0, 8, 15),
                    "Flat white, oat milk: 4.20\nAlmond croissant: 3.10\nTotal: 7.30",
                )
            }
            .with(vec![
                Attachment {
                    content_id: Some("logo@cobalt.example.com".into()),
                    inline: true,
                    ..local("1", "logo.png", "image/png", logo())
                },
                remote("2", "receipt-4471.pdf", "application/pdf", 48_000),
            ])],
        ),
        thread(
            "deploy",
            &[],
            vec![Mail {
                unread: true,
                ..mail(
                    ("Build bot", "builds@example.com"),
                    "Deploy to staging succeeded",
                    at(0, 9, 58),
                    "Build 4812 of fernhill/web is live on staging.",
                )
            }],
        ),
        thread(
            "club",
            &[],
            vec![mail(
                ("Halden Climbing Club", "club@example.com"),
                "Sam mentioned you in a comment",
                at(3, 19, 22),
                "Sam: \"Alex, are you in for the bouldering trip in March?\"",
            )],
        ),
        thread(
            "review",
            &[],
            vec![mail(
                ("Calendar", "calendar@example.com"),
                "Invitation: Design review, Thursday 14:00",
                at(1, 13, 0),
                "Design review of the onboarding flow. Room 3B or the video link.",
            )],
        ),
        thread(
            "storage",
            &[],
            vec![mail(
                ("Cloudbox", "billing@example.com"),
                "Your storage plan renews on 1 December",
                at(4, 10, 30),
                "Your 2 TB plan renews on 1 December. You do not have to do anything.",
            )],
        ),
        thread(
            "flight",
            &["L-travel"],
            vec![mail(
                ("Skyline Air", "trips@example.com"),
                "Check-in is open for your flight to Lisbon",
                at(5, 18, 45),
                "Flight SK 214, seat 14C. Check in now to choose a seat.",
            )],
        ),
    ];
    // Archived threads. All Mail, a search and their labels show them, the inbox does not.
    for (id, labels, from, subject, days, body) in [
        (
            "offsite",
            &[][..],
            ("Theo Brandt", "theo.brandt@example.com"),
            "Offsite venue: two options",
            9,
            "The boathouse or the old library. Both have room for twenty people.",
        ),
        (
            "kickoff",
            &["L-clients"][..],
            MAYA,
            "Notes from the Halden kickoff",
            12,
            "The notes and the open points of the kickoff are in the shared folder.",
        ),
        (
            "lisbon",
            &["L-travel"][..],
            ("Skyline Air", "trips@example.com"),
            "Your receipt for the trip to Lisbon",
            20,
            "Flight SK 214 and SK 215, two seats. Total: 312.40 EUR.",
        ),
    ] {
        let mut archived = thread(id, labels, vec![mail(from, subject, at(days, 11, 30), body)]);
        for message in &mut archived.messages {
            message.label_ids.retain(|label| label != "INBOX");
        }
        threads.push(archived);
    }
    // Archived threads with quotes, for the scenes of the thread view.
    let html = |html: &'static str, m: Mail| Mail { html: Some(html), ..m };
    let theo = ("Theo Brandt", "theo.brandt@example.com");
    let lena = ("Lena Fischer", "lena.fischer@example.com");
    let marco = ("Marco Anand", "marco.anand@example.com");
    let priya = ("Priya Nair", "priya.nair@example.com");
    let andres = ("Andrés Molina", "andres.molina@example.com");
    for mut quoted in [
        thread(
            "q-gmail",
            &[],
            vec![
                html(VENUE_ASK, mail(theo, "Venue for the spring workshop", at(28, 10, 12),
                    "Hi Alex,\n\nFor the spring workshop we have two venues: the boathouse and the old library. Which one do you prefer?\n\nTheo")),
                html(VENUE_REPLY, Mail { to: "Theo Brandt <theo.brandt@example.com>", ..mail(ALEX, "Re: Venue for the spring workshop", at(28, 11, 40),
                    "The library. It has a projector and quiet rooms for the breakout groups.\n\nAlex\n\n\
On Mon, 3 Nov 2026 at 10:12, Theo Brandt <theo.brandt@example.com> wrote:\n> Hi Alex,\n>\n> For the spring workshop we have two venues.") }),
                html(VENUE_DONE, mail(theo, "Re: Venue for the spring workshop", at(27, 9, 5),
                    "Good choice. I booked the library for 12 March, from 9:00 to 17:00. The catering comes at noon.\n\nTheo\n\n\
On Mon, 3 Nov 2026 at 11:40, Alex Morgan <alex.morgan@example.com> wrote:\n> The library.")),
            ],
        ),
        thread(
            "q-apple",
            &[],
            vec![
                mail(ALEX, "Photos from the kickoff", at(29, 14, 5),
                    "Hi Lena,\n\nHere are the photos from the kickoff. Use what you like.\n\nAlex"),
                html(PHOTOS_REPLY, mail(lena, "Re: Photos from the kickoff", at(29, 16, 30),
                    "Thanks, they look great. I will use two of them in the report.\n\nLena\n\n\
On 4 Nov 2026, at 14:05, Alex Morgan <alex.morgan@example.com> wrote:\n\n> Hi Lena,")),
            ],
        ),
        thread(
            "q-outlook",
            &[],
            vec![
                mail(ALEX, "Budget for Q1", at(30, 9, 30),
                    "Hi Marco,\n\nCan you approve 40 hours for the design work in Q1?\n\nAlex"),
                html(BUDGET_REPLY, mail(marco, "RE: Budget for Q1", at(30, 13, 2),
                    "Approved. Please book the hours on project 4471.\n\nMarco\n\n\
________________________________\nFrom: Alex Morgan <alex.morgan@example.com>\nSent: Wednesday, 5 November 2026 09:30")),
            ],
        ),
        thread(
            "q-plain",
            &[],
            vec![
                mail(priya, "Design critique on Tuesday?", at(31, 11, 20),
                    "Hi Alex,\n\nCan we move the design critique to Tuesday? Thursday is full.\n\nPriya"),
                mail(ALEX, "Re: Design critique on Tuesday?", at(31, 12, 2),
                    "Tuesday at 15:00 works for me.\n\nAlex\n\n\
On Thu, 6 Nov 2026 at 11:20, Priya Nair <priya.nair@example.com> wrote:\n\
> Hi Alex,\n>\n> Can we move the design critique to Tuesday? Thursday is full.\n>\n> Priya\n"),
                mail(priya, "Re: Design critique on Tuesday?", at(31, 12, 30),
                    "Great, I sent the invite for Tuesday at 15:00.\n\nPriya\n\n\
On Thu, 6 Nov 2026 at 12:02, Alex Morgan <alex.morgan@example.com> wrote:\n\
> Tuesday at 15:00 works for me.\n>\n> Alex\n>\n\
> On Thu, 6 Nov 2026 at 11:20, Priya Nair <priya.nair@example.com> wrote:\n\
>> Hi Alex,\n>>\n>> Can we move the design critique to Tuesday? Thursday is full.\n>>\n>> Priya\n"),
            ],
        ),
        thread(
            "q-inline",
            &[],
            vec![
                mail(ALEX, "Three questions about the shop launch", at(32, 9, 0),
                    "Hi Andrés,\n\nThree questions about the shop launch:\n\n1. Is the payment provider live?\n\
2. Who writes the product texts?\n3. Can we launch on 15 January?\n\nAlex"),
                mail(andres, "Re: Three questions about the shop launch", at(32, 10, 45),
                    "On Fri, 7 Nov 2026 at 09:00, Alex Morgan <alex.morgan@example.com> wrote:\n\
> 1. Is the payment provider live?\n\nYes, since Monday.\n\n\
> 2. Who writes the product texts?\n\nAnna Lindqvist. She sends the first ten on Friday.\n\n\
> 3. Can we launch on 15 January?\n\nYes, if the texts are ready by the 10th.\n\nAndrés"),
            ],
        ),
        // A sender without a display name and many recipients, then a forward
        // that the account sent with To, Cc and Bcc and without a display name.
        thread(
            "q-office",
            &[],
            vec![
                Mail {
                    to: "Bartholomew Alexander Fitzgerald-Montgomery of Workplace Operations <bart@example.com>, \
                         Alex Morgan <alex.morgan@example.com>, Maya Okafor <maya.okafor@example.com>, \
                         Theo Brandt <theo.brandt@example.com>, Lena Fischer <lena.fischer@example.com>, \
                         =?utf-8?Q?J=C3=BCrgen_Wei=C3=9F?= <juergen.weiss@example.com>, sam.rivera@example.com, \
                         \"Nair, Priya\" <priya.nair@example.com>",
                    cc: "Facilities: Marco Anand <marco.anand@example.com>, keys@example.com;",
                    ..mail(("", "office@example.com"), "Office move on Friday", at(26, 9, 0),
                        "Hello all,\n\nThe office moves to the third floor on Friday. Pack your desk by Thursday at 17:00. \
The new keys are at the front desk from Monday.\n\nThe office team")
                },
                Mail {
                    to: "Priya Nair <priya.nair@example.com>, Andrés Molina <andres.molina@example.com>",
                    cc: "Marco Anand <marco.anand@example.com>",
                    bcc: "lena.fischer@example.com, Alex Morgan <alex.morgan@example.com>",
                    ..mail(("", ME), "Fwd: Office move on Friday", at(26, 10, 15),
                        "Priya, Andrés: this is for you too. Your desks move on Friday.\n\nAlex\n\n\
---------- Forwarded message ---------\nFrom: office@example.com\n\n\
Hello all,\n\nThe office moves to the third floor on Friday.")
                },
            ],
        ),
        thread(
            "q-forward",
            &[],
            vec![html(CHAIRS_FORWARD, mail(theo, "Fwd: Offer for the new office chairs", at(33, 8, 40),
                "Alex, this is the offer that I mentioned. What do you think?\n\nTheo\n\n\
---------- Forwarded message ---------\nFrom: Seatwell Sales <sales@example.com>\n\n\
Dear Theo,\n\nTwelve chairs of the model Arc cost 3,480 EUR, with delivery in two weeks."))],
        ),
    ] {
        for message in &mut quoted.messages {
            message.label_ids.retain(|label| label != "INBOX");
        }
        threads.push(quoted);
    }
    // Trash and Spam. The inbox does not show them.
    for (id, label, from, subject, days, body) in [
        (
            "trashed",
            "TRASH",
            ("Northwind Outfitters", "hello@example.com"),
            "Last chance: free shipping ends tonight",
            6,
            "Free shipping on all orders until midnight.",
        ),
        (
            "prize",
            "SPAM",
            ("Prize Desk", "prize-desk@example.com"),
            "You have won a 500 EUR voucher",
            2,
            "Click here to claim your voucher before it expires.",
        ),
    ] {
        let mut junk = thread(id, &[], vec![mail(from, subject, at(days, 12, 0), body)]);
        for message in &mut junk.messages {
            message.label_ids = vec![label.into()];
        }
        threads.push(junk);
    }
    // Gmail lists the newest thread first.
    threads.sort_by_key(|thread| std::cmp::Reverse(thread.last().date));

    let triage = [
        ("contract", 0.96, Category::Update),
        ("roadmap", 0.91, Category::Update),
        ("standup", 0.74, Category::Update),
        ("invoice", 0.82, Category::Receipt),
        ("weekly", 0.03, Category::Newsletter),
        ("sale", 0.01, Category::Promotion),
        ("receipt", 0.05, Category::Receipt),
        ("deploy", 0.12, Category::Notification),
        ("club", 0.2, Category::Social),
        ("review", 0.3, Category::Calendar),
        ("storage", 0.08, Category::Update),
        ("flight", 0.35, Category::Notification),
    ]
    .into_iter()
    .map(|(id, action, category)| (id.to_string(), Triage { action, category }))
    .collect();

    let label = |id: &str, name: &str, color: Option<&str>| Label {
        id: id.into(),
        name: name.into(),
        user: true,
        color: color.map(str::to_string),
    };
    let mut labels: Vec<Label> = Category::ALL
        .iter()
        .map(|category| {
            label(
                &format!("L-fax-{}", category.name()),
                &category.label(),
                None,
            )
        })
        .collect();
    labels.extend([
        label("L-clients", "Clients", Some("#16a766")),
        label("L-reading", "Reading list", Some("#4a86e8")),
        label("L-receipts", "Receipts 2026", Some("#ffad46")),
        label("L-travel", "Travel", Some("#e07798")),
    ]);

    let headers = [
        "Maya Okafor <maya.okafor@example.com>",
        "Maya Okafor <maya.okafor@example.com>, Theo Brandt <theo.brandt@example.com>",
        "Theo Brandt <theo.brandt@example.com>",
        "Priya Nair <priya.nair@example.com>",
        "Lena Fischer <lena.fischer@example.com>",
        "Marco Anand <marco.anand@example.com>",
        "Anna Lindqvist <anna.lindqvist@example.com>",
        "Andrés Molina <andres.molina@example.com>",
        "team@example.com",
    ];
    let contacts = Contacts::from_headers(headers.map(str::to_string), ME);

    Fixture {
        threads,
        triage,
        labels,
        contacts,
    }
}

/// The drafts in Gmail for the scenes with drafts, as raw RFC 5322 text: a new
/// message and a reply in "contract" that Fax saved, and a draft that Gmail web
/// saved, with a table and colors. The scene step `Drafts` adds them.
/// The drafts that a scene schedules: the draft, its raw message, the seconds after
/// the demo clock, and the From address.
pub fn scheduled() -> Vec<(crate::gmail::drafts::DraftRef, String, i64, Option<&'static str>)> {
    use crate::gmail::Draft;
    use crate::gmail::drafts::DraftRef;

    let message = |to: &[String], from: Option<&str>, subject: &str, body: &str| {
        Draft {
            from,
            reply_address: None,
            marker: None,
            to,
            cc: &[],
            bcc: &[],
            subject,
            body,
            html: Some(&format!("<p>{body}</p>")),
            reply_to: None,
            inline: &[],
            files: &[],
        }
        .rfc822()
    };
    let reference = |n: u32| DraftRef {
        id: format!("r-later-{n}"),
        message_id: format!("r-later-{n}-m1"),
        thread_id: format!("draft-later-{n}"),
    };
    vec![
        (
            reference(1),
            message(
                &["Lena Fischer <lena.fischer@example.com>".into()],
                None,
                "Offsite travel plan",
                "Hi Lena, the train leaves at 08:12. The tickets are in the shared folder.",
            ),
            90 * 60,
            None,
        ),
        (
            reference(2),
            message(
                &["Maya Okafor <maya.okafor@example.com>".into()],
                Some("Fernhill Billing <billing@example.com>"),
                "Invoice 2026-114 is due",
                "Hi Maya, a reminder that invoice 2026-114 is due on Friday.",
            ),
            22 * 3600 + 30 * 60,
            Some("billing@example.com"),
        ),
    ]
}

pub fn drafts() -> Vec<(crate::gmail::drafts::DraftRef, String)> {
    use crate::drafts::{Marker, SIGNATURE_START};
    use crate::gmail::Draft;
    use crate::gmail::drafts::DraftRef;
    use crate::reply::{Quote, Respond};

    let contract = fixture()
        .threads
        .into_iter()
        .find(|thread| thread.id == "contract")
        .expect("the fixture has the thread contract");
    let original = contract.last().clone();
    let signature = format!("{SIGNATURE_START}{SIGNATURE}</div>");
    let marker = |kind: Option<Respond>, quote: Option<bool>| {
        Marker {
            token: format!("{:016x}", kind.map_or(1, |_| 2)),
            kind,
            quote,
        }
        .header()
    };
    let new_marker = marker(None, None);
    let new_to = ["Lena Fischer <lena.fischer@example.com>".to_string()];
    let new_html = format!(
        "<p>Hi Lena,</p><p>Here is the <strong>agenda</strong> for the offsite:</p>\
         <ul><li>Roadmap</li><li>Hiring</li></ul>{signature}"
    );
    let new = Draft {
        from: None,
        reply_address: None,
        marker: Some(&new_marker),
        to: &new_to,
        cc: &[],
        bcc: &[],
        subject: "Offsite agenda",
        body: "Hi Lena,\n\nHere is the **agenda** for the offsite:\n\n- Roadmap\n- Hiring",
        html: Some(&new_html),
        reply_to: None,
        inline: &[],
        files: &[],
    }
    .rfc822();

    let reply_marker = marker(Some(Respond::Reply), Some(false));
    let reply_to = ["Maya Okafor <maya.okafor@example.com>".to_string()];
    let quote = Quote::new(&original, Respond::Reply);
    let (quote_text, quote_html) = quote.wrap(&quote.html, &quote.text);
    let reply_html = format!(
        "<p>Hi Maya,</p><p>Legal agrees with <em>30 days</em>. I send the signed copy today.</p>\
         {signature}{quote_html}"
    );
    let reply_text = format!("Hi Maya,\n\nLegal agrees with *30 days*. I send the signed copy today.{quote_text}");
    let reply = Draft {
        from: None,
        reply_address: None,
        marker: Some(&reply_marker),
        to: &reply_to,
        cc: &[],
        bcc: &[],
        subject: "Re: Contract review before Friday",
        body: &reply_text,
        html: Some(&reply_html),
        reply_to: Some(&original),
        inline: &[],
        files: &[],
    }
    .rfc822();

    // Gmail web writes no `X-Fax-Draft` header.
    let web_to = ["Theo Brandt <theo.brandt@example.com>".to_string()];
    let web = Draft {
        from: None,
        reply_address: None,
        marker: None,
        to: &web_to,
        cc: &[],
        bcc: &[],
        subject: "Budget numbers",
        body: "Theo, the numbers:\n\nQ1 12\nQ2 15",
        html: Some(
            "<div dir=\"ltr\">Theo, the <span style=\"color:#cc0000\">numbers</span>:\
             <table><tr><td>Q1</td><td>12</td></tr><tr><td>Q2</td><td>15</td></tr></table></div>",
        ),
        reply_to: None,
        inline: &[],
        files: &[],
    }
    .rfc822();

    // A draft of another app with script in it. It must run no script in the editor.
    let hostile = Draft {
        from: None,
        reply_address: None,
        marker: None,
        to: &[],
        cc: &[],
        bcc: &[],
        subject: "Invoice",
        body: "Invoice attached",
        html: Some(
            "<p>Invoice <a href=\"javascript:window.faxHostile=21\" onclick=\"window.faxHostile=22\">here</a></p>\
             <img src=\"x\" onerror=\"window.faxHostile=23\"><script>window.faxHostile=24</script>\
             <iframe srcdoc=\"<script>parent.faxHostile=25</script>\"></iframe>",
        ),
        reply_to: None,
        inline: &[],
        files: &[],
    }
    .rfc822();

    let reference = |id: &str, thread: &str| DraftRef {
        id: id.into(),
        message_id: format!("{id}-m0"),
        thread_id: thread.into(),
    };
    vec![
        (reference("r-offsite", "draft-offsite"), new),
        (reference("r-contract", "contract"), reply),
        (reference("r-budget", "draft-budget"), web),
        (reference("r-invoice", "draft-invoice"), hostile),
    ]
}

/// The messages of the outbox in demo mode, as the send writes them: a new message
/// with a file, and a reply in the thread `contract`. Each is a thread id and a raw
/// message.
pub fn outbox() -> Vec<(Option<&'static str>, String)> {
    use crate::drafts::Marker;
    use crate::gmail::Draft;

    let marker = |n: u64| Marker { token: format!("{n:016x}"), kind: None, quote: None }.header();
    let (first, second) = (marker(0x0b1), marker(0x0b2));
    let to = ["Maya Okafor <maya.okafor@example.com>".to_string()];
    let file = crate::mime::File {
        name: "Halden budget.xlsx".into(),
        mime_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".into(),
        content_id: None,
        data: std::sync::Arc::new(file_bytes(48_000)),
    };
    let new = Draft {
        from: None,
        reply_address: None,
        marker: Some(&first),
        to: &to,
        cc: &[],
        bcc: &[],
        subject: "Halden budget for Q3",
        body: "Hi Maya,\n\nThe budget is attached.",
        html: None,
        reply_to: None,
        inline: &[],
        files: std::slice::from_ref(&file),
    };
    let reply_to = ["Theo Brandt <theo.brandt@example.com>".to_string()];
    let reply = Draft {
        marker: Some(&second),
        to: &reply_to,
        subject: "Re: Contract review before Friday",
        body: "Thanks, Theo. I will sign it today.",
        files: &[],
        ..new
    };
    vec![(None, new.rfc822()), (Some("contract"), reply.rfc822())]
}

/// Three smart filters for the scenes. "Trips" is on and adds the label Travel. It has
/// the flight as an example. "Money" is a preview. "Builds" is on, skips the inbox
/// and marks as read. Its example is the mail of the build bot, so that mail hides.
pub fn smart_filters() -> Vec<crate::smart::SmartFilter> {
    use crate::smart::{Example, Mode, SmartFilter};
    let mut trips = SmartFilter::new(1, "Trips", "Bookings, flights and check-in for my trips.");
    trips.add_example(Example {
        thread_id: "flight".into(),
        message_id: "flight-0".into(),
        matches: true,
    });
    trips.mode = Mode::On;
    trips.actions.label = Some("L-travel".into());
    let money = SmartFilter::new(2, "Money", "Invoices, receipts and plan renewals that cost me money.");
    let mut builds = SmartFilter::new(3, "Builds", "Deploy and build reports of staging.");
    builds.add_example(Example {
        thread_id: "deploy".into(),
        message_id: "deploy-0".into(),
        matches: true,
    });
    builds.mode = Mode::On;
    builds.actions.skip_inbox = true;
    builds.actions.mark_read = true;
    vec![trips, money, builds]
}

/// The Gmail filters of the fixture account.
pub fn filters() -> Vec<Filter> {
    let filter = |id: &str, criteria: Criteria, add: &[&str], remove: &[&str]| Filter {
        id: id.into(),
        criteria,
        action: Action {
            add_label_ids: add.iter().map(|l| l.to_string()).collect(),
            remove_label_ids: remove.iter().map(|l| l.to_string()).collect(),
            forward: None,
        },
    };
    vec![
        filter(
            "demo-1",
            Criteria {
                from: Some("billing@example.com".into()),
                ..Criteria::default()
            },
            &["L-receipts"],
            &["INBOX", "UNREAD"],
        ),
        filter(
            "demo-2",
            Criteria {
                subject: Some("Weekly digest".into()),
                ..Criteria::default()
            },
            &["L-reading"],
            &["INBOX"],
        ),
        filter(
            "demo-3",
            Criteria {
                from: Some("maya.okafor@example.com".into()),
                has_attachment: true,
                ..Criteria::default()
            },
            &["L-clients", "STARRED"],
            &[],
        ),
        Filter {
            action: Action {
                forward: Some("travel.desk@example.com".into()),
                ..Action::default()
            },
            ..filter(
                "demo-4",
                Criteria {
                    query: Some("flight OR boarding".into()),
                    ..Criteria::default()
                },
                &["L-travel"],
                &[],
            )
        },
    ]
}

/// The body of the template "Invoice reminder".
pub const REMINDER: &str = "This is a reminder that **invoice 2318** is due on Friday. \
You can pay it in the [billing portal](https://example.com/billing).\n\n\
- Amount: 1,240 EUR\n\
- Reference: `2318`\n\n\
Thanks, and have a good week.";

/// The templates of demo mode. They are in memory only.
pub fn templates() -> Vec<crate::templates::Template> {
    [
        ("Invoice reminder", REMINDER),
        (
            "Meeting follow-up",
            "Thanks for the call today. Here are the next steps:\n\n1. Send the draft contract\n2. Book the workshop room",
        ),
        (
            "Out of office",
            "I am away until **Monday, 12 January**. For urgent questions, write to help@example.com.",
        ),
        ("Received, thanks", "Thanks, I got it. I will answer in detail by Friday."),
        ("Referral to support", "Our support team can help with this. Please write to help@example.com."),
    ]
    .map(|(name, body)| crate::templates::Template {
        name: name.into(),
        subject: String::new(),
        body: body.into(),
    })
    .to_vec()
}

/// A template with script, event attributes and unsafe links in its body.
pub const HOSTILE_TEMPLATE: &str = "Hostile <script>window.faxHostile = 1</script> text\n\n\
<img src=\"x\" onerror=\"window.faxHostile = 2\">\n\n\
[a link](javascript:window.faxHostile=3) and <a href=\"javascript:window.faxHostile=4\">raw</a>\n\n\
<iframe srcdoc=\"<script>parent.faxHostile = 5</script>\"></iframe>\n\n\
![image](javascript:window.faxHostile=6) <style>body { display: none }</style>";
