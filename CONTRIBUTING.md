# Contributing to Fax

## Build and test

You need macOS 13 or later, Rust stable (`rustup`) and the Xcode Command Line Tools.

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

CI runs these three commands on each pull request and each push to `main`, as three parallel jobs `test`, `clippy` and `release-build` (`.github/workflows/ci.yml`). The job `release-build` only builds. It is not the workflow "Release", which runs for a tag `v*`. Each job caches the cargo registry and the compiled dependencies. Only a push to `main` saves the cache. A pull request only restores it. The tests include headless UI tests of the inbox, the keyboard and the composer. A test build never reads or writes your configuration, your keychain or your cache files.

`cargo run -- --demo inbox` starts the app with invented fixture data and no network. `cargo run -- --scenes` lists the scenes.

## Look at the UI

Headless tests do not show pixels. When you change the UI:

1. Render the scenes that your change affects, in dark and in light:

   ```sh
   scripts/screenshot <scene>... --both
   ```

2. Open each image and look for overlap, clipped text, wrong colors or contrast, bad alignment and wrong spacing.
3. Fix the defects and render again.
4. When your change adds a UI state, add a scene for it in `src/ui/scenes.rs`.
5. In the pull request, name the images that you looked at. Do not commit images. Git ignores `screenshots/`.

`AGENTS.md` lists the scenes, their steps and the limits of a capture. A capture opens no visible window and does not take the focus. CI does not run the captures.

## Editor checks

The composer body and the reply box are one web view with `src/editor.js` and `src/editor.css`. `cargo test` does not test this script. After each change to the editor or to what a message sends, run:

```sh
scripts/check-editor
```

It runs each scene whose name starts with `check-` in the real web view and exits with status 1 when a check fails.

## Fixtures

The fixture data is in `src/demo.rs`. Use invented names and addresses on `example.com`, `example.org` or `example.net`. Never put real mail, a real name, a real address or a real signature in code, tests or fixtures. Tests use invented keys and client IDs.

## Releases

`RELEASING.md` has the steps for a release, the release key and the first test of an update.

## Commits

- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `test:`, `docs:`, `build:`, `ci:`, `chore:`.
- One logical change in each commit. Each commit builds and passes the tests.
- Write code comments and commit messages in short, plain sentences.
- Do not run `cargo fmt` on files that your change does not touch.

## Security

Mail is hostile input. HTML from mail and from the pasteboard never runs script, and the mail web view has JavaScript off. Report a security problem as `SECURITY.md` says, not in a public issue.

## License

By contributing, you agree that your contribution is under the Apache License 2.0 (`LICENSE`).
