# Rules for agents

## Look at the UI before you report

Headless tests do not show pixels. If you change the UI, you must look at it.

1. Render the scenes that your change affects, in dark and in light.
2. Open each image and look at it. Look for overlap, clipped text, wrong colors or contrast, bad alignment, wrong spacing and popups in the wrong place. The colors and sizes must match the Vendure design tokens in `src/theme.rs` (`vendurehq/design`, branch `v3`, commit `6ee6cf25ea848d14ac59db84b06d5eef6b8c451b`).
3. Fix what is wrong. Then render again.
4. If your change adds a UI state, add a scene for it, or change a scene.
5. In your report, name each image that you looked at.

## Command

```sh
scripts/screenshot <scene>... [--light | --both] [--out <dir>]
scripts/screenshot all --both
```

The script builds the app, starts it once for each image and writes `<dir>/<scene>-<dark|light>.png`. The default directory is `screenshots/`. Git ignores it. Do not commit images. The exit status is 1 if an image is missing.

A capture runs in the background. Its window is outside all displays, it does not take the focus, and it has no Dock icon. So you can render while the developer works. The command must run outside the agent sandbox, because the sandbox blocks the window server.

To see a scene without a capture, start the app yourself and close it when you are done:

```sh
cargo run -- --demo <scene> [--light]
```

## Scenes

A scene is a named UI state of the app with fixture data. The app reads no configuration, no keychain and no network in a scene. `cargo run -- --scenes` prints the name and the description of each scene.

The fixture data is in `src/demo.rs`. All names and addresses in it are invented and use `example.com`. Never put real mail in it.

## Add a scene

Add the scene to the file of its feature below `src/ui/scenes/`, with a description that says what the scene shows or checks. A new feature gets a new file, a `mod` line and a line in `FEATURES` in `src/ui/scenes.rs`. Keep these two lists sorted. A step that only one feature uses is a type in the file of that feature that implements `Act`. Do not add it to `Step`. Then two pull requests touch the same lines only when they add neighbor features.

The test `plays_each_scene` plays each scene headless. Run `cargo test` after you add a scene.

## Add a feature to the app

- Put the code, the state and the tests of a feature in its file below `src/ui/`. The state is one field of `Fax`. Shared test helpers are in `src/ui/test_support.rs`. `src/ui/tests.rs` is only for sync, list, store and session.
- A new dialog needs three lines in `src/ui.rs`: in `Fax::dialog_open` (the web views hide and `⌘K` does not open), in `escape` (the order is the priority) and in `render` (the last child is on top). Dialogs can show together, for example the setup file dialog over a label dialog, so there is no single overlay field.
- A new setting is a row on the settings page (`src/ui/settings.rs`), not a dialog. Write a render function in the file of the feature that returns `settings::row(icon, title).help(…).control(…).render(p)`, and add one line to a `section` in `render_settings`. Add or change a scene that opens the page with `⌘,`. The `End` step of `src/ui/scenes/settings.rs` scrolls the page to its end.

## Check the editor

The composer body and the reply box are one editor: a web view with `contenteditable`, the script `src/editor.js` and the style `src/editor.css`. The check scenes (`check-…`) test this script in the real web view. Run them after each change to the editor:

```sh
scripts/check-editor [<scene>...]
```

The script prints `ok` or `FAIL` for each scene, and exits with status 1 if a check fails. It must run outside the agent sandbox. `scripts/screenshot` also exits with status 1 when a check of a scene fails.

A capture copies and pastes through a private pasteboard (`src/capture_pasteboard.rs`), never through the general pasteboard of the developer. A check that reads the pasteboard also makes sure that the general pasteboard did not change. A capture has no menu bar, so the `Native` step does what the Edit menu (`src/menu.rs`) does with `⌘A`, `⌘C`, `⌘X` and `⌘V`: it sends `selectAll:`, `copy:`, `cut:` or `paste:` along the responder chain from the first responder of the window. The `check-edit-keys` scenes use this. `check-paste` calls the paste function of the script directly.

## Limits of the capture

- The image is the window as macOS shows it, with the mail web view and the traffic lights. An image has 2560 × 1600 pixels on a Retina display. The window has 1280 × 800 points.
- The traffic lights are grey, because a capture never makes its app active. This is not a defect of the app.
- A capture can show a hover state when the real pointer is over the position of the hidden window. Use the `Hover` step for the hover state of a row.
- The dates in the list are relative to today. The text of an older date changes each day. Compare images from the same day only.
- A capture must never take the focus of the system. If it does, it gets the keys that the developer types. `src/focus_guard.rs` has the four barriers. If a capture prints `fax: capture took the focus at step <n>` (0 is before the first step), stop and find the cause. `scripts/screenshot` and `scripts/check-editor` stop at once and do not start the next scene.
- Code that opens a file or a URL, or starts another app, must do nothing in a capture (`focus_guard::in_capture`). Another app takes the focus, and the check of the focus cannot see that.
- The headless tests have no web view. There, the editor is a GPUI text area, so `cargo test` does not test `editor.js`. Only the check scenes test it.
- The capture uses `CGWindowListCreateImage`. macOS marks it as deprecated. If a future macOS removes it, the command fails with "macOS gave no image".
- The code comments explain how a capture draws and paints: `draw` and `capture` in `src/ui/scenes.rs`, `keep_painting` and `focus` in `src/editor.rs`.

## Builds and CI

- `scripts/build-app` builds and signs `dist/Fax.app`. `docs/setup.md` lists its variables. Do not run the bundle in an agent session: it opens a visible window. Check it with `codesign --verify`, `plutil -lint` and a listing.
- A build can carry a Google client from `FAX_GOOGLE_CLIENT_ID` and `FAX_GOOGLE_CLIENT_SECRET` at compile time (`option_env!` in `src/config.rs`). Never print these values, and never put a Jev key into a build.
- `.github/workflows/ci.yml` runs `cargo test`, `cargo clippy --all-targets -- -D warnings` and a release build as three parallel jobs (`test`, `clippy` and `release-build`), on each pull request and each push to `main`. Each job has a cache of the cargo registry and the compiled dependencies (`Swatinem/rust-cache`). Only a push to `main` saves it. Pin each action by its commit SHA.
