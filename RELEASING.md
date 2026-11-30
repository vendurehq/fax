# Releasing Fax

A release is a Git tag `v<version>` and a GitHub Release with `Fax.tar.gz`. The workflow "Release" (`.github/workflows/release.yml`) makes the release when you push the tag. The app finds the release with its update check (see "Updates" in `README.md`).

## Make a release

1. Set the new version in `Cargo.toml` (`version = "0.2.0"`), run `cargo build` to update `Cargo.lock`, and merge the change into `main` with a pull request.
2. Tag the merge commit on `main` and push the tag:

   ```sh
   git switch main && git pull
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. The workflow checks that the tag is `v` and the version in `Cargo.toml`. If not, it stops and makes no release.
4. It builds `Fax.app` with `scripts/build-app`, with the Google client of the repository secrets `FAX_GOOGLE_CLIENT_ID` and `FAX_GOOGLE_CLIENT_SECRET`, makes `Fax.tar.gz` and creates the GitHub Release with notes that GitHub makes from the pull requests.
5. Open the release page and check the notes and the file.

A tag with a pre-release part, such as `v0.2.0-rc.1`, makes a pre-release. Its `Cargo.toml` version must be `0.2.0-rc.1`. The app does not offer a pre-release.

## Rules

- Never move or delete a tag of a published release. Make a new version.
- The version only goes up. The app offers a release only when its version is higher than the running version.
- The Google client in a release goes to each person who downloads it. See "Builds with a Google client" in `README.md`.
