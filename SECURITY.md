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

Not in scope: Gmail, the Google OAuth service and the TypeSafe API. Report problems with these services to Google or to TypeSafe.

## What Fax stores

- The Google refresh token, the Google client secret and the Jev key: in the macOS keychain.
- The Google client ID: in `~/Library/Application Support/fax/config.json`, mode 0600. A client of a private build is in the binary. Google does not treat the client secret of a desktop app as confidential.
- A setup file (`.faxsetup`), only when the user exports one: the client and the Jev key as plain text, mode 0600, at the place that the user chooses. Fax treats a setup file that it imports as hostile input.
