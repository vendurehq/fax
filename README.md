<p align="center">
  <img src="assets/readme/banner.png" alt="Fax. Your inbox. Sorted. A blue retro fax feeds a curled sheet of cream paper." width="1280" />
</p>

<h1 align="center">Fax</h1>

<p align="center">A native Gmail client for macOS, built with Rust and GPUI.</p>

<p align="center">
  <a href="https://github.com/vendurehq/fax/actions/workflows/ci.yml"><img src="https://github.com/vendurehq/fax/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-02aaf0" alt="License: Apache-2.0" /></a>
  <a href="docs/setup.md#requirements"><img src="https://img.shields.io/badge/platform-macOS-131b21" alt="Platform: macOS" /></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/thread-dark.webp" />
    <source media="(prefers-color-scheme: light)" srcset="assets/readme/thread-light.webp" />
    <img src="assets/readme/thread-light.webp" alt="Fax with its inbox sorted into Action required and Everything else, and an open email alongside it. All messages are invented demo data." width="1280" />
  </picture>
</p>

## Why Fax

- Sort the 50 newest inbox threads into "Action required" and "Everything else" with optional [Jev](docs/setup.md#jev).
- Move through threads with `j` and `k`, archive with `e`, and undo the last action with `z` while its notice shows.
- Search with `/` and Gmail operators such as `from:` and `has:attachment`.
- Find a thread with `⌘K`: the mail in memory shows at once, and the results of Gmail follow.
- Write a new message with `c`. Type Markdown for headings, lists, links and code, with your Gmail signature below.
- Reply all with `a`, forward with `f`, and attach files with `⌘⇧A`.
- Save a reply that you write often as a template, and insert it with `⌘⇧T`.
- Describe a smart filter in plain words. Preview its matches before you turn on its label and other actions.
- Select conversations with `x`, extend the range with `⇧J` or `⇧K`, then archive, star or label them together.
- Get a macOS notification for new inbox mail, and the count of unread inbox threads on the Dock icon. See [Notifications](docs/notifications.md).
- Archive, star and label without a connection. The changes wait on this Mac and go to Gmail when the connection is back. See [Offline changes](docs/mail.md#offline-changes).
- Open a thread without a wait. Fax keeps the mail of your views on this Mac and loads the bodies in the background. See [Privacy](docs/privacy.md#local-mail).

## Quick start

You need macOS 13 or later, Rust stable and the Xcode Command Line Tools. See [Requirements](docs/setup.md#requirements).

```sh
git clone https://github.com/vendurehq/fax.git
cd fax
cargo run --release
```

On first launch, add your own OAuth client with [Google setup](docs/setup.md#google-setup). Add a [Jev key](docs/setup.md#jev) to enable inbox sorting and smart filters. Fax is in early development. See [State](#state) and [Limits](docs/limits.md) before you connect an account.

## State

Fax is in early development. One Gmail account at a time. Releases are on the [Releases page](https://github.com/vendurehq/fax/releases) of the repository. See [Updates](docs/updates.md). The [documentation](docs/README.md) and [Limits](docs/limits.md) say what works and what does not.

## Install a release

1. On the [release page](https://github.com/vendurehq/fax/releases/latest), download `Fax-<version>.dmg`. `SHA256SUMS` has its SHA-256: `shasum -a 256 Fax-<version>.dmg`.
2. Open the disk image and drag `Fax.app` to the `Applications` link.
3. Open Fax. The release has no Google client, so Fax shows the setup screen. Do the [Google setup](docs/setup.md#google-setup) and type the client ID and the client secret, or import a setup file. Fax saves the secret in the keychain and the client ID in `config.json` with mode 0600.

The project has no Apple Developer ID, so a release has an ad-hoc signature, and macOS blocks it at the first start. On macOS 15 and later, the Control-click override is gone ([Apple](https://developer.apple.com/news/?id=saqachfa)). Open the app one time, then open **System Settings › Privacy & Security** and click **Open Anyway** next to the message about Fax. Or remove the quarantine attribute in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/Fax.app
```

Do this only for an app that you downloaded from the release page of `vendurehq/fax`.

## Privacy

Fax has no server. [Privacy](docs/privacy.md) lists the services that Fax sends data to and the files that it keeps on your Mac.

## Documentation

The [docs](docs/README.md) folder has the full documentation:

- [Setup](docs/setup.md): requirements, build from source, Google setup, configuration, setup files, builds with a Google client, Jev.
- [Privacy](docs/privacy.md): the services that Fax sends data to, the files on your Mac, feedback.
- [Updates](docs/updates.md): the update check and the install of an update.
- [Triage and smart filters](docs/triage.md): Jev triage, smart filters and their sync across Macs.
- [Mail](docs/mail.md): labels, filters, search, older threads, mail rendering, the conversation view, attachments, thread actions, selection.
- [Writing](docs/writing.md): the editor, new messages, URL actions for Shortcuts and AppleScript, the From address, reply all and forward, drafts, Undo Send, Send later.
- [Notifications, sounds and the Dock badge](docs/notifications.md): new mail, optional sounds and the count of unread inbox threads.
- [Keys](docs/keys.md): the key tables.
- [Sync and Gmail quota](docs/sync-and-quota.md): the cost of each request and the pace of the sync.
- [Limits](docs/limits.md): what Fax does not do.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md): the build, the tests, the screenshot rule and the editor checks. To report a security problem, see [SECURITY.md](SECURITY.md). [AGENTS.md](AGENTS.md) has the rules for agents: the scenes, the screenshots and the editor checks.

## License

Fax is under the [Apache License 2.0](LICENSE). Copyright Vendure GmbH. [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) lists the licenses of the crates, the fonts and the icons in the app.
