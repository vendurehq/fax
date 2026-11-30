# Releasing Fax

A release is a Git tag `v<version>` and a GitHub Release with three files:

- `Fax-<version>.dmg`: the disk image for the first install.
- `Fax.tar.gz`: the archive for the update check of the app.
- `SHA256SUMS`: the SHA-256 of the two files.

The workflow "Release" (`.github/workflows/release.yml`) makes the release when you push the tag. The app finds the release with its update check (see "Updates" in `README.md`).

A release has no Google client. Each user creates a client and types it on the setup screen of the app (see "Google setup" in `README.md`). The workflow gets no Google secret, and it stops when the binary contains a Google client ID or client secret.

## Make a release

1. Set the new version in `Cargo.toml` (`version = "0.2.0"`), run `cargo build` to update `Cargo.lock`, and merge the change into `main` with a pull request.
2. Tag the merge commit on `main` and push the tag:

   ```sh
   git switch main && git pull
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. The workflow checks that the tag is `v` and the version in `Cargo.toml`. If not, it stops and makes no release.
4. It builds `Fax.app` with `scripts/build-app` and an ad-hoc signature, and checks that the binary has no Google client.
5. It makes `Fax.tar.gz`, the disk image `Fax-<version>.dmg` (volume "Fax", with `Fax.app` and a link to `/Applications`) and `SHA256SUMS`. It creates the GitHub Release with these files and with notes that GitHub makes from the pull requests.
6. Open the release page and check the notes and the three files.

A tag with a pre-release part, such as `v0.2.0-rc.1`, makes a pre-release. Its `Cargo.toml` version must be `0.2.0-rc.1`. The app does not offer a pre-release.

## Rules

- Never move or delete a tag of a published release. Make a new version.
- The version only goes up. The app offers a release only when its version is higher than the running version.
- Never give the workflows a Google secret. In a public repository, each person can download a release, and each signed-in GitHub user can download the artifacts of a run. A build with a Google client is for a private build on your Mac only. See "Builds with a Google client" in `README.md`.
- The project has no Apple Developer ID. A release has an ad-hoc signature, so macOS blocks it at the first start. "Install a release" in `README.md` tells users how to open it.
