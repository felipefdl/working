# Working

Native desktop app for the signed-in Google account's Chat, Gmail, Calendar, and Meet on macOS, Linux, and Windows. The GPUI app is `crates/app` (crate `working`); the Tokio engine is `crates/core` (crate `gchat-core`).

## Quality bar

- Gate: `just check`. Contract: [docs/rust-quality.md](docs/rust-quality.md). Machine config: `rustfmt.toml`, `clippy.toml`, `deny.toml`, `.cargo/config.toml`, root `[workspace.lints]`.
- Edition 2024, MSRV 1.100.1. Do not weaken workspace lints or deny gates to land a change.
- Mid-change: `just task <package>` or `just t '<nextest filter>'`. Completion claims still require `just check`.
- The gate builds for the host only: a change to per-OS code also needs clippy and tests on that OS (on Windows, the cargo commands behind `just task`). CI (`.github/workflows/ci.yml`) covers the other OSes on push and pull request.

## Conventions

- The UI talks to the core only through `Command` / `Event` on `gchat_core::Core`. HTTP, protobuf, cookies, and the WebChannel stream stay in `gchat-core`.
- Session, settings, drafts, and the disk cache live under `gchat_core::config_dir()` and `cache_dir()`, reached only through `crates/core/src/paths.rs`. They are machine-local: never commit, print, or paste cookie or token values.
- Live runs that were not asked to write to the account use `WORKING_READONLY=1` (`just run-readonly`, `just probe`). Send, read marks, reactions, typing, presence, and DND writes mutate the signed-in Google account.
- `WORKING_DEMO=1` (`just demo`) swaps the engine for `crates/core/src/demo`: a made-up workspace in memory that answers every `Command`. No sign-in, network, or disk cache; settings live under the temp dir. Use it to check UI features without an account.
- A new `Command` needs a demo answer too.
- Hard rule: an agent can do through MCP whatever a person can do in the UI. A change that adds or changes an action on the account (a `Command`, or a button, menu entry, or setting acting on Chat, Mail, Calendar, or Meet) adds or changes its tool in `crates/core/src/mcp/` in the same change.
- The MCP tool is backed by the same engine code as the UI, so both do the same thing on the wire.
- MCP writes stay behind the group's own write switch in `McpConfig` and `WORKING_READONLY=1`. An action that cannot be a tool is named in [crates/core/AGENTS.md](crates/core/AGENTS.md) with the reason.
- Hard rule: tests, examples, fixtures, docs, comments, tool descriptions, and commit messages use made-up people (`Jordan Park`, `Riley Brooks`, `jpark@example.com`). Never a name, email, space, file, or message from a screenshot, the signed-in account, or the developer's own life, not even a first name.
- `WORKING_TRACE=1` prints stream array types (and Meet screen-share shapes, and where a call's people are). Never message text, names, cookie values, or token values.
- The product is unshipped: replace a surface in place rather than keeping a compatibility path.
- When a dependency (GPUI, gpui-kit, wry, ...) lacks something, do not work around it in app code. Stop and ask the developer whether to open an issue or a PR on that library.
- A workaround lands only when the feature is really needed, with an entry in [docs/workarounds.md](docs/workarounds.md) (what, why, the code location, and the upstream change that would remove it), so it can be dropped once the library catches up.
- New crates add a child `AGENTS.md` in the same change, with only local obligations. Protocol, cache, and MCP: [crates/core/AGENTS.md](crates/core/AGENTS.md). A Meet call's media: [crates/meet/AGENTS.md](crates/meet/AGENTS.md). GPUI, Meet, and theming: [crates/app/AGENTS.md](crates/app/AGENTS.md). The public site (Bun, outside the Cargo workspace and `just check`): [website/AGENTS.md](website/AGENTS.md).
- `scripts/bundle.sh` signs `Working.app` with the Apple Development identity when the keychain has one. macOS ties camera and microphone grants to that signature; an ad-hoc signature changes every rebuild and drops them.

## Platforms

- Per-OS code sits behind a seam: a module whose `mod.rs` holds the shared signatures and passes each call to `macos.rs`, `linux.rs`, or `windows.rs`, so callers never name an OS. A new OS difference goes into a seam, `keys.rs`, `chrome.rs` (window chrome), or `paths.rs`, never as scattered `#[cfg(target_os)]` in views.
- `keys.rs`: `secondary-` is Cmd on macOS, Ctrl elsewhere; `keys::text` prints a binding the way the OS writes it.
- macOS only: `Working.app`, the call window (`call.rs`, with `call_audio.rs`, `call_camera.rs`, and `screen.rs`), the Permissions settings, named notification sounds, Dock reopen and the Hide / Window menus.
- A call is `gchat-meet`, built for macOS alone: on Linux and Windows `call::open` (a module in `main.rs` there) hands every meeting to the default browser, and Settings hides the Built-in Google Meet switch.
- Linux runs GPUI in X11 mode with WebKitGTK through wry. Emoji are drawn with a bundled Noto Color Emoji (`emoji_font.rs`, [docs/workarounds.md](docs/workarounds.md)) because cosmic-text ignores the emoji variation selector and GPUI loads a named family only when it has a glyph for `m`, which system emoji fonts lack.
- Linux AppImage desktop integration is opt-in, as the AppImage specification asks (`desktop_entry.rs`): never ask or write outside an AppImage, under the specification's opt-outs, or over an entry the app did not write.
- Windows uses WebView2 through wry; `webview/windows.rs` gives it the app's data folder and matches the `http://<name>.localhost/` addresses WebView2 serves custom protocols at.

## Release

- `just release <version>` does the whole release. A version with a `-` (`0.0.7-rc1`) makes a draft prerelease to test by hand.
- A stable release needs its `CHANGELOG.md` section first, or `just release` refuses: `## <version> - <YYYY-MM-DD>`, then one `- ` line per change (an optional `**Title.**` lead, then plain text, no other Markdown), written for the people who use the app, not from the commits. The app bakes the file in for What's New (`crates/app/src/changelog.rs`).
- Commit subjects become the release notes: keep them conventional (`feat(app): …`, `fix(core): …`); `!` after the type lists the commit under Breaking changes.
- Self-update lives in `crates/app/src/updater/`, only in builds made with `WORKING_UPDATES=1`. Its minisign public key must match `PACKAGER_SIGN_PRIVATE_KEY`.
- Touching packaging, `publish.yml`, or the updater? Read [docs/release.md](docs/release.md).

## Automatic to-dos

Work that waits on a trigger. When a change you are making meets an item's trigger, do the item in that change without being asked, then delete the item. An item is a trigger and what to do.

- **Trigger: a trackpad check on a Mac.** Scroll a long HTML email in Mail with a trackpad for a few seconds. If it never flickers over the thread's subject line, delete this item and its note in [docs/workarounds.md](docs/workarounds.md) (which has the history); if it still does, tell the developer, who decides whether to reopen longbridge/gpui-kit#4057.
- **Trigger: updating GPUI Kit to a release that includes `DatePickerState::date_formatter` ([#5108](https://github.com/longbridge/gpui-kit/pull/5108)).** Move `gpui-kit` and `gpui-webview` back to crates.io together, remove the source exception in `deny.toml`, and check the Calendar and Meet pickers in `just demo`.

## Commands

```bash
just check            # quality gate
just login            # optional Chrome sign-in; writes ~/.config/working/cookies.json (macOS, Linux)
just run              # release build: Working.app on macOS, the bare binary on Linux
just run-readonly     # same binary, WORKING_READONLY=1
just demo             # same binary, WORKING_DEMO=1: made-up workspace, no sign-in
just probe            # read-only core smoke: counts and event types, never message text
just logo             # macOS: top-bar PNGs, README icon, and working.ico from logo/ (resvg, Xcode, ImageMagick)
./scripts/package-linux.sh                       # AppImage into target/dist
pwsh scripts/package-windows.ps1                 # Windows: installer into target\dist; run the app with cargo run
```
