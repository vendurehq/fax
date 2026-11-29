# Rules for agents

## Look at the UI before you report

Headless tests do not show pixels. If you change the UI, you must look at it.

1. Render the scenes that your change affects, in dark and in light.
2. Open each image and look at it. Look for overlap, clipped text, wrong colors or contrast, bad alignment, wrong spacing and popups in the wrong place. The colors and sizes must match the Linear tokens in `src/theme.rs`.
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

A scene is a named UI state of the app with fixture data. The app reads no configuration, no keychain and no network in a scene.

| Scene | State |
| --- | --- |
| `inbox` | The inbox with both sections, no thread open |
| `thread` | An HTML mail open |
| `thread-text` | A plain-text thread with three messages open |
| `compose-empty` | A new, empty message |
| `compose-filled` | Chips in To and Cc, a subject, a body with each Markdown format, the signature |
| `compose-chips` | Six chips on four lines in To, one with a long address that truncates, and an invalid address in red |
| `compose-long-top` | A long body at the top of its scroll range. The signature is below the visible part |
| `compose-long-middle` | A long body in the middle of its scroll range. The footer cuts the signature |
| `compose-long` | A long body and the signature, scrolled to the end, between the fixed header and footer |
| `compose-link` | The link field (`⌘K`) open below the body, with a URL typed |
| `compose-markdown` | Markdown typed key by key, with `⌘I`, with `⌘K` and no selection, and with `_italic_` and `__bold__` |
| `compose-suggestions` | `an` typed in To, with the suggestions open |
| `compose-discard` | The prompt to discard the message |
| `reply` | Text in the reply box of an open thread, with the signature below it |
| `reply-no-signature` | The `reply` scene after `⌘⇧S` removed the signature |
| `thread-actions` | An open thread, with the action buttons in its header |
| `row-hover` | The hover actions of one row, with another thread open |
| `star` | A thread starred with `s`: the star in its row and in the header, and the notice with Undo |
| `notice` | A thread archived with `e`. The next thread is open, and the notice shows |
| `labels` | The label picker (`l`) with `i` typed in the filter |
| `trash` | A thread deleted with `#`, then the Trash view with that thread open |
| `spam` | The Spam view with a spam thread open |
| `loading` | The inbox while a sync loads it and no thread has data: loading rows only |
| `loading-rows` | The inbox while a sync loads it: four rows with data, the other rows load |

`cargo run -- --scenes` lists them.

## Add a scene

Add an entry to `SCENES` in `src/ui/scenes.rs`. A scene is a name and a list of steps:

```rust
Scene {
    name: "compose-cc",
    steps: &[Press("c"), Press("cmd-shift-c")],
},
```

The steps are `Open(thread id)`, `Press(key)`, `Type(text)`, `Body(markdown)`, `Scroll(fraction)`, `Hover(thread id)` and `View(label id)`. `Hover` shows the hover actions of a row, because a capture has no pointer. `View` opens the view of a Gmail label id, such as `TRASH`. In a scene, a view shows the fixture threads that have its label. `Loading(n)` shows the open view while a sync loads it, with data for its first `n` rows. `Scroll` moves the body of the composer to a fraction of its scroll range, from `0.` to `1.`. Keys and text go through the real key handling of the app. The fixture data is in `src/demo.rs`. All names and addresses in it are invented and use `example.com`. Never put real mail in it.

The test `plays_each_scene` plays each scene headless. Run `cargo test` after you add a scene.

## Limits of the capture

- The image is the window as macOS shows it, with the mail web view and the traffic lights. A process can capture its own window without the Screen Recording permission.
- An image has 2560 × 1600 pixels on a Retina display. The window has 1280 × 800 points.
- The traffic lights are grey, because a capture never makes its app active. This is not a defect of the app.
- The mouse pointer is never over the window, so an image shows no hover state.
- GPUI does not draw a window outside the displays on its own. The capture draws a frame after each step and while it settles (`draw` in `src/ui/scenes.rs`).
- The dates in the list are relative to today. The text of an older date changes each day.
- Before the first step, a scene waits until the snapshot of the signature is ready, so that the compose scenes show the signature as an image.
- The capture uses `CGWindowListCreateImage`. macOS marks it as deprecated. If a future macOS removes it, the command fails with "macOS gave no image".
- If a scene does not finish in 20 seconds, the app prints the step where it stopped and exits with status 1.
