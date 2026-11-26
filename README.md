# Fax

A native Gmail client for macOS, written in Rust with GPUI. The interface uses the Linear design tokens. Jev sorts the inbox into two sections:

- **Action required**: mail that waits for you.
- **Everything else**: newsletters, receipts, notifications and other mail. Fax gives each thread a category label.

## Setup

Fax ships with no credentials. You supply your own.

1. In the [Google Cloud console](https://console.cloud.google.com/), create a project and enable the Gmail API.
2. Configure the OAuth consent screen. While the app is in testing, add your Gmail address as a test user.
3. Create an OAuth client ID of type **Desktop app**. Copy the client ID and the client secret.
4. In the [TypeSafe console](https://console.typesafe.ai/), create an API key for Jev.
5. Write `~/Library/Application Support/fax/config.json`:

   ```json
   {
     "google_client_id": "…apps.googleusercontent.com",
     "google_client_secret": "…",
     "typesafe_api_key": "…"
   }
   ```

   The environment variables `FAX_GOOGLE_CLIENT_ID`, `FAX_GOOGLE_CLIENT_SECRET` and `TYPESAFE_API_KEY` override the file.

6. Start the app and sign in:

   ```sh
   cargo run --release
   ```

Fax requests the `gmail.modify` scope: read, label, archive and send. It keeps the refresh token in the macOS keychain. If `typesafe_api_key` is absent, the mail stays in an "Unsorted" section.

## Triage

For each inbox thread, Fax sends the newest message to Jev (`POST /v1/systemone`) with two questions:

- `action` (`noul`): the probability that you must act. At 0.5 or higher, the thread goes to "Action required".
- `category` (`choice`): Newsletter, Promotion, Receipt, Notification, Social, Calendar or Update.

A thread that needs no action gets the Gmail label `Fax/<Category>`. A thread that needs action gets no `Fax/*` label. Fax caches each answer in `~/Library/Caches/fax/triage.json` and asks Jev again only when a thread gets a new message.

## Gmail labels

The sidebar lists your own Gmail labels under "Labels", with the colors from Gmail. A click on a label loads its 50 newest threads, archived mail included. Jev does not sort these threads. An open thread shows its labels as pills. Fax reads the label list at each sync.

## Mail rendering

A WKWebView shows the mail of the open thread. Mail is untrusted, so the view has these rules:

- JavaScript is off.
- A Content-Security-Policy blocks all network loads. Remote images stay blocked until you click the image button in the thread header. That choice applies to the open thread only.
- A click on a link opens the default browser.
- HTML mail shows on a white page, in light and dark mode. Plain-text mail uses the app colors.

## Keys

| Key | Action |
| --- | --- |
| `j` / `k`, `↓` / `↑` | Next or previous thread |
| `e` | Archive |
| `r` | Reply |
| `c` | New message |
| `⌘↵` | Send |
| `⌘R` | Sync |
| `Esc` | Close the composer or leave the text field |

## Limits

- Fax loads the 50 newest threads of the inbox or of a label.
- Fax does not add or remove your own labels.
- Fax does not show inline images that are attachments of the mail (`cid:` images).
- Fax does not show or send attachments.
- Fax does not search.

## Development

```sh
cargo test
```

The tests include a headless UI test of the inbox sections and the keyboard. The Inter font in `assets/fonts` has the SIL Open Font License (`assets/fonts/OFL.txt`).
