# Mail view (Gmail)

## Files

| File | Holds |
|---|---|
| `mail.rs` | toolbar, list, reading pane, keys |
| `mail_logic.rs` | names, sizes, the split, selection steps, reply recipients, selection after archive, new email addresses |
| `mail_write.rs`, `mail_compose.rs` | reply box, new email form, writes |
| `mail_lists.rs` | per-mailbox list state |
| `mail_selection.rs` | the list's selection, one thread or several |
| `mail_body.rs` | per-email webview; `impl MailView` with `set_covered`, `apply_cover` |
| `mail_page.rs` | the HTML page served to the webview |
| `mail_colors.rs` | colors an email set for white, remapped on a dark page |
| `mail_labels.rs` | label browser |
| `mail_folders.rs` | More, built-in folders, and the controls, popovers and keyboard navigation shared with Labels |

## Commands and state

- Talks to the core only through `LoadMail`, `OpenMail`, `StopMail`, and the writes `MarkMail`, `ArchiveMail`, `TrashMail`, `RestoreMail`, `ReplyMail`, `ComposeMail`. Answers live in `Store::mail`.
- The core applies a write to the lists and the open thread at once and answers `MailWritten`, so the view keeps no write state except reply drafts and one unsent new email.
- The store matches each `MailWritten` to the oldest write sent (the core runs them one at a time, in order) as `MailSent::Reply` or `MailSent::Compose`.

## Layout and keys

- Reading pane sits beside the list when `root::panel_width` leaves room (`mail_logic::splits`), else in its place. New email uses that same place.
- Keys bound in `keys.rs` under the "Mail" context: arrows, Enter, Escape, Select all (`secondary-a`, only while the view itself has the keyboard).
- Several threads: Shift-click or Shift+arrows select a range from the anchor, Cmd/Ctrl-click adds or removes one, Select all takes every listed thread. Picking several closes the open thread. A bar under the list counts them and acts on them all; Escape, a plain arrow, or a plain click goes back to one.
- Search field is the window top bar's while Mail is on screen (`MailView::search_field`, drawn by `RootView::search_bar` under a "Mail" key context so `keys::MAIL_LABELS` works from it; Find… focuses it).
  - Its "Input" context keeps those keys while it has the keyboard.
  - Its Escape reaches `RootView::on_escape`, which asks `MailView::dismiss`.
- Every other view shows chat search there; each field keeps its own text. Escape in Mail leaves chat search's text and scope alone.
- The toolbar shows New email, the Inbox / Starred / Sent / All mail switcher, More and Labels. Picking a mailbox, folder, label or search closes the open thread.
- Audio plays in the email. Other files open through `viewer::open_attachment`. Both read the attachment through the core.
- The signed-in user's address reads "You" in the list (`mail_logic::senders_line`) and as their name in a card.
- A Gmail follow-up nudge is not an email: the core leaves its placeholder out of the thread's senders, count, and reading pane.

## Feature on / off

- On: `Store::start_mail` asks for the inbox once the connection is up; the core then watches it for the unread count and new mail.
- Off: `Store::stop_mail` sends `StopMail`, clears `Store::mail`, leaves the view; answers still on the way are dropped.
- The button carries the unread inbox count in every layout and dispatches `OpenMail` (`Cmd+4`).

## Writes

- A thread's emails reaching the screen with the window in front mark it read (`Event::MailMessages` in `Store::apply`), as an opened conversation does.
- `mail_logic::offers` sets which actions appear on the selected row and in the reader and which keys work. Drafts and Scheduled are for reading unsent mail, not editing or sending it.

| Action | Where | Effect |
|---|---|---|
| Mark as unread (`u`) | reading pane head, selected row, selection bar, except in Drafts and Scheduled | back to the list |
| Archive (Inbox only) | reading pane head, selected row, selection bar | closes the pane, selects the next thread (`mail_logic::after_removal`) without opening it (opening marks read; Enter opens); Undo bar over the list for 8 s or until the next action, restoring all of them |
| Move to Trash | reading pane head, selection bar, Delete or Backspace, except in Trash, Spam, Drafts and Scheduled | the open thread alone: opens the next (previous at the end), which marks it read, and the pane closes only when the list is empty; threads selected in the list: selects the next without opening it. A held key acts once |
| Move to inbox | reading pane head and selection bar in Trash | returns the thread to the inbox and opens the next thread as Move to Trash does, without Undo |
| Not spam | reading pane head and selection bar in Spam | removes the Spam label, returns the thread to the inbox and opens the next thread as Move to Trash does, without Undo |
| Escape | pane | leaves one of several selected threads, or closes the pane without moving the thread; the narrow pane also has a back arrow |
| Reply / Reply all (`r` / `a`) | under the last email, except in Drafts and Scheduled | Reply all only when `mail_logic::adds_people`; addressed by `gchat_core::reply_recipients` |
| New email | `c`, toolbar | To and Cc chips (`mail_logic::take_addresses`, `address_ok`, `rank_addresses`), subject, body |

- Send (`secondary-enter`) is off without a recipient, with an invalid one, with subject and body both empty, or while a send is going.
- Form or box closes on `MailWritten(Ok)` (`Store::take_sent`); on `Err` it keeps its text and shows the error.
- One unsent new email is kept while the app runs when the form is left. Reply drafts stay per thread in the view while the app runs.
- Rewrite on a reply or new email body uses `rewrite::Kind::Mail` and the same button as Chat.
- One-letter keys `c u e r a`, Delete/Backspace (`mail_logic::MailKey`), and Shift+arrows are the view's own key handler, live only while the view itself has the keyboard: a Mail-context binding would also fire inside its text fields.

## Lists

- Each mailbox's list moves between asked (`loading`), answered (`loaded`), and failed (its own `failed`, shown in its place with Retry).
- A `MailThreads` is stored whatever else is pending. A `MailFailed` fails only the lists on their way; otherwise it is a thread's, shown in the reading pane.
- Each folder and category has its own list. `MailIncoming` updates only a loaded inbox. An archive or folder move replaces each affected list through `MailThreads`. A failed move puts the thread and counts back.
- `MailView::sync` asks again for the mailbox on screen whenever it has nothing, nothing on the way, and no failure (`MailLists::needs_asking`).
- `mail_lists.rs` tests replay the core's answers in the orders they come.
- `Store::apply` traces each mail event at debug level with kind, mailbox kind, and counts, never text.

## Email webview

- An email shown whole renders its HTML in its own webview (`mail_body.rs`, built only through `webview::build`), serving `mail_page::page` under the `mailbody` protocol.
- Page:
  - Content-Security-Policy runs nothing of the email's (no scripts, frames, forms); only inline styles and images pass.
  - Theme background, text, and link colors by default.
  - On a dark page, colors the email set for white are remapped (`mail_colors::for_dark_page`): dark text, fills, and borders lighten, light backgrounds darken, hue kept. A light page leaves the email as written.
  - Remote images rewritten to `/image?u=…`, fetched by the app through `Core::fetch`.
- Links leave for the browser (navigation and new-window handlers; `webview::is_under` matches the page's own address per OS).
- `mail_page::SCRIPT` reports the email's height (the card sizes to it), the wheel (the reading pane scrolls), and Escape. An email wider than its card is scaled down to it, and the reported height is the scaled one.
- Webviews are native views over GPUI's: `RootView::covers_panel` hides them while a window overlay is open (`MailView::set_covered`).
- Dropped when their email goes back to one line, another thread opens, the theme changes, or Mail leaves the screen.

## Background switch

- An email card with HTML carries a background switch (`Contrast` icon in its head, accent while on). Dark pages remap authored colors; the switch still shows the email on the other background when the original colors are wanted.
- A click toggles `Settings::mail_other_background`, which applies to every email.
- While on, `MailView::sync_bodies` builds every page with `mail_page::Colors::other` of the current theme (light page under a dark theme and vice versa), and `mail_body::other_background` frames each page in that color.
- Colors other than the ones pages were made with rebuild them all, so a click or a theme change re-renders every email shown.
- `MailView` observes `Settings` to redraw.

## Notifications

- `Event::MailIncoming` posts through `notify::post` with key `mail/<thread id>` (title: sender; subtitle: subject; body: snippet).
- Not posted when `Settings::mail_notify` is off, `status::quiet` holds, or the window is in front on Mail.
- A click reaches `Store::open_key`, which opens Mail on that thread; it is marked read once its emails show.

## More and Labels (`mail_folders.rs`, `mail_labels.rs`)

- The two pills keep the same width and height. Each shows the selected folder or label in place of its title, truncated to fit. The tooltip has the full name or label path.
- A click toggles a popover and closes the other one. Each opens under its pill, anchored to the bottom left and kept inside the window. Escape or a press outside closes it.
- Up and Down move the pick (`mail_logic::step`), skipping the Categories heading. Enter or a click calls `MailView::pick_mailbox`, clearing search and closing the open thread.
- Both menus hide native email webviews through `MailView::apply_cover` and `RootView::covers_panel`.
- Rows have a fixed height and reserve a slot on the right for `ui::count_badge`. Names with unread mail appear in semibold.

### More

- More lists Snoozed, Important, Scheduled, Drafts, Spam and Trash, then Categories: Purchases, Social, Updates, Forums and Promotions. A check marks the current folder. There is no filter field.
- `Event::MailFolderUnread` replaces `MailData::folder_unread`. A zero or missing count leaves the badge slot empty. Snoozed has no confirmed count.
- The last button after the divider stays under the pointer as the next thread opens. In Trash it is Move to inbox, in Spam it is Not spam. Neither folder offers permanent delete or reporting spam.

### Labels

- Labels is hidden while `MailData::labels` is empty. `keys::MAIL_LABELS` (`secondary-l`, Mail context) also toggles it.
- The filter field takes the keyboard. `mail_logic::label_rows` shows the tree A to Z with foldable parents, or `Fuzzy` matches by whole path. Each row shows the label's color.
- `Event::MailLabels` replaces the user's labels. Labels and folder counts go with the rest of `Store::mail` on `StopMail` and sign-out.
