# Setup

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
2. Enable the Gmail API and the Google Calendar API for the project. Fax uses the Calendar API only for the answers to invites.
3. Configure the OAuth consent screen (Google Auth Platform, "Audience"):
   - **Internal**, for a Google Workspace organization. Only the users of the organization can sign in. The project must belong to the organization.
   - **External**, for a personal Gmail account. Keep the publishing status "Testing", and add each address that signs in as a test user.
4. Add the scopes to the consent screen (Google Auth Platform, "Data Access"): the two Gmail scopes `https://www.googleapis.com/auth/gmail.modify` and `https://www.googleapis.com/auth/gmail.settings.basic`, `https://www.googleapis.com/auth/userinfo.profile` for the photo of the account, `https://mail.google.com/` for the IMAP signal of new mail, and `https://www.googleapis.com/auth/calendar.events` for the answers to calendar invites.
5. Create an OAuth client ID of type **Desktop app**. Copy the client ID and the client secret.
6. Give them to Fax: on the setup screen, with a setup file, in the environment variables, or in a build. See [Configuration](#configuration).

What Google says about these choices:

- **The client secret of a desktop app is not a secret.** "Desktop apps are public clients and cannot keep secrets confidential. Always use PKCE" ([OAuth 2.0 for iOS & Desktop Apps](https://developers.google.com/identity/protocols/oauth2/native-app)). "In this context, the client secret is obviously not treated as a secret" ([Using OAuth 2.0](https://developers.google.com/identity/protocols/oauth2)). The same page marks `client_secret` as "Optional" in the token requests. Fax always sends it.
- **Both scopes are restricted.** The [Gmail API scopes](https://developers.google.com/workspace/gmail/api/auth/scopes) page lists `gmail.modify` ("Read, compose, and send emails from your Gmail account") and `gmail.settings.basic` ("See, edit, create, or change your email settings and filters in Gmail") in the table of restricted scopes. Restricted scopes "provide wide access to Google user data and require restricted scope OAuth App Verification". Fax needs `gmail.modify` to read, label, archive, trash and send mail. It does not permit a permanent delete, so Fax never deletes mail. `gmail.settings.basic` is for Gmail filters.
- **`https://mail.google.com/` is restricted too.** The scopes page describes it as "Read, compose, send, and permanently delete all your email from Gmail". "The scope for IMAP, POP, and SMTP access is https://mail.google.com/" ([OAuth 2.0 mechanism](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol)). Fax uses it only to sign in to IMAP for the signal of new mail (see [Sync and Gmail quota](sync-and-quota.md)). The Gmail API requests still use `gmail.modify`, so Fax never deletes mail permanently. A sign-in from before this scope keeps the check each minute. Sign out and sign in again to turn the signal on. When the consent screen does not have this scope, or the user does not grant it, the sign-in works without the signal.
- **`calendar.events`** is described as "View and edit events on all your calendars" ([Calendar API scopes](https://developers.google.com/workspace/calendar/api/auth)). Fax uses it to find the event of an open invite and to set your answer (see [Calendar invites](mail.md#calendar-invites)). It never deletes an event. A sign-in from before this scope shows invites without the answer buttons. Sign out and sign in again to turn them on. When the project does not have the Calendar API, the card says "The Google Calendar API is off for this Google client". To turn it on, open [APIs & Services, Library](https://console.cloud.google.com/apis/library/calendar-json.googleapis.com) in the Google Cloud console, select the project of the client, and click **Enable**. Then open the invite again. Google can need a few minutes until the change applies.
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

In the section **Account** of the settings page (`⌘,`), **Sign out** removes the refresh token, and **Remove** removes the client of `config.json` and its secret in the keychain, signs out and shows the setup screen. Sign out and Remove delete the data of the account: the Jev answers, the contacts, the smart filters, `held.json`, `scheduled.json` and the [local mail](privacy.md#local-mail). They keep the Jev key, `check_for_updates`, `undo_send_seconds` and `show_images`. A client of the environment variables or of the build cannot be removed there.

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

- **Export.** In the section **Data** of the settings page (`⌘,`), click **Export…** (`⌘S`). Choose the parts (`C` for the client, `J` for the Jev key) and press `Enter`. Fax writes the file with mode 0600 to the place that you choose. The file contains the client secret and the Jev key as plain text. Share it in a password manager, not by mail or chat.
- **Import.** Click **Import…** (`⌘O`) in the settings or **Import setup file…** on the setup screen, drop the file on the setup screen, or open it in Finder. Fax shows the client ID, the last 4 characters of the secret and of the key, and what the import adds or replaces on this Mac. Nothing changes before you press `Enter` or click **Import**. The import saves the secret and the key in the keychain and the client ID in `config.json`. It sends no request and does not sign in. When it replaces the client of a signed-in account with another client, Fax signs out. When changes [wait for Gmail](mail.md#offline-changes) or messages wait in the [outbox](writing.md#outbox), the first import of such a file does not act: the status line says how many are not in Gmail yet, and a second import in the next 10 seconds goes on and drops them. A client of the environment variables and a Jev key of `TYPESAFE_API_KEY` or `config.json` stay, and the confirmation says so.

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
| `FAX_UPDATE_PUBLIC_KEY` | The public key of the release key, 64 hex characters. Without it, the app offers no install, only the release page. A malformed key fails the build. See [RELEASING.md](../RELEASING.md). |
| `FAX_BUNDLE_ID` | The bundle identifier. Default `io.vendure.fax`. |
| `FAX_VERSION` | The version in `Info.plist`. Default: the version in `Cargo.toml`. |
| `FAX_SIGN_IDENTITY` | A "Developer ID Application" identity in your keychain. Without it, the signature is ad hoc, and Gatekeeper blocks the app on other Macs. |
| `FAX_NOTARY_PROFILE` | A profile of `xcrun notarytool store-credentials`. With `FAX_SIGN_IDENTITY`, the script notarizes the app and staples the ticket. |

The workflow "Release" (`.github/workflows/release.yml`) runs the script for a tag `v<version>` and publishes the app on a GitHub Release. See [RELEASING.md](../RELEASING.md). The workflow "Build app" (`.github/workflows/build-app.yml`) is for a test build of any branch without a release. It uploads `Fax.zip` for 1 day. Both workflows build without a Google client, and both stop when the binary contains one.

The app needs no file next to the binary. The fonts, the icons and the editor script are part of the binary. `scripts/build-app` puts the app icon `assets/icon/Fax.icns` into the bundle.

## Jev

Jev is a classification model of TypeSafe (`api.typesafe.ai`). Each call costs money, so a build never contains a Jev key. Each user adds a key of their own:

1. In the [TypeSafe console](https://console.typesafe.ai/), create an API key.
2. In Fax, press `⌘,`, click the settings button at the bottom of the sidebar, or click **Add key** in the sidebar to open the settings page. Paste the key in the row **Jev key** and click **Save to keychain**. Or import a setup file with a Jev key (see [Setup file](#setup-file)).

Fax reads the key from the first source that has one: the environment variable `TYPESAFE_API_KEY`, then `typesafe_api_key` in `config.json`, then the keychain. **Remove key** in the settings removes only a key in the keychain. Without a key, the sidebar says "Jev is off. Add key", and the inbox threads stay in an "Unsorted" section.
