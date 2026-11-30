# Releasing Fax

A release is a Git tag `v<version>` and a GitHub Release with four files:

- `Fax-<version>.dmg`: the disk image for the first install.
- `Fax.tar.gz`: the app for the update in the app.
- `Fax.tar.gz.sig`: the signature of `Fax.tar.gz` with the release key.
- `SHA256SUMS`: the SHA-256 of `Fax.tar.gz` and of the disk image.

The workflow "Release" (`.github/workflows/release.yml`) makes the release when you push the tag. The app finds the release with its update check, verifies the signature with the public key in the app, and installs it after the user clicks Install. See "Updates" in `README.md`.

A release has no Google client. Each user creates a client and types it on the setup screen of the app (see "Google setup" in `README.md`). The workflow gets no Google secret, and it stops when the binary contains a Google client ID or client secret.

The project has no Apple Developer ID. A release has an ad-hoc signature. So macOS blocks it at the first start ("Install a release" in `README.md` tells users how to open it), and macOS asks again for the keychain items of Fax after each update.

## Set up the release key once

The release key is an Ed25519 key pair. The private key signs each release. The public key goes into each build. An app installs only an archive that the private key signed for that version.

1. On your Mac, in the repository, make the key pair in a folder outside the repository:

   ```sh
   cargo run --example update-key -- new ~/fax-release-key.txt
   ```

   The command writes the private key to the new file `~/fax-release-key.txt` (mode 0600) and prints only the public key: 64 hex characters.
2. Copy the private key into a password manager, for example as a secure note. This is your backup. Without it you cannot sign an update that existing apps accept.
3. In GitHub, open the repository, **Settings › Environments › New environment**, and make the environment `release`.
   - **Deployment branches and tags**: choose "Selected branches and tags" and add a rule of type **Tag** with the pattern `v*`. Then only a tag `v…` can run a job in this environment.
   - **Required reviewers**: add yourself and turn on "Prevent self-review" if a second person releases. Then each release waits until a reviewer approves it, and only then does the job get the key.
   - The repository is public, so these settings work on each GitHub plan. In a private repository, GitHub Free has no required reviewers, no deployment branch and tag rules and no environment secrets ([Deployments and environments](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments)).
4. In the environment `release`, under **Environment secrets**, add `FAX_UPDATE_PRIVATE_KEY` with the content of `~/fax-release-key.txt`. Do not make it a repository secret: "Any user with write access to your repository has read access to all secrets configured in your repository" ([Secure use reference](https://docs.github.com/en/actions/reference/security/secure-use)). An environment secret goes only to jobs of that environment, after its rules and reviewers.
5. In **Settings › Secrets and variables › Actions › Variables**, add the repository variable `FAX_UPDATE_PUBLIC_KEY` with the 64 hex characters. It is public, so a variable is correct.
6. Delete `~/fax-release-key.txt` with `rm -P ~/fax-release-key.txt`. The key is now in the password manager and in the environment secret only.

Never put the private key in the repository, in an issue, in a chat, in a log or in a build. The workflow passes it only to the step "Sign", and the tool never prints it.

## Make a release

1. Set the new version in `Cargo.toml` (`version = "0.2.0"`), run `cargo build` to update `Cargo.lock`, and merge the change into `main` with a pull request.
2. Tag the merge commit on `main` and push the tag:

   ```sh
   git switch main && git pull
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. Approve the job of the environment `release` in the Actions tab, if it has a reviewer.
4. The workflow:
   - stops when the tag is not `v` and the version in `Cargo.toml`, or when `FAX_UPDATE_PUBLIC_KEY` is not set;
   - builds `Fax.app` with `scripts/build-app`, the public key and an ad-hoc signature, and without a Google client;
   - stops when the binary contains a Google client ID (`.apps.googleusercontent.com`) or client secret (`GOCSPX-`);
   - makes `Fax.tar.gz` and signs it;
   - reads the archive back with the code of the app: the signature, the extract, the version and the bundle id in `Info.plist`, and then `codesign --verify --strict --deep` on the result. An archive that the app would refuse stops the release here, not on the Mac of a user. A link or a special file in the bundle stops it with "The archive has a link or a special file";
   - makes the disk image `Fax-<version>.dmg` (volume "Fax", with `Fax.app` and a link to `/Applications`) with `hdiutil`, and checks it with `hdiutil verify`;
   - makes `SHA256SUMS`;
   - creates the GitHub Release with notes that GitHub makes from the pull requests, and the four files.
5. Open the release page and check the notes and the four files.

A tag with a pre-release part, such as `v0.2.0-rc.1`, makes a pre-release. Its `Cargo.toml` version must be `0.2.0-rc.1`. The app does not offer a pre-release.

## Rules

- Never move or delete a tag of a published release. Make a new version.
- The version only goes up. The app installs a release only when its version is higher than the running version. The signature covers the version, so an old archive cannot come back under a new number.
- Never give the workflows a Google secret. Each person can download a release, and each signed-in GitHub user can download the artifacts of a run. A build with a Google client is for a private build on your Mac only. See "Builds with a Google client" in `README.md`.

## Rotate the key

Each app has one public key, the key of its build. A new key works only in apps that have it. So a rotation needs one release that the old key signs and that carries the new public key:

1. Make a new key pair as in "Set up the release key once", step 1. Keep the old private key until step 4.
2. Set the variable `FAX_UPDATE_PUBLIC_KEY` to the new public key. Keep the old private key in `FAX_UPDATE_PRIVATE_KEY`.
3. Release a version. The old key signs it, so the apps in use install it, and it contains the new public key.
4. Put the new private key into `FAX_UPDATE_PRIVATE_KEY`, and delete the old private key from the password manager.
5. Release the next version. The new key signs it.

The update check reads only the latest release. A user who did not install the release of step 3 before step 5 sees the release of step 5, and the install fails with "The signature of the update is not valid". That user downloads the new version from the release page and installs it by hand once.

## A lost or stolen key

This design has no revocation. An app trusts the key of its build until the user installs a build with another key.

- **Lost key** (no backup): you cannot sign an update that the apps in use accept. Make a new key pair, set the secret and the variable, and release. Each user must download that release from the release page and install it by hand. Say so in the release notes.
- **Stolen key**: a person with the key can sign an archive. To get it onto a Mac, they must also publish it as a release of `vendurehq/fax`, because the app downloads only from `https://github.com/vendurehq/fax/releases/download/`, or break TLS. Do this at once: delete the secret `FAX_UPDATE_PRIVATE_KEY`, check the releases and the people with write access to the repository, make a new key pair, set the secret and the variable, and release. Each user must download that release and install it by hand, because an update that the stolen key signs looks valid to the old apps. Tell the users in the release notes.

## The first real test with two versions

The tests cover the parts: the signature, the archive reader, the swap and the restore, in temporary folders. They cannot do a real update from end to end. Do this once. The repository must be public, because a private repository gives the app no release:

1. Do "Set up the release key once".
2. Release `v0.2.0` (the first version with the install).
3. Download `Fax-0.2.0.dmg` from the release page in Safari. Check it against `SHA256SUMS` with `shasum -a 256`. Open it, and drag `Fax.app` to the `Applications` link. Open Fax. macOS blocks an app with an ad-hoc signature: open **System Settings › Privacy & Security** and click **Open Anyway**. Expected: the setup screen, because a release has no Google client. Type your client ID and client secret, and sign in.
4. In Fax, press `⌘,`. Expected: "Version 0.2.0".
5. Release `v0.2.1`.
6. In Fax, press `⌘⇧U`. Expected: the notice "Fax 0.2.1 is available" with Release notes and Install.
7. Press `c` and type a word. Click **Install**. Expected: "Installing Fax 0.2.1…", then "Fax 0.2.1 is installed" with Restart.
8. Click **Restart**. Expected: the status line says "Send or close the message first, then restart". Close the message, and discard it.
9. Click **Restart**. Expected: Fax quits and opens again in a few seconds. `⌘,` shows "Version 0.2.1". macOS shows no Gatekeeper prompt.
10. In Terminal: `xattr -l /Applications/Fax.app` shows no `com.apple.quarantine`, and `codesign --verify --strict --deep /Applications/Fax.app` passes. `ls -a /Applications | grep fax-update` shows nothing.
11. **Keychain check.** Expected: after the restart, macOS asks for access to the keychain items of Fax (the Google token, and the Jev key if you added one), because a build with an ad-hoc signature is a new program for the keychain. Click **Always Allow**. Fax then works as before, without a new sign-in. If macOS does not ask, or if Fax asks you to sign in again, correct "Keychain" in "Updates" of `README.md`.
12. **Read-only place.** Copy `Fax.app` to `~/Downloads` with Finder, run `xattr -w com.apple.quarantine "0081;00000000;Safari;" ~/Downloads/Fax.app`, and open it from there. If macOS runs it from a translocated copy, the notice of a newer release says "Fax runs from a read-only place. Move it to Applications" and offers only Release notes.
13. **Bad signature.** Optional, before the repository has users: make a full release `v0.2.2` by hand, without the workflow, with a changed `Fax.tar.gz` and the `.sig` of `v0.2.1`. Install must fail with "The signature of the update is not valid", and `/Applications/Fax.app` must stay 0.2.1. Then delete that release and its tag, and do not use 0.2.2 again.
