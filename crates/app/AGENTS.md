# crates/app

GPUI desktop app (`working`). One main window plus optional Meet call windows (macOS).

## Architecture

- `Store` is the one entity that holds core state and the lists views render. Views own presentation state and send `Command`s; they do not talk HTTP.
- Each view talks to the core only through its own commands (Calendar: `Calendar*`; Meet view: `CreateMeeting`, `StartMeet`, `CreateChat`, `LoadEvents`; Mail: see `docs/mail.md`) and keeps their answers in its `Store` field.
- Decision logic lives in plain modules with tests (`*_logic.rs`, `mail_lists.rs`, `drafts.rs`, `call_people.rs`, `call_chat.rs`, `calendar_layout.rs`, …); views only apply it. New logic goes there too.
- Every view button (Mentions, Starred, Calendar, Meet, Mail) exists in all four layouts (sidebar row, Chats header button, rail button, IRC buffer row) and dispatches its `Open*` action.
- A feature that is off (Calendar, Meet, Mail) is gone everywhere: `store::shows`, `Features::opens`, `Settings::mcp_servers`, no notifications, no core traffic of its own.
- Widgets come from gpui-kit (`use gpui_kit::*;` is the kit prelude).

## Hard rules

- Colors come from `theme.rs` through `rgb()`; no literal colors elsewhere. The one exception: event, calendar, and label colors are data (`theme::data_color`, `ink_on`).
- Font sizes and corner radii use the `FONT_*` and `RADIUS_*` tokens of `theme.rs` (`rounded_full()` for pills and circles); no literal values elsewhere.
- Every time of day goes through `util::time_text`, `hour_text`, `range_text` (`7:24 AM` / `7:24`, per `clock::is_24_hour`). Only exception: IRC style's zero-padded time column (`message::irc_clock`).
- An overlay the app draws (menu, popover, picker, modal and scrim, event card, pill, Undo bar, bottom-right card) enters through `ui::appear`: a `theme::APPEAR` fade, never scale or slide, so layout, hit boxes, and focus are final at frame one.
- No exit transitions, and no `ui::appear` in lists, rows, hover toolbars, the kit's own widgets, or the scroll path.
- Never name a font family outside `theme.rs`. Fonts are `Settings::font` / `mono_font`; main and Meet window roots set `theme::sans()`, code uses `theme::mono()`. Per-OS System fonts are documented in `theme.rs`.
- Text that can hold emoji (labels, avatars, reactions, previews, `StyledText` runs) goes through `emoji_font::text` / `emoji_font::runs`; window roots set `emoji_font::fallback`.
- Read unread only through `store::shows_unread` / `store::shows_mention`, never `Group::unread`: a muted conversation counts only once it mentions the user.
- Every `cx.observe` / `cx.subscribe` / `cx.observe_global` handle is stored in a struct field; a dropped `Subscription` is a silent no-op.
- Avatars and attachment thumbnails load through `Images` (core fetch, background decode). Never decode bytes on the UI thread or use GPUI's default asset loader for those URLs.
- Every webview (sign-in, viewer, Mail's emails) is made with `webview::build`, never `gpui_webview::WebView::build` directly. Handlers, init scripts, and the first URL go on the builder in its `configure`.
- A call window closes only through `CallView::close`. Never `remove_window` on it except on `Event::Ended`: the others would keep seeing the user in the meeting until Google drops the connection.
- A new control that acts in a meeting gets an `Ask` (`gchat_core::meet::live`, handled in `CallView::on_ask`) and an MCP tool in the same change.
- `root::menus()` is the one menu list: the macOS menu bar, and the top bar's menu button on Linux and Windows. Each `RootView` sets the window's globals (`ViewerHandle`, `MenuHandle`, …), so there is never a second main window.
- `assets/logo.png` and `logo-light.png` are built by `just logo` from `logo/logo.svg`. Edit the SVG, then regenerate.
- Bottom-right cards (`updater::card`, Linux `desktop_entry::card`) stack in one column; a new card joins it. `desktop_entry.rs` tests use their own temp dirs, never the real home or environment.

## Gotchas

- `ui::appear` id: same while the surface is open, new on each opening (GPUI drops animation state once undrawn). Surfaces that reopen without closing add an open counter; content swapped in place keeps its id.
- Opacity does not reach a `deferred` layer from outside: fade it inside itself.
- A font family no longer installed reads as System, because GPUI panics laying out a missing family. Only `Settings::same_look` (appearance, theme, font) restyles windows; settings are written off the UI thread.
- A custom `Section` is its id (`PartialEq` / `Hash` ignore the name), because a conversation's `Placement::Custom` can carry an old name.
- Message text is a window text-selection participant (`selectable.rs`) wrapping the drawn `StyledText` / `InteractiveText`, because the kit's `SelectableText` cannot carry links or the app's font runs.
- The thread pop-up is drawn by the window root, outside the conversation's element, so `ConversationView::keyed` puts the composers' keys on it.
- The message list's scroll handler reads nothing from its event: GPUI calls it while holding the list's state. Defer `ConversationView::check_scroll`, which reads where the list landed.
- Never `ListState::is_scrolled_to_end`: it answers `None` while rows above the drawn ones have no height. `MessageList::at_end` reads the scroll position and last row bounds.
- The list measures a row once, so read receipts sit absolutely placed in `READER_INSET` and nothing between them and the list may clip (`overflow_hidden`).
- Composer formatting applies range edits (`set_selected_range`, then `replace`), never `set_value` / `replace_all`, so chips stay and undo keeps history.
- Shift+8 arrives as the key `*` with shift folded in, so that binding is `secondary-*`.
- Editing a message is no draft: nothing goes into `drafts.rs` while editing.
- The title menu reuses the row menu's builders, never copies. `Store::write_info` queues asks; each `LoadInfo` or write gets exactly one `Event::Info`.
- Mail's one-letter keys (`c u e r a`), Delete, and Shift+arrows are the view's own key handler: a Mail-context binding would also fire inside its text fields.
- Mail-context arrow bindings beat panel key handlers, so popovers over Mail are driven through `MailView::select_step`.
- Webviews are native views over GPUI's: `RootView::covers_panel` hides them while any overlay is open (`MailView::set_covered` in `mail_body.rs`). A new popover over Mail must count there.
- Give every replaced call `RenderImage` back via `cx.drop_image`, or GPUI keeps every picture. Downscale big pictures off-thread (`fitted`) first: GPUI skips pixels and Retina screens read jagged.
- Drive the `VoiceProcessingIO` unit directly (`call_audio.rs`): `AVAudioEngine`'s voice processing refuses a chosen device.
- macOS menu commands are bound app-wide (`root::bind_menu_commands` via `on_main` in `main.rs`) so they answer with focus outside the main window's root view.
- Some arrive mid-update of the main window, where `WindowHandle::update` fails as for a closed window: `on_main` defers, and "closed" is `Main::open` (emptied by `App::on_window_closed`), never a failed update.
- The window root is the kit's `Root` (`gpui_kit::open_window` wraps the view), so the handle never downcasts to `RootView`: run commands through `MainWindow::update`.
- Sign-in reads the session from the platform cookie store (`session/`), never wry's `cookies`, which spins the platform event loop inside a GPUI update.
- macOS notifications and the Dock badge need the `.app` bundle (`just run`); a bare `cargo run -p working` has none. Windows toasts show only with the installer's Start Menu shortcut carrying the AppUserModelID.

## Deeper references

- Touching conversation lists, the sidebar, IRC layout, unread filter, or sections? Read `docs/lists.md`.
- Touching the conversation view (threads, selectable message text, title menu, receipts, New line, mark unread, pill, drafts, formatting)? Read `docs/conversation.md`.
- Touching Mail (writes, lists, email webview, notifications, labels)? Read `docs/mail.md`.
- Touching a Meet call window (pictures, camera, guests, chat, roster, keys, audio, screen share)? Read `docs/calls.md`.
- Touching Calendar, event reminders, the Meet view, or Features? Read `docs/views.md`.
- Touching Settings, Agents (MCP switches, Change and Choose dialogs)? Read `docs/mcp-settings.md`.
- Touching Rewrite? Read `docs/rewrite.md` and `../../docs/rewrite-tools.md`.
