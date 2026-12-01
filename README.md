<p align="center">
  <img src="assets/readme/banner.png" alt="Fax. Your inbox. Sorted. A blue retro fax feeds a curled sheet of cream paper." width="1280" />
</p>

<h1 align="center">Fax</h1>

<p align="center">A native Gmail client for macOS, built with Rust and GPUI.</p>

<p align="center">
  <a href="https://github.com/vendurehq/fax/actions/workflows/ci.yml"><img src="https://github.com/vendurehq/fax/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-02aaf0" alt="License: Apache-2.0" /></a>
  <a href="#requirements"><img src="https://img.shields.io/badge/platform-macOS-131b21" alt="Platform: macOS" /></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/thread-dark.webp" />
    <source media="(prefers-color-scheme: light)" srcset="assets/readme/thread-light.webp" />
    <img src="assets/readme/thread-light.webp" alt="Fax with its inbox sorted into Action required and Everything else, and an open email alongside it. All messages are invented demo data." width="1280" />
  </picture>
</p>

## Why Fax

- Sort the 50 newest inbox threads into "Action required" and "Everything else" with optional [Jev](#jev).
- Move through threads with `j` and `k`, archive with `e`, and undo the last action with `z` while its notice shows.
- Search with `/` and Gmail operators such as `from:` and `has:attachment`.
- Find a thread with `⌘K`: the mail in memory shows at once, and the results of Gmail follow.
- Write a new message with `c`. Type Markdown for headings, lists, links and code, with your Gmail signature below.
- Reply all with `a`, forward with `f`, and attach files with `⌘⇧A`.
- Describe a smart filter in plain words. Preview its matches before you turn on its label and other actions.
- Select conversations with `x`, extend the range with `⇧J` or `⇧K`, then archive, star or label them together.

## Quick start

You need macOS 13 or later, Rust stable and the Xcode Command Line Tools. See [Requirements](#requirements).

```sh
git clone https://github.com/vendurehq/fax.git
cd fax
cargo run --release
```

On first launch, add your own OAuth client with [Google setup](#google-setup). Add a [Jev key](#jev) to enable inbox sorting and smart filters. Fax is in early development. See [State](#state) and [Limits](#limits) before you connect an account.

## In this README

[State](#state) · [Google setup](#google-setup) · [Configuration](#configuration) · [Jev](#jev) · [Privacy](#privacy)

[Smart filters](#smart-filters) · [Search](#search) · [New messages](#new-messages) · [Feedback](#feedback) · [Keys](#keys) · [Limits](#limits) · [Development](#development) · [License](#license)

## State

Fax is in early development. One Gmail account at a time. Releases are on the [Releases page](https://github.com/vendurehq/fax/releases) of the repository. See [Updates](#updates). The sections below and [Limits](#limits) say what works and what does not.

## Requirements

- macOS 13 or later.
- Rust stable with edition 2024 (`rustup`).
- Xcode Command Line Tools (`xcode-select --install`).
- A Gmail or Google Workspace account, and a Google Cloud project for the OAuth client. See [Google setup](#google-setup).
- Optional: a TypeSafe API key for Jev. See [Jev](#jev).

## Build from source

```sh
git clone https://github.com/vendurehq/fax.git
cd fax
cargo run --release
```

A build from source has no Google client. At the first start, Fax shows a setup screen. Do the steps of [Google setup](#google-setup), paste the client ID and the client secret, and click **Save**. Or import a setup file of your organization (see [Setup file](#setup-file)). Fax saves the client secret in the macOS keychain and the client ID in `~/Library/Application Support/fax/config.json` with mode 0600. Then click **Continue with Google** and sign in in your browser.

`scripts/build-app` builds `Fax.app` in `dist/`. See [Builds with a Google client](#builds-with-a-google-client).

## Google setup

Fax uses the OAuth flow for installed apps: a loopback redirect with PKCE. Each organization or person uses an OAuth client of their own. Fax ships with none.

1. In the [Google Cloud console](https://console.cloud.google.com/), create a project.
2. Enable the Gmail API for the project.
3. Configure the OAuth consent screen (Google Auth Platform, "Audience"):
   - **Internal**, for a Google Workspace organization. Only the users of the organization can sign in. The project must belong to the organization.
   - **External**, for a personal Gmail account. Keep the publishing status "Testing", and add each address that signs in as a test user.
4. Add the scopes to the consent screen (Google Auth Platform, "Data Access"): the two Gmail scopes `https://www.googleapis.com/auth/gmail.modify` and `https://www.googleapis.com/auth/gmail.settings.basic`, and `https://www.googleapis.com/auth/userinfo.profile` for the photo of the account.
5. Create an OAuth client ID of type **Desktop app**. Copy the client ID and the client secret.
6. Give them to Fax: on the setup screen, with a setup file, in the environment variables, or in a build. See [Configuration](#configuration).

What Google says about these choices:

- **The client secret of a desktop app is not a secret.** "Desktop apps are public clients and cannot keep secrets confidential. Always use PKCE" ([OAuth 2.0 for iOS & Desktop Apps](https://developers.google.com/identity/protocols/oauth2/native-app)). "In this context, the client secret is obviously not treated as a secret" ([Using OAuth 2.0](https://developers.google.com/identity/protocols/oauth2)). The same page marks `client_secret` as "Optional" in the token requests. Fax always sends it.
- **Both scopes are restricted.** The [Gmail API scopes](https://developers.google.com/workspace/gmail/api/auth/scopes) page lists `gmail.modify` ("Read, compose, and send emails from your Gmail account") and `gmail.settings.basic` ("See, edit, create, or change your email settings and filters in Gmail") in the table of restricted scopes. Restricted scopes "provide wide access to Google user data and require restricted scope OAuth App Verification". Fax needs `gmail.modify` to read, label, archive, trash and send mail. It does not permit a permanent delete, so Fax never deletes mail. `gmail.settings.basic` is for Gmail filters.
- **`userinfo.profile` is not sensitive.** It gives the name and the photo of the account. Fax uses only the photo, in the sidebar. A sign-in from before this scope has no photo: the sidebar shows the initial. Sign out and sign in again to get the photo.
- **Internal.** "For apps used only internally by your Google Workspace organization, scopes aren't listed on the consent screen and use of restricted or sensitive scopes doesn't require further review by Google" ([Configure the OAuth consent screen](https://developers.google.com/workspace/guides/configure-oauth-consent)).
- **External in testing.** At most 100 test users. "Authorizations by a test user will expire seven days from the time of consent", and so does the refresh token ([Manage App Audience](https://support.google.com/cloud/answer/15549945), [token expiration](https://developers.google.com/identity/protocols/oauth2#expiration)). You must sign in again each week.
- **External in production.** A restricted scope needs OAuth app verification, again each year ([Unverified apps](https://support.google.com/cloud/answer/9110914)). An app that can reach the data through a server of its own also needs a security assessment (CASA) each year ([Restricted scope verification](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification)). Until then, Google shows the "unverified app" screen, and at most 100 new users can sign in ([Unverified apps](https://support.google.com/cloud/answer/7454865)).

So: an organization on Google Workspace uses an Internal client. A single person uses an External client in testing, with their own address as the test user, and signs in again every 7 days.

## Configuration

Fax reads the Google client from the first source that has a client ID:

1. The environment variables `FAX_GOOGLE_CLIENT_ID` and `FAX_GOOGLE_CLIENT_SECRET`.
2. `~/Library/Application Support/fax/config.json`:

   ```json
   {
     "google_client_id": "…apps.googleusercontent.com",
     "typesafe_api_key": "…"
   }
   ```

   The client secret of this client is in the macOS keychain (service `fax`, account `google-client-secret`). The setup screen and an import save the secret there. An older version of Fax wrote `google_client_secret` into `config.json`. At the first start, Fax moves it into the keychain: it writes the keychain item, then removes the secret from the file. When a step fails, Fax uses the secret of the file and tries again at the next start.

3. The client of the build, if the build has one.

The client ID and the secret come from the same source. A source with an ID and no secret is an error. Fax keeps the refresh token in the macOS keychain. The sign-out button removes it.

In the settings (`⌘,`), **Sign out** removes the refresh token, and **Remove** removes the client of `config.json` and its secret in the keychain, signs out and shows the setup screen. Sign out and Remove delete the data of the account: the Jev answers, the contacts, the smart filters, `held.json` and `scheduled.json`. They keep the Jev key, `check_for_updates`, `undo_send_seconds` and `show_images`. A client of the environment variables or of the build cannot be removed there.

### Setup file

An organization gives the same Google client and Jev key to its members with a setup file: a JSON file with the extension `.faxsetup`.

```json
{
  "version": 1,
  "google_client": { "id": "…apps.googleusercontent.com", "secret": "…" },
  "jev_key": "…"
}
```

Each of `google_client` and `jev_key` is optional, but a file has at least one. The file never holds a token, an account, a mail address or a path. Fax refuses a file with an unknown field, another `version`, a value that is too long, a client ID that is not the ID of a Google OAuth client, or more than 16 kB.

- **Export.** In the settings (`⌘,`), click **Export…** (`⌘S`). Choose the parts (`C` for the client, `J` for the Jev key) and press `Enter`. Fax writes the file with mode 0600 to the place that you choose. The file contains the client secret and the Jev key as plain text. Share it in a password manager, not by mail or chat.
- **Import.** Click **Import…** (`⌘O`) in the settings or **Import setup file…** on the setup screen, drop the file on the setup screen, or open it in Finder. Fax shows the client ID, the last 4 characters of the secret and of the key, and what the import adds or replaces on this Mac. Nothing changes before you press `Enter` or click **Import**. The import saves the secret and the key in the keychain and the client ID in `config.json`. It sends no request and does not sign in. When it replaces the client of a signed-in account with another client, Fax signs out. A client of the environment variables and a Jev key of `TYPESAFE_API_KEY` or `config.json` stay, and the confirmation says so.

Finder opens a `.faxsetup` file with Fax only in a build of `scripts/build-app`, which declares the file type in `Info.plist`.


### Builds with a Google client

A release of GitHub has no Google client, and each user does the Google setup above. For a private build on your Mac, a build can carry the client of an organization, so that its users do not do the setup:

```sh
FAX_GOOGLE_CLIENT_ID=… FAX_GOOGLE_CLIENT_SECRET=… scripts/build-app
```

`cargo build` reads the two variables at compile time and puts the values into the binary. Cargo builds again when they change. The script prints only "set" or "not set" for each value. The binary contains the values, and `strings` shows them. Give such a build only to the people that the client is for. For an Internal client, that is the users of the organization. Never put the two values into a secret of the repository: the repository is public, so each person can download a release, and each signed-in GitHub user can download the artifacts of a run.

`scripts/build-app` writes `dist/Fax.app` with an `Info.plist` and the license files, and signs it. Its variables:

| Variable | Use |
| --- | --- |
| `FAX_GOOGLE_CLIENT_ID`, `FAX_GOOGLE_CLIENT_SECRET` | The client of a private build. Set both or neither. |
| `FAX_UPDATE_PUBLIC_KEY` | The public key of the release key, 64 hex characters. Without it, the app offers no install, only the release page. A malformed key fails the build. See [RELEASING.md](RELEASING.md). |
| `FAX_BUNDLE_ID` | The bundle identifier. Default `io.vendure.fax`. |
| `FAX_VERSION` | The version in `Info.plist`. Default: the version in `Cargo.toml`. |
| `FAX_SIGN_IDENTITY` | A "Developer ID Application" identity in your keychain. Without it, the signature is ad hoc, and Gatekeeper blocks the app on other Macs. |
| `FAX_NOTARY_PROFILE` | A profile of `xcrun notarytool store-credentials`. With `FAX_SIGN_IDENTITY`, the script notarizes the app and staples the ticket. |

The workflow "Release" (`.github/workflows/release.yml`) runs the script for a tag `v<version>` and publishes the app on a GitHub Release. See [RELEASING.md](RELEASING.md). The workflow "Build app" (`.github/workflows/build-app.yml`) is for a test build of any branch without a release. It uploads `Fax.zip` for 1 day. Both workflows build without a Google client, and both stop when the binary contains one.

The app needs no file next to the binary. The fonts, the icons and the editor script are part of the binary. `scripts/build-app` puts the app icon `assets/icon/Fax.icns` into the bundle.

## Jev

Jev is a classification model of TypeSafe (`api.typesafe.ai`). Each call costs money, so a build never contains a Jev key. Each user adds a key of their own:

1. In the [TypeSafe console](https://console.typesafe.ai/), create an API key.
2. In Fax, press `⌘,` or click the key button at the bottom of the sidebar to open the settings. Paste the key and click **Save to keychain**. Or import a setup file with a Jev key (see [Setup file](#setup-file)).

Fax reads the key from the first source that has one: the environment variable `TYPESAFE_API_KEY`, then `typesafe_api_key` in `config.json`, then the keychain. **Remove key** in the settings removes only a key in the keychain. Without a key, the sidebar says "Jev is off. Add key", and the inbox threads stay in an "Unsorted" section.

## Privacy

Fax has no server. It sends data to these services only:

- **Google**: the OAuth sign-in (`accounts.google.com`, `oauth2.googleapis.com`) and the Gmail API (`gmail.googleapis.com`). All mail data comes from there, and all changes go there.
- **TypeSafe**, only when a Jev key is set: for each new inbox thread, Fax sends your address and the sender, the recipients, the subject and the first 6,000 characters of the body of the newest message to `api.typesafe.ai`. See [Triage](#triage).
- **Image hosts**: an open mail loads its remote images while **Show images in mails** is on (the default). The images of your Gmail signature load in the editor.
- **Your browser** opens the links that you click.
- **GitHub**: the update check, and the download of a release after you click Install. See [Updates](#updates).
- **Feedback** goes to GitHub only through your browser. **Open in GitHub** opens a new issue of the public repository `vendurehq/fax` with your text and this system data: the Fax version, the macOS version, the architecture, the appearance (dark or light) and the kind of the open view (such as "inbox" or "search, thread open", never a label name or a query). The dialog shows the exact line before you submit. Nothing is public until you create the issue in GitHub. See [Feedback](#feedback).

A remote image tells its sender that you opened the mail, and when. The request also gives the image host your IP address, which shows your approximate location, and the user agent of macOS WebKit. Fax sends no referrer and no cookie from an earlier session. Many newsletters use a tracking pixel for this. Turn off **Show images in mails** in the settings (`⌘,`) to stop it. Then the image button of a thread shows the images of that thread only.

Fax keeps these files on your Mac: `config.json` with the client ID and the settings, the Jev answers in `~/Library/Application Support/fax/triage.json` and the contacts in `~/Library/Caches/fax/contacts.json`. Sign-out deletes the last two. The refresh token, the client secret and the Jev key are in the keychain. Fax writes a setup file only when you export one, to the place that you choose. An import reads only the file that you choose or drop, and does not keep its path. Fax writes no mail content to its log on stderr. When Fax stops because of an internal error, it writes the place in its source code (file, line and column), the version, the time and the thread name to `~/Library/Application Support/fax/panic.log` (mode 0600, the 5 newest entries). The file has no mail content, no account data and no error text. Sign-out keeps it. Send it with a crash report, or delete it.

## Updates

Fax asks GitHub for the latest release of `vendurehq/fax` at the start and then once a day while it runs (`GET https://api.github.com/repos/vendurehq/fax/releases/latest`). When the release is newer than the running version, a notice at the bottom of the sidebar shows the version, "Release notes", which opens the release page in your browser, and **Install**.

- **Check now.** Choose **Fax › Check for Updates…** in the menu bar, press `⌘⇧U`, or click **Check now** in the settings (**Fax › Settings…**, `⌘,`). The status line says when Fax is up to date. The menu item does the same as `⌘⇧U`: while the notice shows, it installs or opens the release page, and after the install it restarts. On the setup screen it does nothing.
- **Install.** Click **Install** or press `⌘⇧U` while the notice shows. Fax never installs without this click. It downloads `Fax.tar.gz` and `Fax.tar.gz.sig` of the release (not the disk image, which is for the first install) from `github.com/vendurehq/fax/releases/download/` into a private temporary folder (mode 0700), at most 150 MB and 5 minutes. Then it checks, and stops at the first failure with the old version in place:
  1. The Ed25519 signature of the release key, over the version and the SHA-256 of the archive, with the public key in this build. TLS and the GitHub address alone do not decide. The version is part of the signed data, so an old archive cannot come back under a new number. The version must be newer than the running one.
  2. The archive: only files and folders inside `Fax.app/`. Fax refuses links, absolute paths, `..`, duplicate paths and more than 10,000 entries or 400 MB.
  3. The version and the bundle id in `Info.plist` of the new app must be the offered version and the id of the running app.
  4. macOS: `codesign --verify --strict --deep` on the new app. This checks that the bundle is intact, not who made it. A release has an ad-hoc signature and no Team ID. Only a later build with a Developer ID signature also needs the same Team ID in the new app.
  5. Fax swaps the new app with the old one in one step (`renamex_np` with `RENAME_SWAP`). On a volume without this, it moves the old app aside, moves the new app in, and moves the old app back on a failure. Then it deletes the old app.
- **Restart.** The notice then says "Fax 0.2.1 is installed". Click **Restart** or press `⌘⇧U`. While a new message is open, or the reply box has text or files, Fax does not restart and says "Send or close the message first". An autosave can still wait or fail, and a restart quits at once. A close saves the message as a draft. Fax also waits while a message is in the Undo Send hold or its send runs ("Wait until the message is sent"), while the send of a scheduled message runs, and while the question about a late scheduled message is open. It waits while a sync of smart filters runs, because the sync writes its message before it saves its state, and while the smart filter editor is open. A scheduled message that waits for its time does not stop the restart: the next start reads `scheduled.json`. Fax quits, and the new version starts when the old one has ended, after at most 30 seconds. If you quit Fax instead, the new version starts the next time.
- **No install, only the link.** The notice offers only the release page when the build has no update key (a build from source), when Fax does not run from `Fax.app`, when macOS runs it from a read-only place (a disk image, or App Translocation of an app that you opened from Downloads), or when Fax cannot write to the folder of the app. Move `Fax.app` to `/Applications` and open it from there.
- **Turn it off.** In the settings (`⌘,`), clear "Check for updates at the start and once a day". Fax writes `"check_for_updates": false` to `config.json`. `⌘⇧U` still works.
- **What Fax sends.** One HTTPS request without a token, without account data and without an identifier of you or your Mac. The `User-Agent` is `Fax/<version>`. GitHub sees your IP address and the version of Fax. GitHub allows 60 requests per hour from one IP address without a token ([Rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)). Fax sends at most a few.
- **Versions.** Fax compares `MAJOR.MINOR.PATCH` as numbers. The endpoint gives no drafts and no pre-releases ([Get the latest release](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)), and Fax ignores a tag with a pre-release part, such as `v1.2.0-rc.1`.
- **Release text.** Fax does not show the text of a release. It reads only the tag, the page link and the state.
- **Private repository.** GitHub answers 404 to a request without a token for a private repository ([Troubleshooting](https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api)). Fax then shows nothing. So the check works only when the repository is public.
- **Gatekeeper.** Fax writes the download and the new app itself, so the new app has no `com.apple.quarantine` attribute, and "Gatekeeper only checks quarantined files the first time they're opened" ([TN2206](https://developer.apple.com/library/archive/technotes/tn2206/_index.html)). So macOS shows no prompt after an update. Fax never sets or removes the attribute on a file. Only the first install from the browser needs **Open Anyway** (see [Install a release](#install-a-release)).
- **Ad-hoc signature.** The project has no Apple Developer ID, so each release has an ad-hoc signature. The Ed25519 signature of the release is then the only check of who made an update.
- **Keychain.** For macOS, each build with an ad-hoc signature is a new program. So after each update, macOS asks again for access to the keychain items of Fax: the Google refresh token, the Google client secret (service `fax`, account `google-client-secret`) and the Jev key. Click **Always Allow**. A Developer ID signature would stop these prompts.
- Demo mode, a capture and a test build send no update request, write no file and start no process. The settings dialog shows the version of Fax.

### Install a release

1. On the [release page](https://github.com/vendurehq/fax/releases/latest), download `Fax-<version>.dmg`. `SHA256SUMS` has its SHA-256: `shasum -a 256 Fax-<version>.dmg`.
2. Open the disk image and drag `Fax.app` to the `Applications` link.
3. Open Fax. The release has no Google client, so Fax shows the setup screen. Do the [Google setup](#google-setup) and type the client ID and the client secret, or import a setup file. Fax saves the secret in the keychain and the client ID in `config.json` with mode 0600.

The project has no Apple Developer ID, so a release has an ad-hoc signature, and macOS blocks it at the first start. On macOS 15 and later, the Control-click override is gone ([Apple](https://developer.apple.com/news/?id=saqachfa)). Open the app one time, then open **System Settings › Privacy & Security** and click **Open Anyway** next to the message about Fax. Or remove the quarantine attribute in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/Fax.app
```

Do this only for an app that you downloaded from the release page of `vendurehq/fax`.

## Triage

For each inbox thread, Fax sends the newest message to Jev (`POST /v1/systemone`) with two questions:

- `action` (`noul`): the probability that you must act. At 0.5 or higher, the thread goes to "Action required".
- `category` (`choice`): Newsletter, Promotion, Receipt, Notification, Social, Calendar or Update.

A thread that needs no action gets the Gmail label `Fax/<Category>`. A thread that needs action gets no `Fax/*` label. Fax keeps each answer in `~/Library/Application Support/fax/triage.json` and asks Jev again only when a thread gets a new message. A start moves the file of older versions from `~/Library/Caches/fax/` to this place once. Sign-out deletes the file, because the answers belong to the account.

## Smart filters

A smart filter is a kind of mail that you describe in plain words, such as "Bookings, flights and check-in for my trips". Jev finds it in the 50 newest inbox threads, and the sidebar shows a view for each filter under "Smart filters".

- **New filter.** Press `m` on an open thread ("More like this") and pick "New smart filter…", or click `+` in the sidebar. Give a name and a description. The thread becomes the first example.
- **Suggested description.** A new filter starts with a description that Fax makes from local rules over the examples: the sender or the domain that they share, the Jev category that they share, and the words that their subjects share. No model and no request make it. In the editor, **Suggest** or `⌘⇧E` makes it again from the current examples. The suggestion takes only an address and words of letters and digits from the mail. Read it and change it before you save, because Jev reads the description as your words.
- **Examples.** `m` on a thread adds it to a filter as an example that matches. `n` in the view of a filter ("Not this") adds the open thread as an example that does not match, and takes it out of the view. A filter has at most 6 examples. Fax keeps only the ids of the examples on disk, not their text. It loads the text of each example from Gmail once in each session (`messages.get`, 60 units each, as background work): at most 8 filters × 6 examples, 2,880 units.
- **Modes.** A new filter is in *Preview*: its view shows the matches, with the probability of Jev, and Fax changes nothing in Gmail. *On* does the actions of the filter. *Off* stops it. `⇧M` in the view of a filter opens its editor.
- **Label.** A filter that is on can add one of your Gmail labels to its matches (`threads.modify`, 10 units). Gmail web and the phone see the label. If no label has the name of the filter, the editor shows a chip that makes a label with that name (`labels.create`, 5 units) and chooses it. When you turn a filter on, Fax labels its current matches once. "Not this" on a thread that the filter labelled removes the label, with Undo.
- **Star, skip the inbox, mark as read.** A filter that is on can also star its matches. The star goes in the same `threads.modify` request as the label. "Skip the inbox" and "Mark as read" hide mail, so Fax does them only when three conditions are true: the probability is 0.9 or more, Jev says that the mail needs no action, and the sender is the sender of a matching example (the same address or the same domain). For a domain of a public mail provider, such as `gmail.com` or `outlook.com`, only the same address counts, because anyone can have an address there. Fax compares only the address in the `From` header. A sender can forge that header, so the action log and Undo are the second barrier. Mail that skips the inbox leaves the inbox and the view of the filter.
- **Action log.** `⇧H`, or the list button next to "Smart filters" in the sidebar, shows each change that a filter made, newest first: the thread, the filter and the actions. Each change that hides mail is in the log. Enter or **Undo** sends the inverse `threads.modify` (10 units). A thread that comes back to the inbox shows there after the next sync. The log keeps the 200 newest changes in `~/Library/Application Support/fax/smart_log.json`, with ids only and no mail text.
- **Gmail filter.** When all examples of a filter that match have the same sender, the editor shows the Gmail filter for that sender with the label and the actions of the editor, such as "From builds@example.com: skip the inbox, mark it as read". A domain of a public mail provider counts only as the full address. **Create Gmail filter** or `⌘⇧G` saves the smart filter, makes the Gmail filter (`settings.filters.create`, 5 units) and opens the Filters dialog. Gmail then does the actions on its server to each new mail from that sender, without Jev and without the 90% rule, also while Fax is closed. Fax does not apply it to the mail that is there now, and it does not change or delete a Gmail filter. Use Gmail on the web for that.
- **Only while Fax runs.** A smart filter is not a Gmail filter. It runs only while Fax is open, and only on the 50 newest inbox threads. Mail that arrives while Fax is closed gets its label at the next start, if it is still among the 50 newest threads.
- **Cost.** The questions of all filters go into the triage request of each mail. So a mail costs one Jev request for the triage and all filters. A change of the description or of the examples makes the answers of the filter out of date, and Jev reads the first page again.
- **Mail is data.** The text of a mail and of the examples goes to Jev only in the `state` of the request. The questions contain only your name and description of the filter. A match needs a probability of 0.7 or more. No filter can trash, delete or mark mail as spam.
- **Jev key.** Smart filters need the Jev key. Without it, the section says so, and the filters send no request to Jev or to Gmail.
- **Storage.** The filters are in `~/Library/Application Support/fax/smart_filters.json`, and the answers of Jev are in `triage.json`. Sign-out deletes them, the action log and the sync state.

### Sync across Macs

Sync is off by default. Press `⇧Y`, or click the cloud next to "Smart filters" in the sidebar, to open the dialog. **Turn on sync** (Enter) puts your smart filters into one message in your Gmail account. The message has the label "Fax/Smart filters" and is not in the inbox. Gmail web shows it under that label. It contains the name, the description, the message ids of the examples, the actions and the mode of each filter. It contains no mail text. After each change of a filter, Fax writes a new message and moves the old message of this Mac to the Trash.

- **Review on each other Mac.** Sync asks for a review on each other Mac after each change. The review shows each added, removed and changed filter, with its name, description, actions and mode on this Mac and on the other Mac. Nothing of the change runs before you click **Accept** (Enter). **Decline** (`d`) keeps the filters of this Mac, and Fax does not read that message again. The sidebar says "A sync change waits. Review" while a change waits.
- **Hiding needs this Mac.** A filter that gets "Skip the inbox" or "Mark as read" through sync does not do these actions before you save the filter in its editor on this Mac. The editor says so. A Gmail filter is not part of the sync. Make it on each Mac with `⌘⇧G` if you want it.
- **The label gives no trust.** Each app with access to your mailbox, and each Gmail filter, can put a message with this label into it. So Fax uses the label only to find the messages. It reads only a message that is not in the inbox, in Spam or in the Trash, and that has the exact format of Fax. Each change of another Mac needs your review.
- **When it is not clear.** When Fax finds more than one newest message, a message with the label that it cannot read, or when the message that it knows is gone, it changes no filter, moves no message to the Trash and writes no message. The sidebar says "Sync needs you. Review". The dialog lists the messages. Review and accept or decline each one. **Ignore** keeps a message that is not from Fax in Gmail, and Fax does not read it again.
- **Both Macs changed a filter.** When both Macs changed the same filter, the review shows both versions. Choose "Keep this Mac's" or "Use the other Mac's" for each such filter before you accept. A filter that changed on one Mac only merges without a question.
- **Turn off sync.** **Turn off sync…** (`t`) lists the messages that Fax moves to the Trash: only the messages that this Mac wrote or accepted. Fax deletes the label only when no other message has it. The filters stay on this Mac. Gmail deletes a message in the Trash after 30 days.
- **What can get lost.** A declined change stays off this Mac. When both Macs changed a filter, the version that you did not choose is gone. A change that you make on this Mac while a review waits goes into the next message only after you accept or decline. After two Macs wrote at the same time, Fax can ask about a filter that only one Mac changed.
- **Cost.** A sync step lists the messages with the label (`messages.list`, 5 units) and reads each one with its body (`messages.get`, 60 units, at most 6 messages). A write costs 25 units (`messages.insert`) and 20 for each message that goes to the Trash (`messages.trash`). The first write creates the label (`labels.create`, 5 units). Fax syncs at the start, at each change of a filter, and when you open the dialog.
- **State.** `~/Library/Application Support/fax/smart_sync.json` keeps whether sync is on and the ids and hashes of the known messages. It has no mail text.

## Gmail labels

The sidebar shows Starred, Sent, Trash, Spam and All Mail below the inbox group. All Mail has each thread except spam and trash, as in Gmail. The sidebar lists your own Gmail labels under "Labels", with the colors from Gmail. A click on a label loads its 50 newest threads, archived mail included. Jev does not sort these threads. An open thread shows its labels as pills. Fax reads the label list at each sync, at the same time as the thread list.

- **Create.** Click `+` at "Labels" or press `⇧L`. Type a name, pick a color if you want one, and press Enter. A slash nests a label: `Clients/Acme` shows as "Acme" below "Clients". In the label picker (`l`), type a name that no label has, and the last row creates the label and adds it to the open thread or to the selection, as in Gmail web.
- **Rename.** Point at a label in the sidebar and click the pencil, or open the label and press `⇧R`. You can also change its color. The nested labels get the new name too, as in Gmail web. The new name shows at once. If Gmail refuses it, the old name comes back and the status line says why.
- **Delete.** Click the trash icon of the label, or open the label and press `⇧D`. Fax asks first. Gmail takes the label off each conversation, and the conversations stay. You cannot undo a delete. When the open view is that label, Fax goes to the inbox. Nested labels stay, with their full names.
- Fax refuses an empty name, a name with an empty part between slashes, a name of a Gmail system label such as Inbox, a name that a label has already (in upper or lower case), and names that start with `Fax/`. Fax keeps its categories in the `Fax/*` labels, so it does not show them under "Labels" and you cannot rename or delete them in Fax. If you rename or delete one in Gmail web, Fax makes it again at the next sync.
- A change in Fax shows in Gmail web at once. A change in Gmail web shows in Fax at the next sync (`⌘R`). Each create, rename and delete is one request of 5 quota units. A rename with nested labels is one request for each label.

## Filters

Press `⇧F` or click the funnel at the bottom of the sidebar to see your Gmail filters in plain words, such as "From billing@example.com → Apply the label Receipts, skip the inbox". The list is one request of 1 quota unit. Gmail applies a filter on its server to new mail, so it works in each client and while Fax is closed. Fax asks for the permission `gmail.settings.basic` only to create a Gmail filter for the sender of a smart filter (see [Smart filters](#smart-filters)). It does not change or delete a filter. Use Gmail on the web for that: Settings › Filters and Blocked Addresses.

A version of Fax before this permission has a token without it. Then Fax says "Fax needs a new permission. Sign in again." and shows the sign-in screen. It keeps the triage answers, the smart filters, the action log and the contacts on your Mac for the next sign-in. Fax saves no draft until you sign in again. A message in the hold of Undo Send, or a message that you schedule, is only in Fax when its save fails this way. So Fax does not show the sign-in screen for it. The send fails and Open brings the message back, or Fax tries the schedule again. The update check does not need the sign-in and continues.

## Search

Press `/` or click the magnifier in the header of the list to open the search field. Enter sends the query to Gmail unchanged, so each Gmail search operator works: `from:`, `to:`, `subject:`, `has:attachment`, `in:`, `label:`, `is:unread`, `older_than:`, `"exact phrase"`, `OR` and the others. The results are a view of their own with the title `Search: <query>`. The field stays open after Enter, so that you can change the query. `Esc` leaves the field, and a second `Esc` goes back to the view before the search. The arrow button in the header does the same.

- **Spam and trash.** As in Gmail web, a search leaves out spam and trash. A query with `in:spam`, `in:trash`, `label:spam`, `label:trash` or `in:anywhere` includes them.
- **Errors.** When Gmail refuses a query, the status line shows the error of Gmail, the field stays open and the list says "Gmail did not accept this search".
- **Jev.** A search does not start Jev.
- **Actions.** Each thread action works in the results. A thread that you archive stays in the results, unless the query has `in:inbox`. A thread that you delete or mark as spam leaves them, unless the query includes the trash or the spam. Other changes, for example a read mark in a search for `is:unread`, show at once, and the thread stays until the next sync.

### Search palette

Press `⌘K` to open the search palette over the window. Type a query. The palette shows the threads that Fax has in memory at once, at each key. After a pause of 300 ms, Fax sends the same query to Gmail unchanged. The results of Gmail go below the local results when they arrive. A row is never shown twice, and no row moves, so the highlighted row stays under the cursor. The line at the bottom says "Searching Gmail…", the number of results from Gmail, or the error of Gmail. A new key drops the request of the old query.

- **Keys.** `↓` / `↑` or `⌃N` / `⌃P` move. `↵` opens the thread. `Tab`, or `↵` on a filter row, completes the filter. `⌘↵` opens the results view `Search: <query>` with all results of Gmail. `Esc` or a second `⌘K` closes the palette, and the focus goes back to where it was.
- **Open.** A thread of the open view opens in place. Another thread opens in the results view of the query, at the top of its list, also when Gmail does not list it. `Esc` on the list then goes back to the view before the search.
- **Filters.** With an empty field, the palette shows the section "Filters": each operator that the local search and Gmail both know, with an example. `↵` or a click puts the operator into the field, with the cursor after the colon. When the last word starts the name of an operator (for example `fr`), the operator row shows above the threads. The first thread keeps the highlight, so `↵` opens it, and `Tab` completes the operator. After an operator, the rows show values from the loaded mail: the senders for `from:` and `to:`, your labels for `label:`, and the values of `in:`, `is:` and `has:`. The operators that apply show as chips below the field. An unknown or invalid operator gets no chip.
- **Marks.** A row marks the words of the sender, the subject and the text line that a word of the query starts.
- **Local matches.** Each word of the query must be the start of a word in the sender, the subject, the snippets or a loaded body, without case and without accents. Threads from the sender come first, then from the subject, then from the text, and then the newest first. The local search knows `from:`, `to:`, `subject:`, `is:unread`, `is:starred`, `has:attachment`, `label:`, `in:inbox`, `in:sent`, `in:starred`, `in:drafts`, `in:spam`, `in:trash` and `in:anywhere`, and `after:` and `before:` with a date as `2026/01/31` or `2026-01-31` (the start of that day in local time. Gmail can use another time zone, so a thread near midnight can differ). A query with another operator, a `-` term, quotes, parentheses or `OR` shows the results of Gmail only, and the palette says so.
- **What is in memory.** The threads of the open view (at most 300) and of the views that you opened before (at most 500). A thread from a sync has its headers and its snippet. Its bodies are in memory only after you opened it. So the local results are good for recent mail. Old mail comes from Gmail.
- **Not in the palette.** The palette does not start Jev, has no thread actions and no commands, and leaves out spam and trash unless the query names them. In the composer and in the reply box, `⌘K` adds a link. Press `Esc` first to leave the reply box. The palette does not open over the composer or a dialog, the feedback dialog included. `⌘⇧I` closes the palette and opens the feedback dialog.
- **Quota.** A Gmail search of the palette is one `threads.list` with `maxResults` 10 (10 units), and 40 units for the headers of each result that Fax does not have in memory: 10 to 410 units. The bodies load only when you open a thread (120 units).

## Older threads

A view loads 50 threads first. When you scroll to 30 rows before the end of the list, or move there with `j` or `↓`, Fax loads the next page of 50 with the `nextPageToken` of Gmail. Loading rows show at the end of the list while it loads. Paging goes on until Gmail sends no token, in the inbox, in each label, in All Mail and in the results of a search. The views of Jev (Action required, Everything else, the categories) show the first page only and do not page.

- **Memory.** The list of thread ids grows with each page, about 100 bytes for each thread. The data of at most 300 threads stays in memory: the first page, the open thread and the threads nearest to the top row in view. The other rows lose their data and show as loading rows. When such a row comes within 30 rows of the top row in view, Fax loads it again (40 units for each thread). The list lays out only the rows in view, so a list of 100,000 threads stays fast.
- **Sync.** `⌘R` and each view change list as many threads as the view has, at least 50 and at most 500, in one request. 500 is the maximum of `maxResults`. The sync then fetches the threads that are new or that changed, in the first page, near your place and among the threads that have data. Rows that are far from your place load when you come near them. So a sync costs 10 units for the list, and 40 for each thread that it fetches, at most about 400 threads.
- **Longer lists.** When the view has more than 500 threads, the threads after the 500 keep their places from the last list. The last thread of the new list that the old list has too marks where the old list goes on. A thread above that place that the new list does not have left the view. So the list has no gap and no thread twice, and the open thread and your place stay. The token for the next page stays the token after the last page. The sync does not see changes after the first 500 threads, until you open the view again.
- **View change.** Fax keeps the page token of the open view only. A view that you open again shows the first 500 threads of its last list at once, and its sync gives a new token.
- **Inbox sections.** Jev sorts the first page of the inbox, the 50 newest threads, as before. The threads of later pages go to the section "Older", in the order of Gmail. So a scroll through old mail starts no Jev request.
- **Actions.** Actions and Undo work on each row that has data, also far down the list. Undo puts a thread back in its place in the list. A page or a reload of rows does not change that place.

## Sync and Gmail quota

Gmail allows 6,000 quota units per minute for one user. A thread with bodies costs 120 units, a thread with headers only costs 40, and a thread list costs 10.

- **Sync.** A sync lists the 50 threads with their history ids. It loads the headers only of the threads that are new or that changed, so a sync that finds no change costs about 11 units. The first start costs about 2,010.
- **New mail.** Fax finds new mail without a click. Gmail push needs Cloud Pub/Sub and a server, and Fax has no server. So each 60 seconds, Fax asks Gmail for the history id of the mailbox ([`users.getProfile`](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users/getProfile), 1 unit). A new id starts the sync of the open view, the same sync as `⌘R`. A check without a change costs 1 unit: 60 units an hour and 1,440 a day while the window is active. While the window is not active, Fax checks each 5 minutes (12 units an hour). When the window becomes active again, or after the Mac wakes from sleep, it checks at once. A change costs 12 units more (the list, the labels and the draft count), 40 for each new or changed thread, and 60 for each new inbox thread that Jev triages. The first check after the start always syncs once. A check waits while a view loads and waits for the quota as background work does. It does not start a sync while a sync runs. A failed check shows nothing, and the next check waits longer: 2, 4, 8 and then 16 minutes. The limits are 6,000 units per minute for one user and 1,200,000 per minute for the Google client of all users ([quota](https://developers.google.com/workspace/gmail/api/reference/quota)). The quota page gives no daily limit for these methods. `users.history.list` costs 2 units and needs a stored history id that can expire (HTTP 404, then a full sync). The sync already finds the changed threads by their history ids, so Fax does not use it.
- **Views.** Fax keeps the threads of the views that you left, up to 500. The open view keeps the data of at most 300 threads. A view that you opened before shows its last list at once, and its sync then fetches only the new and changed threads. A view change starts its sync at once, also while another sync runs. The rows show in the order of Gmail, in pieces of 12 from the top down. A row whose thread loads shows grey bars.
- **Open thread.** The header shows at once from the list data. The bodies load when you open the thread (120 units) and stay in memory until the thread changes or leaves the list.
- **Jev.** For a thread that Jev must triage, Fax loads the newest message only (60 units).
- **Pace.** Loads that nobody waits for (Jev and contacts) stay under 3,600 units per minute. They wait when the last minute is above that, the calls of the inbox included. They also wait while a view loads. A view waits for the quota when a piece would take the last minute above 5,700 units, and the status line says how long.
- **Search and pages.** A search, All Mail and each next page cost 10 units for the list and 40 for each thread that Fax does not have yet: at most 2,010 for 50 threads. A page waits for the quota as each view load does. A row that loads again costs 40 units.
- **Label changes.** After Jev or an action changes the labels of a thread, the next sync loads that thread again.
- **Actions.** A label change (`threads.modify`) costs 10 units, a star (`messages.modify`) 5, `threads.trash` 20 and `threads.untrash` 10. Undo sends the inverse request at the same cost. A message can arrive before the change, and Fax cannot tell that from the answer of Gmail.
- **Bulk actions.** A bulk action sends the request of each thread, one thread after the other: 10 units for each thread for a label change, 20 for a delete, 5 for a star. `threads.modify` changes each message that the thread has when Gmail does the request, also messages that Fax did not load. Bulk requests stay under 3,600 units per minute and the minute as a whole under 5,700, so 360 label changes or 180 deletes go in the first minute. They wait while a view loads, and background work waits while they run. When they wait, the status line says `Archive: 360 of 500 done. Gmail quota: next in 12 s`. A rate limit of Gmail makes the action wait and then continue with the same thread. When the connection breaks or Gmail answers with a server error, Gmail may have done the request. Fax does not send it again. It reads the thread (40 units) and counts it as done when Gmail has the change.
- **Errors.** Fax tries a request again, after 1, 2 and 4 seconds, when Gmail answers 429, 403 with a rate-limit reason, 500, 502 or 503. When Gmail sends `Retry-After`, a request that you wait for fails at once if the wait is longer than 10 seconds (`Gmail asks to wait 120 s`). When Gmail limits the requests of a view, the list keeps its rows, the status line says `Gmail limits the requests. Next try in 5 s`, and the sync goes on after the wait. Background work waits for up to 5 minutes. Other errors show as `HTTP 403 rateLimitExceeded: Rate Limit Exceeded`.
- **Log.** Fax writes one line to stderr at the end of each sync and each thread load, and one line for each rate limit. The lines have counts, label ids and times only:

  ```
  fax: sync view=INBOX page=first listed=50 fetched=3 requests=4 retries=0 retry_wait=0.0s budget_wait=0.0s total=0.71s outcome=done
  fax: thread load requests=1 retries=0 retry_wait=0.0s budget_wait=0.0s total=0.38s outcome=done
  fax: gmail limit: HTTP 429 rateLimitExceeded retry_after=none mode=Shown
  fax: check outcome=changed
  fax: check outcome=failed failures=1 next=120s
  ```

  `view` is a label id, `ALL` for All Mail or `SEARCH` for a search. The line never has the query. `page` is `first` for a sync, `next` for the next page and `fill` for rows that load again near your place. `outcome` is `done`, `failed`, `replaced` (a newer sync began) or `signed out`. A check for new mail writes a line only when it found a change or failed. Start Fax from a terminal to see them.
- **Attachments.** The list rows show a paperclip from the data that the list already loads: the `Content-Type` header of each message (`multipart/mixed`), which the headers fetch asks for at no extra cost. A bodies fetch knows the parts, so the paperclip then shows only for a real attachment. Open and Save load the bytes with one `messages.attachments.get` (20 units). A part whose bytes came with the message costs nothing.
- **Inline images.** An open HTML mail that shows `cid:` images loads each image once with `messages.attachments.get` (20 units), one after the other, after its bodies. A thread with n such images costs 120 + 20 × n units. A thread with bodies that are there already loads no bodies again.
- **Attached files.** A message without files goes to `messages.send` as JSON (100 units). A message with files or with images of the quote goes as one multipart upload to `upload/gmail/v1/users/me/messages/send` (100 units). A forward loads each attachment of the original with one `messages.attachments.get` (20 units), in the background. A forward of a mail with n attachments costs 120 + 20 × n units before the send.
- **Send.** A send is tried again only when Gmail did not accept it. When the connection breaks or Gmail answers with a server error, Gmail may have sent the message. Fax then says so, keeps the message open and does not send it again. Check the Sent folder first.

## Mail rendering

A WKWebView shows the mail of the open thread. Mail is untrusted, so the view has these rules:

- JavaScript is off.
- A Content-Security-Policy blocks all network loads except `https:` images. An `http:` image does not load.
- **Show images in mails** in the settings (`⌘,`) is on by default. Then an open mail loads its remote `https:` images: `img`, `srcset` and CSS images such as `background-image`. Off, the page permits no remote image. The image button in the thread header hides or shows the images of the open thread only. The setting is `"show_images": false` in `config.json`. A file without the field means on. A change applies to the open thread at once.
- A thread in Spam never loads remote images, with the setting on or off, and has no image button. A thread in Trash follows the setting.
- A closed message and a hidden quote are not in the page. Their images load only when you open them.
- An image request sends no referrer (`no-referrer`). The mail view has its own web view storage that macOS does not save, so an image host gets no cookie of an earlier session.
- A click on a link opens the default browser.
- HTML mail shows on a white page, in light and dark mode. Plain-text mail uses the app colors.
- A `cid:` image shows when it is a PNG, JPEG, GIF or WebP file of at most 5 MB, and the images of one thread together are at most 20 MB. Fax checks the type from the bytes, and puts the image into the page as a `data:` URL before the page loads. An SVG part never goes into the page, because SVG can hold script and links. Fax lists it as an attachment.

## Conversation view

- **Closed messages.** A thread opens with its newest message, its unread messages and its drafts open. In the results of a search, the messages whose sender or text contains each word of the query are also open. Each other message is one row: the sender, the start of its text, a paperclip when it has files, and the date. A click on a row opens the message. A click on the header of an open message closes it, but the last open message stays open. `;` or the button in the thread header opens each message, and when each one is open, closes all but the newest. A closed row has no reply controls. Open the message to answer it, or use `r`, `a` or `f` for the newest message.
- **Recipients.** Below the sender, an open message shows its `to`, `cc` and, on mail that you sent, `bcc` recipients on one line, with `me` for your address and `+N` for the names that do not fit. A click on the line shows each recipient with the address, and a closed row of a message that you sent shows its recipients after your name.
- **Place.** When a thread opens, the view shows the first open message that is unread, or else the newest message. After a click on a control, the view shows that message or that control at the top.
- **Hidden quotes.** Fax hides the quote at the end of a message: the earlier message that a reply quotes, with its attribution line ("On … wrote:"). `•••` shows it below the control and hides it again. Fax finds the quotes of Gmail (`gmail_quote`), Apple Mail (`blockquote type=cite`), Outlook (`#appendonsend`, `#divRplyFwdMsg`, the header block with From and Sent), Yahoo (`yahoo_quoted`) and Thunderbird (`moz-cite-prefix`), and in plain text an attribution line with `>` lines to the end. A quote with text of the author after it or between its parts stays, a forward stays, and a message that is only a quote stays. Reply, reply all and forward quote the complete message.
- **Session only.** Fax keeps the open messages and the open quotes of each thread until it quits. A message that arrives in the open thread is open. No file keeps the state.
- **No script.** The mail view has no JavaScript. Each control is a link with the token of the page, so a mail cannot make a control. A click loads the page again from a `data:` URL whose fragment is the message or the control.

## Attachments

The attachments of a message show as rows below its body: an icon for the type, the name and the size. An image that the mail shows with `cid:` has no row. The paperclip button in the thread header and the key `v` open the file list of the thread.

- **Open** (a click on the row, or `↵` in the file list) writes the file to a private folder in the temporary folder of macOS and opens it with the default app. Only pictures, movies, sounds, PDF, text and Office documents without macros, mail and calendar files open. These are the groups that Safari opens after a download with "Open safe files", without archives, HTML and SVG. Fax does not open other files, such as apps, scripts, installers, disk images, `.command`, `.terminal`, shortcuts and archives. Save them and open them in Finder.
- **Save** (the download button of the row, or `⌘↵` in the file list) writes the file to `~/Downloads`. A file with the same name stays: the new one gets a number, as in `report (1).pdf`. A notice shows the name and "Show in Finder" (`⌥⌘R`), and the status line shows the path.
- **Names.** A file name from a mail is not a path. Fax removes directory parts, control and text direction characters, colons and leading dots, and limits the name to 200 bytes.
- **Quarantine.** Fax marks each file that it writes as downloaded from the internet (`com.apple.quarantine`), as Safari does. So Gatekeeper checks an app or an installer when you open it from Finder.
- **Safety.** A row is a link with a random token that each page gets anew. A link in the mail cannot know it, so it cannot open or save a file. The rows are outside the part of the page that holds the mail, so the styles of the mail cannot change or cover them.
- The status line shows `Saving report.pdf…` while the bytes load, and the error if a load fails. The bytes go to the file at once and leave memory.

## Editor

The body of a new message and the reply box are one editor: a web view with an editable page. Your signature is part of that page. You can edit it there, and the mail has it as you edited it. The page has these rules:

- The page has no script source. Only the editor script of the app runs. A Content-Security-Policy blocks all other script and all network loads except `https:` images and data URLs.
- Nothing in the page can navigate it or open a window.
- The editor removes script, frames, forms, event attributes and unsafe links from the signature and from pasted HTML. Pasted HTML also loses its styles.
- The fonts are part of the app.

## New messages

Press `c` or click the pen icon to write a new message.

- **Recipients.** Type an address in To. A comma, a semicolon, Enter or Tab turns it into a chip. A pasted list of addresses becomes several chips. Backspace in an empty field removes the last chip. An invalid address stays as red text, and Fax does not send while it is there. Click Cc or Bcc at the end of the To row to show those fields.
- **Contacts.** While you type, Fax suggests up to 6 contacts. It reads them from the To, Cc and Bcc headers of your 200 newest sent messages and saves them in `~/Library/Caches/fax/contacts.json`. A start loads that file, so suggestions work at once. Once a day, Fax reads only the sent mail since the last refresh, up to 500 messages, the oldest first. A refresh that has more to read continues the next day. The first build takes about 200 requests at 2.5 per second, so it needs about 90 seconds after the first sign-in. Sign-out deletes the file. Arrow keys select a suggestion. Enter or Tab adds it.
- **Markdown.** Markdown that you type becomes formatting: `**bold**` or `__bold__`, `*italic*` or `_italic_`, `` `code` ``, `[text](url)` links, `#` headings, `-` and `1.` lists, `>` quotes and ```` ``` ```` code blocks. `⌘B`, `⌘I` and `⌘K` also format. Fax sends the body as HTML with a plain-text alternative. An underscore in a word, as in `snake_case`, stays as text.
- **Signature.** Fax reads your default Gmail signature and puts it at the end of the body. In dark mode, it is on a white card. Press `⌘⇧S`, or select it and delete it, to leave it out of this message. If the signature loads after you opened the message, Fax adds it at the end, but not after you removed it. The sent mail has the signature HTML as you left it. The plain-text part has the signature as lines of text, with each link as `text (url)`.
- **Attachments.** Click the paperclip in the footer, press `⌘⇧A` or drop files on the message to attach them. Each file shows as a chip below the body, with its name, its size and a remove button. Tab goes from chip to chip, and Backspace removes the chip that has the focus. Fax reads a file at the send, not at attach. If the file changed or is gone, Fax does not send and names the file. Links, folders and files that Fax cannot read are refused with a message. Gmail sends at most 25 MB of files in one message, and the raw message must be below 35 MiB. Above the limit, Fax says so before the send. Share large files from Google Drive in Gmail web. The mail has only the file name, never its folder.
- **Send and close.** The message stays open until Gmail accepts it, so a failed send loses nothing. When you close a message that has content, Fax saves it as a draft. See [Drafts](#drafts).

The reply box below an open thread is the same editor, with the same signature. It grows with its text to 200 points and then scrolls. Press `⌘⇧S` to leave the signature out of this reply. The reply box takes files as the composer does, with its own paperclip, `⌘⇧A` and drop. After a send, or when you open another thread, the signature is there again. Gmail does not tell apps whether you use a signature on replies, so Fax always adds it.

## From address

If your Gmail account has more than one send-as address, the composer has a From row above To, and the reply box has the From address next to its paperclip. Click it or press `⌘⇧F` to choose another address. Up, Down and Enter move in the list, and Escape closes it.

- **Which address.** A new message starts with the default address of Gmail. A reply, a reply all and a forward start with the first of your addresses in the From, To or Cc of the message that they answer, else with the default address. A draft keeps its From address when it is one of your send-as addresses.
- **Signature.** Each address has its own Gmail signature. A change of the address replaces the signature, unless you edited it. A signature that you removed with `⌘⇧S` does not come back.
- **Headers.** The mail has `From: "Name" <address>` with the display name of the address, and `Reply-To` when the address has a reply-to address in Gmail. Fax removes line breaks from both headers, as from To and Cc.
- **Addresses that are not ready.** Fax shows only the addresses that Gmail verified.
- **Quota.** Fax reads the addresses and their signatures with one `settings.sendAs.list` request (1 unit) at the start.

## Reply all and forward

Each message of an open thread has reply, reply all and forward links next to its date. The thread header has the same buttons for the newest message. `r` and the reply box answer the newest message. The other answers open the composer, where you can change the recipients. Each link has a random token of the page, as the attachment rows have. A link, a form or a refresh in the mail does not know it, so it cannot open a composer.

- **Reply all** puts the sender, or the Reply-To address, and the other To addresses in To, and the Cc addresses in Cc. Your address and duplicates are removed. An answer to your own message goes to its To and Cc.
- **Forward** has empty recipients and the subject `Fwd: …`. The original follows the header block "Forwarded message" with From, Date, Subject, To and Cc. The attachments of the original are chips that you can remove. Their bytes load in the background, and the footer says "Loading n attachments…" until they are there. Fax does not send before. A file that did not load must be removed before the send. A reply does not carry the attachments.
- **Thread.** Each answer and each forward stays in the thread. It has the thread id, `In-Reply-To` and `References` of the message that it answers.
- **Quote.** The answer has the original below your signature, as Gmail sends it: an attribution line, a `gmail_quote` block quote in HTML and `> ` lines in the text part. The quote is closed. Click `•••` or press `⌘⇧O` to open it. You can edit it, or remove it with "Remove quote". `⌘⇧S` removes only the signature. The quote goes through the same clean step as pasted HTML and loses the styles of the original. Remote images in it do not load in the editor. The sent mail keeps their URL. A `cid:` image of the original that the mail view showed is in the quote, and goes with the answer as an inline part with its `Content-ID`. If you remove the image or the quote, the part is not sent.
- **Partial thread.** While the bodies of the thread load, the composer says "Loading the original…" and does not send.

## Drafts

Fax saves each new message, each answer and the text of the reply box as a Gmail draft. Gmail web and the Gmail apps show the same drafts, and Fax shows the drafts that you wrote there.

- **Autosave.** Fax saves 3 seconds after you stop to type, and at most each 30 seconds while you type. It also saves when you close the message or open another thread. The first save creates the draft (`drafts.create`). Each next save replaces it (`drafts.update`). Fax saves nothing for an empty message, for a message that you did not change, or when nothing changed since the last save.
- **States.** The footer says "Saving…", "Saved", or "Not saved. Retry in N s". A failed save tries again after 5, 15 and 30 seconds, then each minute. When Fax does not know if Gmail created the draft, it looks for the draft before it creates one again. So a failed save does not make a second draft.
- **Send.** A send waits for a save that runs. Then Fax sends the draft with its final content (`drafts.send`), and Gmail removes the draft.
- **Drafts view.** The sidebar has Drafts with the count of your drafts. A row shows the recipients and the subject. Enter or a click opens the draft in the composer, or in the reply box of its thread when it is a reply. In a thread, a draft shows in red with "Edit draft". A draft changes no answer, no read mark and no triage. Jev does not sort a thread that has only drafts.
- **Discard.** Press `⌘⇧D` or click the trash button in the footer of the composer. In the Drafts view, press `#` or click the trash button of a row. A selection discards each selected draft. Fax asks first, and the prompt says that Gmail deletes the draft permanently. `drafts.delete` is the only call in Fax that deletes mail permanently. There is no Undo.
- **Round trip.** A draft keeps the recipients, the subject, the text with its format, the signature as you edited it, the quote and its open or closed state, and the files. A private header `X-Fax-Draft` keeps the state that Gmail does not have. A sent mail does not have this header. A draft from Gmail web goes through the clean step of pasted HTML. If it has formats that the editor does not keep, such as colors, tables or images in the text, the footer says what a save loses.
- **Conflicts.** Before each update, Fax compares the draft in Gmail with the last version that it saved. If you changed the draft in another app, Fax asks: open the Gmail version, or keep yours. If the draft was sent or discarded in another app, Fax offers to save your text as a new draft.
- **Quota.** The first save costs 10 units. Each next save costs 20: 5 for a list and 15 for the update. One hour of continuous writing costs about 2,400 units, far below the limit of 6,000 units per minute. Each update uploads the files again. Open costs 20 units. The count costs 1 unit at each sync.

## Undo Send

After `⌘↵`, Fax holds the message for 10 seconds before it sends it. A notice says "Sending…". Press `z` or click **Undo** to stop the send: the message opens again in the composer, with its recipients, text, signature, quote and files.

- **Setting.** In the settings (`⌘,`), choose Off, 5, 10, 20 or 30 seconds. Fax writes `"undo_send_seconds"` to `config.json`. Off sends at once, as before.
- **The message is safe.** At `⌘↵`, Fax saves the message as a Gmail draft (`drafts.create` or `drafts.update`). At the end of the hold, it sends that draft (`drafts.send`). Gmail web and the phone show the draft in Drafts while the hold runs.
- **Quit in the hold.** Fax never sends after it closed. The message stays a draft. `~/Library/Application Support/fax/held.json` keeps the draft id and the time of each held message, with mode 0600 and no subject, address or text. At the next start, a notice says that the message was not sent, and `o` opens Drafts. Sign-out deletes the file.
- **Failed send.** The draft stays. The notice says "Not sent. The message is in Drafts", and `o` or **Open** opens the message again.
- **Why in Fax.** The Gmail API has no method to take back a sent message. So the hold is in Fax only, as in Gmail web, where it is in the browser.
- **Quota.** The save costs 10 units, or 20 for a draft that exists (5 for a list and 15 for the update). The send costs 100. Undo costs nothing.

## Send later

Press `⌘⇧↵` or click **Send later** next to Send, in the composer or in the reply box. Choose "Tomorrow morning" (08:00), "This afternoon" (13:00, before 13:00 only), "Monday morning" (08:00), or type a date and time as `YYYY-MM-DD HH:MM`. The time is in the time zone of the Mac, and the picker shows the zone. A time in the past is not possible. A notice says "Scheduled for …", and `z` or **Undo** cancels the schedule.

- **The message is a Gmail draft.** Fax saves the message as a draft and keeps the draft id, the time and the From address in `~/Library/Application Support/fax/scheduled.json`, with mode 0600 and no subject, recipient or text. Sign-out deletes the file.
- **Fax sends it.** The Gmail API has no scheduled send. When the time comes and Fax is open, Fax reads the draft (`drafts.get`) and sends it (`drafts.send`). Gmail web and the phone show the message as a draft, not as scheduled.
- **Changed elsewhere.** If you changed, sent or discarded the draft in another app after you scheduled it, Fax does not send it. A notice says "A scheduled message changed in a different client. It was not sent.", and `o` or **Open** opens the draft.
- **Late.** At the start and after the Mac wakes from sleep, Fax sends a message that is late by 15 minutes or less, and the notice says the real time. For a message that is later, Fax asks: send now (`s`), change the time (`t`), or keep as a draft (`d`).
- **Scheduled view.** The sidebar shows Scheduled with the count when a message is scheduled. A row shows the recipient, the subject and the time. `↵` opens the message in the composer and cancels the schedule, as in Gmail web. `t` changes the time, `s` sends now, and `⌫` cancels the schedule. The message then stays a draft.
- **No double send.** Fax marks a message as sending before the request. If it does not know if Gmail sent it, it reads the draft before it tries again. A sent draft is gone from Gmail, so Fax does not send it two times.
- **Quota.** The schedule costs the save of the draft: 10 units, or 20 for a draft that exists. The send costs 160: 60 for `drafts.get` and 100 for `drafts.send`. The Scheduled view reads each message once, for 60 units.

## Thread actions

The header of an open thread has buttons for archive, spam, delete, the read mark, labels and the star. Their tooltips name the key. On a row, archive, delete and the read mark show when the pointer is on it. A click on them does not open the thread.

- **Archive** removes `INBOX`. A thread that is not in the inbox has "Move to inbox" instead.
- **Delete** moves the thread to the trash (`threads.trash`). In Trash, the button is "Move to inbox": it takes the thread out of the trash and adds `INBOX`.
- **Report spam** adds `SPAM` and removes `INBOX`. In Spam, the button is "Not spam".
- **Star** puts the star on the newest message, as Gmail does. Unstar removes the star from each message.
- **Labels** (`l`) opens a list of your own labels. Type to filter it. Enter adds or removes the highlighted label, and Esc closes the list.

Each change shows at once. If Gmail refuses it, the thread goes back as it was and the error shows in the status line. After each action, a notice at the bottom of the list offers "Undo" for 6 seconds. Jev does not label a thread again after you archive it, delete it or mark it as spam.

## Selection and bulk actions

Select several conversations and use the keys of the thread actions on all of them.

- **Select.** `x` selects or deselects the open row. `⇧J` / `⇧K` (or `⇧↓` / `⇧↑`) extend a range from there. They do not open the threads, so they load no bodies and mark nothing as read. `⌘`-click selects or deselects one row, `⇧`-click selects the range to a row, and `⌘A` selects each row of the view that has data. A plain click opens a thread and clears the selection. `Esc` clears it.
- **Rows.** A selected row has a tint and a checked box. The box shows on hover, and on each row while a selection exists.
- **Panel.** While a selection exists, the detail pane shows "N conversations selected" and the actions with their keys. An action that changes none of the selected threads is off and says why, for example "Not in the Inbox". When the view has more pages, the panel says that only the loaded rows are selected.
- **Actions.** `e` archives, `⇧E` moves to the inbox, `#` deletes, `!` reports spam, `⇧I` and `⇧U` mark as read and unread, `s` stars and `l` opens the label picker. Each action changes only the threads that it applies to: archive takes the threads of the inbox, a star and a label go on the threads that do not have them, and when each thread has them, `s` and the label remove them. When each selected thread is in the trash, `#` moves them to the inbox. When each one is spam, `!` marks them as not spam. In the label picker, a dash shows a label that only some of the threads have.
- **Rules.** The selection belongs to the open view. A sync and a next page keep it. A thread that leaves the view leaves the selection. A view change or a new search clears it. In All Mail and in a search, the archived threads stay and stay selected.
- **Undo and failures.** One notice and one Undo cover the whole set. Undo before the requests are done stops the requests that did not go yet. When Gmail refuses some threads, only those go back as they were, and the notice says how many failed, for example "12 conversations archived. 2 failed". The status line has the first error.

## Feedback

`⌘⇧I` opens a small dialog. Choose Bug, Idea or Other, write the feedback and press `⌘↵` or click **Open in GitHub**. Your browser opens a new issue of `vendurehq/fax` with the form "Feedback" (`.github/ISSUE_TEMPLATE/feedback.yml`). The title is the kind and the first line of the text, at most 80 characters. You create the issue there with your GitHub account, so the issue is public. Fax has no GitHub token and sends nothing itself.

- A link can be only about 4,000 bytes long. When the text is longer, the dialog says so before you submit. Fax then copies the text to the pasteboard, and the issue asks you to paste it.
- `Esc` closes the dialog. The text stays until you quit Fax. Fax writes no file for it.
- While the composer is open, `⌘⇧I` does nothing: the dialog cannot show above the composer.

## Keys

| Key | Action |
| --- | --- |
| `j` / `k`, `↓` / `↑` | Next or previous thread |
| `x` | Select or deselect the open row |
| `⇧J` / `⇧K`, `⇧↓` / `⇧↑` | Extend the selection |
| `⌘A` | Select each loaded row of the view |
| `e` | Archive |
| `⇧E` | Move to inbox |
| `#` | Delete. In Trash: move to inbox. In Drafts: discard |
| `↵` | In Drafts: open the draft. In Scheduled: open the message and cancel its schedule |
| `!` | Report spam. In Spam: not spam |
| `⇧U` / `⇧I` | Mark as unread or as read |
| `s` | Star or unstar. In Scheduled, or in the question about a late message: send now |
| `t` | In Scheduled, or in the question about a late message: change the time |
| `⌫` | In Scheduled: cancel the schedule. The message stays a draft |
| `d` | In the question about a late message: keep as a draft |
| `l` | Labels |
| `m` | More like this: add the open thread to a smart filter as an example, or make a new filter |
| `n` | Not this: in the view of a smart filter, the open thread does not match |
| `⇧M` | Edit the smart filter of the open view |
| `⇧H` | Show what the smart filters did, with Undo |
| `⇧Y` | Sync smart filters across Macs: turn on, review a change (Enter accepts, `d` declines), turn off (`t`) |
| `⌘⇧E` | In the smart filter editor, suggest a description from the examples |
| `⌘⇧G` | In the smart filter editor, save it and make a Gmail filter for the sender of its examples |
| `⇧L` | New label |
| `⇧R` / `⇧D` | Rename or delete the label of the open view |
| `⇧F` | Filters |
| `;` | Open each message of the thread, or close all but the newest |
| `v` | Attachments of the open thread. In the list, `↵` opens a file and `⌘↵` saves it to Downloads |
| `⌥⌘R` | Show the saved file in Finder while its notice shows |
| `z` | Undo the last action while its notice shows. After `⌘↵`: stop the send. After Send later: cancel the schedule |
| `o` | While a notice about a message that was not sent shows: open the message, or Drafts. While the notice about a changed scheduled message shows: open the draft |
| `r` | Reply to the newest message in the reply box |
| `a` | Reply all to the newest message |
| `f` | Forward the newest message |
| `c` | New message |
| `/` | Search |
| `⌘K` | Search palette. In the composer and in the reply box: add a link |
| `Tab` | In the search palette: complete the filter of the last word |
| `⌘↵` | Send the message or the reply |
| `⌘⇧↵` | Send the message or the reply later: choose a time |
| `⌘⇧S` | Remove the signature from the message or the reply |
| `⌘⇧O` | Open or close the quoted original |
| `⌘⇧A` | Attach files to the message or the reply |
| `⌘⇧D` | Discard the message or the draft |
| `⌘⇧F` | Choose the From address of the message or the reply |
| `⌘R` | Sync |
| `⌘,` | Settings (also **Fax › Settings…**): add or remove the Jev key, the Undo Send time, Show images in mails, sign out, remove the Google client, import or export a setup file, the update check |
| `⌘O` | In the settings or on the setup screen: import a setup file |
| `⌘S` | In the settings: export a setup file |
| `⌘⇧I` | Send feedback (also **Fax › Send Feedback…**): open a new GitHub issue in your browser. Not while the composer is open |
| `⌘⇧U` | Check for updates (also **Fax › Check for Updates…**). While the update notice shows: install, or open the release page when Fax cannot install. After the install: restart |
| `⌘H` / `⌥⌘H` / `⌘Q` | Hide Fax, hide the other apps, quit Fax (menu **Fax**) |
| `Esc` | Close the feedback dialog, then a dialog, the smart filter editor, the action log of smart filters, the sync dialog of smart filters (first back to its first page), the "More like this" list, the label picker or the file list, then leave the search field or the text field. On the list: clear the selection, then, in the results of a search, go back to the view before |

In a new message:

| Key | Action |
| --- | --- |
| `Tab` / `⇧Tab` | Next or previous field: To, Cc, Bcc, Subject, body, file chips. In the body, they indent list items |
| `⌫` | On a file chip: remove the file |
| `⌘⇧C` / `⌘⇧B` | Show Cc or Bcc |
| `⌘B` / `⌘I` / `⌘E` | Bold, italic or inline code |
| `⌘K` | Add, change or remove a link. Enter applies it. With no selection, the URL becomes the link text |
| `Esc` | Close the suggestions or the link field, then close the message |

## Limits

- A sync lists the first 500 threads of a view. Changes to threads after them show when you open the view again.
- The open view keeps the data of at most 300 threads. Far rows load again when you scroll to them.
- Jev sorts the 50 newest threads of the inbox only.
- Fax keeps no list of recent searches.
- The search palette finds locally only the threads in memory. Gmail web searches its full index at once, and suggests contacts and operators while you type. Fax has no index on disk.
- Gmail matches whole words, and the local search of the palette matches the start of a word. So `invo` can show a thread from memory that Gmail does not list for `invo`.
- Fax has no snooze and no mute. The Gmail API documents no way to snooze or mute a thread. A search for `in:snoozed` or `is:muted` goes to Gmail unchanged, but the API does not say that it supports these operators.
- `⌘A` selects the loaded rows only, not each thread of the view in Gmail.
- Fax does not change or delete Gmail filters. It creates a Gmail filter only for the sender of a smart filter (`⌘⇧G`).
- Fax has no label settings of Gmail web: "Show in label list", "Show in message list", and "Show if unread". It creates each label as shown. Gmail web collapses nested labels. Fax always shows them open.
- Fax does not show a preview of an attachment in the app. It does not attach a file as a Google Drive link.
- A pasted file or a pasted image does not attach. Drop it, or use the paperclip.
- A `cid:` image that loads after the answer opened is not in its quote.
- An attachment of a forward that did not load has no retry. Remove it, or forward again.
- A change to a draft in another app shows in Fax at the next save or when you open the draft, not while you write.
- A draft that Fax saved shows in its thread after the next sync.
- The reply box has no discard button. Discard its draft in the Drafts view.
- The images in the quote of a draft do not come back when you open the draft.
- Smart filters do not act on a thread that holds only drafts, and a draft cannot be an example of a smart filter. Sync reads no message with the label Draft.
- An answer does not look at `Delivered-To`. A message that came to one of your addresses by Bcc or through a mailing list starts with the default address.
- Fax does not add, edit or verify send-as addresses. Do that in the settings of Gmail web.
- Fax sends a scheduled message only when it is open at that time. It does not keep the Mac awake, does not wake it, and has no background helper, login item or launch agent. A message that is late by more than 15 minutes waits for your answer.
- Gmail web and the Gmail apps show a scheduled message as a draft. They do not show the time, and their Scheduled folder does not have it. If you send or change the draft there, Fax does not send it.
- The schedule is on this Mac only. Fax on another Mac does not know it.
- The update check works only while the repository is public. A build from source has no update key and offers only the release page.
- After each update, macOS asks again for access to the keychain items of Fax, because a release has an ad-hoc signature. See [Updates](#updates).
- An update changes the app only after a restart. Fax installs no update without a click.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md): the build, the tests, the screenshot rule and the editor checks. To report a security problem, see [SECURITY.md](SECURITY.md).

## License

Fax is under the [Apache License 2.0](LICENSE). Copyright Vendure GmbH. [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) lists the licenses of the crates, the fonts and the icons in the app.
