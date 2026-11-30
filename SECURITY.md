# Security policy

## Report a problem

Do not report a security problem in a public issue.

Send the report to **SECURITY-CONTACT-PLACEHOLDER**, or use "Report a vulnerability" on the Security tab of the repository (GitHub private vulnerability reporting). Include:

- The version or the commit of Fax.
- The steps to reproduce the problem.
- What an attacker can do with it.

We reply in 5 working days. Please give us 90 days to release a fix before you publish the problem.

## Scope

- The app in this repository: the handling of mail content, the editor, the OAuth flow, the storage of the tokens and the keys, the setup file, and the files that Fax writes.
- The build script and the workflows in this repository.
- The update: the check, the download, the signature check, the archive reader and the replacement of the app (`src/update.rs`, `src/update/`).

Not in scope: Gmail, the Google OAuth service and the TypeSafe API. Report problems with these services to Google or to TypeSafe.

## What Fax stores

- The Google refresh token, the Google client secret and the Jev key: in the macOS keychain.
- The Google client ID: in `~/Library/Application Support/fax/config.json`, mode 0600. A client of a private build is in the binary. A release of GitHub has no Google client, and its workflow stops when the binary contains one. Google does not treat the client secret of a desktop app as confidential.
- A setup file (`.faxsetup`), only when the user exports one: the client and the Jev key as plain text, mode 0600, at the place that the user chooses. Fax treats a setup file that it imports as hostile input.

## Updates and the release key

Fax installs an update only when an Ed25519 signature of the release key covers the version and the SHA-256 of the archive. The public key is in the build. The private key is the secret `FAX_UPDATE_PRIVATE_KEY` of the GitHub environment `release`, which only jobs for tags `v*` can use. It is not a repository secret, because each person with write access to the repository can read the repository secrets in a workflow run that they start. A person who can approve the job of the environment `release`, or who has the private key, can sign an update that each Fax installs after a click. `RELEASING.md` says what to do when the key is lost or stolen. There is no revocation.

The project has no Apple Developer ID, so releases have an ad-hoc signature, and macOS does not check who made an update. The release signature is the only check. `codesign --verify --strict --deep` checks only that the new bundle is intact. Fax writes the update itself, so it has no quarantine attribute, and Fax never removes that attribute from a file. For macOS, each ad-hoc build is a new program, so after each update macOS can ask again for access to each keychain item of Fax: the Google refresh token, the Google client secret and the Jev key.
