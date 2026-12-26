# Workarounds

App code that makes up for something a dependency does not do yet. Each entry stays only until the library can do it; when it can, delete the workaround and its entry.

An entry lists what the workaround does, why the feature is needed, where the code lives, and the upstream change that would remove it.

## GPUI Kit Git pin for localized date pickers

- **What:** `gpui-kit` and `gpui-webview` use the same Git revision instead of numbered crates.io releases.
- **Why:** Calendar and Meet use `DatePickerState::date_formatter` to display dates in the selected language. GPUI Kit merged [#5108](https://github.com/longbridge/gpui-kit/pull/5108) after 1.1.0.
- **Where:** the workspace dependencies in [Cargo.toml](../Cargo.toml), the resolved sources in [Cargo.lock](../Cargo.lock), and the `allow-git` exception in [deny.toml](../deny.toml).
- **Remove when:** on the next GPUI Kit update, check that the [published crate](https://crates.io/crates/gpui-kit) includes `DatePickerState::date_formatter`. Once it does, replace `git` and `rev` with `version` for both crates, keep their feature flags, remove the Git exception, and regenerate `Cargo.lock` with Cargo. Run `just check` and change dates in both Calendar and Meet in `just demo` with Brazilian Portuguese selected. Then delete this entry and its [automatic to-do](../AGENTS.md#automatic-to-dos).

## Padding around mention highlights

- **What:** a narrow no-break space (U+202F) goes inside both ends of every mention's highlight. A regular space goes outside a mention when a letter or digit touches it ("up@Jordan") and between two mentions that touch. Every highlight, font, and link range is shifted to match.
- **Why:** GPUI paints a text run's background as a box exactly as wide as its glyphs, with no padding and no corner radius. It also joins touching runs that share a background color, so "@Jordan@Riley" rendered as one block. Mentions have to read as separate names.
- **Where:** `crates/app/src/message.rs`, `MENTION_PAD`, `mention_marks`, `pad_at`, `shift_start`, `shift_end`, called from `Segment::new`.
- **Remove when:** GPUI's `HighlightStyle` (or the text run decoration) supports horizontal padding for backgrounds and stops joining separate runs. Rounded corners need a corner radius on the same background; nothing in the app does that today.

## Bundled color emoji font on Linux

- **What:**
  - The Linux build carries Noto Color Emoji (CBDT bitmaps, from googlefonts/noto-emoji) inside the binary as the family `Working Emoji` and registers it at start-up.
  - Every emoji the app lays out names that family: text is split into runs so each emoji grapheme is a run of its own.
  - The window root also lists the family as a font fallback, which reaches text the app does not lay out itself, such as the composer. On Linux the System interface font is the first installed of GPUI's own choices, named, because GPUI drops a font's fallbacks when it resolves `.SystemUIFont`.
  - `scripts/emoji-font.sh` builds the font from a pinned release. It renames the family and maps `m` to the space glyph. Renaming matters because cosmic-text picks the first face named Noto Color Emoji, which is the system's. The font's license ships next to it and in the AppImage.
- **Why:** cosmic-text ignores the emoji variation selector, so `❤️` draws as the interface font's black heart unless the run names an emoji family. GPUI requires a glyph for `m` in a run's primary family, even when the run contains only emoji. System emoji fonts lack that glyph.
- **Where:** `crates/app/src/emoji_font.rs` and its callers (grep `emoji_font::`); the System font in `theme.rs` (`SYSTEM_SANS`) and `settings.rs` (`show_theme`, which also leaves the bundled family out of the font list); `crates/app/assets/fonts/`, `scripts/emoji-font.sh`, `scripts/package-linux.sh`.
- **Remove when:** cosmic-text honors the emoji variation selector, or GPUI accepts a family without `m` as a run's primary font, so the app can name the system emoji font instead of bundling one. GPUI Fast draws COLRv1 glyphs on Linux and checks the font tables for color, regardless of the PostScript name.

## Relaunching the AppImage after an update

- **What:** on Linux the restart that finishes an update does not use GPUI's `App::restart`. The app starts its own `bash` script, in a process group of its own as GPUI does, which closes every descriptor above 2 it inherited, waits for the old process to exit, and then `exec`s `$APPIMAGE` with the same environment.
- **Why:** the AppImage runtime keeps the old image mounted, with a helper process and the replaced image held open, until every copy of its keepalive pipe closes. That pipe is open in the app without close-on-exec, and GPUI's restart script, then the new app, inherited it, so the old mount stayed until the new app quit, one more for each update in a session. Rust's `pre_exec` or `fcntl` would close it from the app, but both need `unsafe`, which the app keeps to its FFI files.
- **Where:** `crates/app/src/updater/linux.rs`, `RELAUNCH` and `restart`.
- **Remove when:** GPUI's Linux `restart` (`gpui-fast-linux`, `linux/platform.rs`; unchanged in 0.1.24) starts its script with inherited descriptors closed (`close_range` or close-on-exec on all of them). Then `restart` can go back to `cx.set_restart_path` and `cx.restart()`.

## Where the Windows update installer is written

- **What:** at Restart on Windows the app points `tempfile`'s default temporary folder at `%LOCALAPPDATA%\dev.felipefdl.working\updates` (`tempfile::env::override_temp_dir`) before cargo-packager-updater writes and runs the installer, and the next launch removes that folder.
- **Why:** cargo-packager-updater writes the downloaded installer as `%TEMP%\.tmpXXXXXX.exe`, keeps it so it can run it, and never removes it: about 9.4 MB left in `%TEMP%` per update. Its name is random and the process exits right after starting it, so the app could not tell its installer from other programs' files there. In a folder only the updater writes to, the app removes exactly what it wrote.
- **Where:** `crates/app/src/updater/windows.rs` (`run`, `clean`), `gchat_core::updates_dir` in `crates/core/src/paths.rs`.
- **Remove when:** cargo-packager-updater lets the caller choose where the installer goes, or removes it itself (for example by having the installer delete it, or by an `install` that returns its path).

## Upstream limits with no workaround

Problems in a dependency that the app accepts as they are. Nothing in the app makes up for them, so there is no code to delete: each note goes when the library fixes it. Versions checked: gpui-kit 1.1.0, gpui-webview 1.1.0, and gpui-fast 0.1.24.

- **Chat and Mail: temporarily disabling a field clears Undo and Redo** ([longbridge/gpui-kit#5060](https://github.com/longbridge/gpui-kit/issues/5060)). Rewrite locks the composer while the command runs. Mail locks the fields while sending. If either fails, the draft stays intact but edits made before the lock can no longer be undone. A successful rewrite is itself undoable because it replaces the text after unlocking the composer.

- **Windows: GPUI drops an event that arrives while a webview is built.**
  - `gpui_webview::WebView::build` waits for `WebView2` by pumping window messages inside a GPUI update. An event that arrives then is logged as `handling hover status change for window …: RefCell already borrowed` and dropped, so a hover state change can be lost while a webview opens. No other effect seen. Not reported upstream yet.
  - If it turns out to lose more than hover, the earlier workaround (building `WebView2` from a task that does not hold the app) is in the history of `crates/app/src/webview/windows.rs`.
- **macOS: an email could flicker over the thread's subject line during a trackpad scroll.** The frames that tried a scroll layer used a wider clip for one frame ([longbridge/gpui-kit#4057](https://github.com/longbridge/gpui-kit/issues/4057), closed). gpui-webview 0.12.0 and later clip to the surface clip instead ([longbridge/gpui-kit#4176](https://github.com/longbridge/gpui-kit/pull/4176)). Wheel scrolling in a virtual machine stays clipped, but it cannot show a single frame, so the fix is not yet seen on a trackpad. The trackpad check is an automatic to-do in [AGENTS.md](../AGENTS.md).
- **Linux: a window button can keep its hover color** ([longbridge/gpui-kit#3987](https://github.com/longbridge/gpui-kit/issues/3987)); the user-facing note is in [platforms.md](platforms.md). GPUI Fast ignores stale pointer positions on maximized X11 title bars ([#144](https://github.com/longbridge/gpui-fast/pull/144)) and clears hover styles when the pointer leaves the window ([#191](https://github.com/longbridge/gpui-fast/pull/191)). The test machine's Sway draws no window buttons. Drop both notes once the fix is verified on a desktop that draws them.
